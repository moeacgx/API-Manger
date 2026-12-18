//! 仅请求已登记的 New API 账号只读接口。响应只投影允许展示的字段。
use crate::site_api::{normalize_base, pinned_https, resolve_public};
use crate::upstream_admin::is_native_pat;
use api_manger_access::Secret;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::time::Duration;
use url::Url;
use zeroize::Zeroizing;

const PAGE_SIZE: usize = 100;
const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_SNAPSHOT: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Resource {
    Catalog,
    Tokens,
}

#[derive(Deserialize)]
struct Response<T> {
    success: bool,
    data: Option<T>,
}

#[derive(Deserialize)]
struct UpstreamGroup {
    id: Option<i64>,
    code: Option<String>,
    name: Option<String>,
    #[serde(default)]
    desc: Value,
    #[serde(default)]
    description: Value,
    ratio: Option<Value>,
}

#[derive(Serialize)]
struct Group {
    id: Option<i64>,
    code: Option<String>,
    key: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    raw_multiplier: Option<String>,
    models: Vec<String>,
}

#[derive(Deserialize)]
struct TokenPage {
    page: usize,
    page_size: usize,
    total: usize,
    items: Vec<Token>,
}

#[derive(Deserialize)]
struct AutoGroups {
    groups: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct Token {
    #[serde(skip_serializing)]
    user_id: i64,
    id: i64,
    name: String,
    group: String,
    group_mode: Option<String>,
    status: i32,
    #[serde(default)]
    group_ids: Vec<i64>,
    auto_groups: Option<Vec<String>>,
    #[serde(default)]
    linked_group_keys: Vec<String>,
}

fn valid_label(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 200 && !text.chars().any(char::is_control)
}

fn multiplier(value: Option<Value>) -> Option<String> {
    let raw = match value? {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text,
        _ => return None,
    };
    let number = raw.parse::<rust_decimal::Decimal>().ok()?;
    (!number.is_sign_negative()).then(|| number.normalize().to_string())
}

struct Reader<'a, F> {
    base: &'a Url,
    user_id: i64,
    access: &'a Secret,
    client: reqwest::Client,
    addresses: Vec<std::net::SocketAddr>,
    current: F,
}

impl<F, Fut> Reader<'_, F>
where
    F: Fn() -> Fut + Send + Sync,
    Fut: Future<Output = bool> + Send,
{
    async fn get<T: DeserializeOwned>(&self, url: Url) -> Result<T, &'static str> {
        if !(self.current)().await {
            return Err("unavailable");
        }
        let mut response = self
            .client
            .get(url)
            .bearer_auth(self.access.as_str())
            .header("New-Api-User", self.user_id.to_string())
            .header("Accept", "application/json")
            .header("Accept-Encoding", "identity")
            .send()
            .await
            .map_err(network_error)?;
        if !response
            .remote_addr()
            .is_some_and(|peer| self.addresses.contains(&peer))
        {
            return Err("unavailable");
        }
        match response.status().as_u16() {
            200 => (),
            401 | 403 => return Err("rejected"),
            429 => return Err("limited"),
            _ => return Err("unavailable"),
        }
        if response.headers().contains_key("content-encoding")
            || response
                .content_length()
                .is_some_and(|size| size > MAX_BODY as u64)
            || !response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(';').next())
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
        {
            return Err("incomplete");
        }
        let mut body = Zeroizing::new(Vec::new());
        while let Some(part) = response.chunk().await.map_err(network_error)? {
            if part.len() > MAX_BODY - body.len() {
                return Err("incomplete");
            }
            body.extend_from_slice(&part);
        }
        let response: Response<T> = serde_json::from_slice(&body).map_err(|_| "incomplete")?;
        response
            .data
            .filter(|_| response.success)
            .ok_or("incomplete")
    }

    async fn catalog(&self) -> Result<Value, &'static str> {
        let mut url = self.base.clone();
        url.set_path("/api/user/self/groups");
        let groups: BTreeMap<String, UpstreamGroup> = self.get(url).await?;
        if groups.len() > 512 {
            return Err("incomplete");
        }
        let mut rows = Vec::with_capacity(groups.len());
        let mut member_count = 0;
        for (key, group) in groups {
            let name = group.name.unwrap_or_else(|| key.clone());
            if !valid_label(&key) || !valid_label(&name) {
                return Err("incomplete");
            }
            let mut endpoint = self.base.clone();
            endpoint.set_path("/api/user/models");
            endpoint.query_pairs_mut().append_pair("group", &key);
            let models: BTreeSet<String> = self.get(endpoint).await?;
            member_count += models.len();
            if member_count > 20000 || !models.iter().all(|model| valid_label(model)) {
                return Err("incomplete");
            }
            rows.push(Group {
                id: group.id.filter(|id| *id > 0),
                code: group.code.filter(|code| valid_label(code)),
                key,
                name,
                description: crate::group_description(&group.description)
                    .or_else(|| crate::group_description(&group.desc)),
                raw_multiplier: multiplier(group.ratio),
                models: models.into_iter().collect(),
            });
        }
        let data = serde_json::to_vec(&rows).map_err(|_| "incomplete")?;
        if data.len() > MAX_SNAPSHOT {
            return Err("incomplete");
        }
        serde_json::from_slice(&data).map_err(|_| "incomplete")
    }

    async fn tokens(&self) -> Result<Value, &'static str> {
        let mut items = Vec::new();
        let mut ids = BTreeSet::new();
        let mut expected = None;
        let mut snapshot_size = 2usize;
        for page in 1..=20 {
            let mut url = self.base.clone();
            url.set_path("/api/token/");
            url.query_pairs_mut()
                .append_pair("p", &page.to_string())
                .append_pair("page_size", &PAGE_SIZE.to_string());
            let batch: TokenPage = self.get(url).await?;
            if batch.page != page
                || batch.page_size != PAGE_SIZE
                || batch.total > 20 * PAGE_SIZE
                || *expected.get_or_insert(batch.total) != batch.total
                || batch.items.len() != (batch.total - items.len()).min(PAGE_SIZE)
            {
                return Err("incomplete");
            }
            for token in batch.items {
                if token.user_id != self.user_id
                    || token.id <= 0
                    || !ids.insert(token.id)
                    || token.name.len() > 200
                    || token.name.chars().any(char::is_control)
                    || token.group.len() > 1024
                    || token.group.chars().any(char::is_control)
                    || token.group_ids.iter().any(|id| *id <= 0)
                    || token
                        .auto_groups
                        .iter()
                        .flatten()
                        .any(|name| !valid_label(name))
                {
                    return Err("incomplete");
                }
                let size = serde_json::to_vec(&token).map_err(|_| "incomplete")?.len();
                let separator = if items.is_empty() { 0 } else { 1 };
                snapshot_size = snapshot_size.saturating_add(size + separator);
                if snapshot_size > MAX_SNAPSHOT {
                    return Err("incomplete");
                }
                items.push(token);
            }
            if items.len() == batch.total {
                break;
            }
        }
        if expected.is_none() {
            return Err("incomplete");
        }

        // Token group IDs are meaningful only inside this upstream account. Resolve them
        // through the authenticated user's current group directory before persistence.
        let mut url = self.base.clone();
        url.set_path("/api/user/self/groups");
        let groups: BTreeMap<String, UpstreamGroup> = self.get(url).await?;
        if groups.len() > 512 {
            return Err("incomplete");
        }
        let mut group_ids: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
        let mut group_codes = BTreeMap::new();
        let mut ambiguous_group_codes = BTreeSet::new();
        for (key, group) in &groups {
            if !valid_label(key) || !group.name.as_deref().is_none_or(valid_label) {
                return Err("incomplete");
            }
            if let Some(id) = group.id.filter(|id| *id > 0) {
                group_ids.entry(id).or_default().insert(key.clone());
            }
            if let Some(code) = group.code.as_deref().filter(|code| valid_label(code)) {
                if group_codes.contains_key(code) {
                    group_codes.remove(code);
                    ambiguous_group_codes.insert(code.to_owned());
                } else if !ambiguous_group_codes.contains(code) {
                    group_codes.insert(code.to_owned(), key.clone());
                }
            }
        }
        let needs_default_auto_groups = items.iter().any(|item| {
            (matches!(item.group_mode.as_deref(), Some("auto")) || item.group == "auto")
                && item.auto_groups.as_ref().is_none_or(Vec::is_empty)
        });
        let auto_groups = if needs_default_auto_groups {
            let mut url = self.base.clone();
            url.set_path("/api/token/auto-groups");
            let groups = self.get::<AutoGroups>(url).await?.groups;
            if groups.len() > 512 || !groups.iter().all(|name| valid_label(name)) {
                return Err("incomplete");
            }
            Some(groups)
        } else {
            None
        };
        for token in &mut items {
            let mode = token.group_mode.as_deref().unwrap_or_else(|| {
                if token.group == "auto" {
                    "auto"
                } else if token.group_ids.is_empty() && token.group.is_empty() {
                    "inherit"
                } else {
                    "explicit"
                }
            });
            let candidates: Vec<String> = match mode {
                "inherit" => groups.keys().cloned().collect(),
                "auto" => token
                    .auto_groups
                    .as_ref()
                    .filter(|items| !items.is_empty())
                    .cloned()
                    .or_else(|| auto_groups.clone())
                    .unwrap_or_default(),
                "explicit" if !token.group_ids.is_empty() => token
                    .group_ids
                    .iter()
                    .filter_map(|id| group_ids.get(id).filter(|keys| keys.len() == 1))
                    .filter_map(|keys| keys.first().cloned())
                    .collect(),
                "explicit" => token
                    .group
                    .split(',')
                    .map(str::trim)
                    .filter(|code| !code.is_empty())
                    .map(str::to_owned)
                    .collect(),
                _ => return Err("incomplete"),
            };
            token.linked_group_keys = candidates
                .into_iter()
                .filter_map(|candidate| {
                    groups
                        .get(&candidate)
                        .map(|_| candidate.clone())
                        .or_else(|| {
                            if ambiguous_group_codes.contains(&candidate) {
                                None
                            } else {
                                group_codes.get(&candidate).cloned()
                            }
                        })
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        let data = serde_json::to_vec(&items).map_err(|_| "incomplete")?;
        if data.len() > MAX_SNAPSHOT {
            return Err("incomplete");
        }
        serde_json::from_slice(&data).map_err(|_| "incomplete")
    }
}

fn network_error(error: reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else {
        "unavailable"
    }
}

pub async fn read<F, Fut>(
    base: &Url,
    user_id: i64,
    access: &Secret,
    resource: Resource,
    current: F,
) -> Result<Value, &'static str>
where
    F: Fn() -> Fut + Send + Sync,
    Fut: Future<Output = bool> + Send,
{
    if normalize_base(base.as_str()).as_ref() != Some(base)
        || base.path() != "/"
        || user_id <= 0
        || !is_native_pat(access)
        || !current().await
    {
        return Err("unavailable");
    }
    let addresses = resolve_public(base.host_str().ok_or("unavailable")?)
        .await
        .ok_or("unavailable")?;
    let client = pinned_https(base, &addresses, Duration::from_secs(8)).ok_or("unavailable")?;
    let reader = Reader {
        base,
        user_id,
        access,
        client,
        addresses,
        current,
    };
    match resource {
        Resource::Catalog => reader.catalog().await,
        Resource::Tokens => reader.tokens().await,
    }
}
