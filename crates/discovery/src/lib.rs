//! 获准结构化导入和可选的服务端固定路径采集；没有公共联网 HTTP 入口。
pub mod account_sync;
pub mod agent_model;
pub mod fetch;
pub mod site_api;
pub mod upstream_admin;
use api_manger_catalog::{Error, Snapshot};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    PriceAi,
    Veridrop,
    OriginalNewApi,
    Administrator,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    ApprovedExport,
    AdministratorOwned,
    Missing,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Acquisition {
    AdministratorImport,
    // 仅由服务端采集合同生成，HTTP JSON 不能指定此变体。
    ServerFetch,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceConfig {
    pub id: String,
    pub kind: SourceKind,
    #[serde(default)]
    pub enabled: bool,
    pub permission: Permission,
    pub permission_reference: String,
    #[serde(default)]
    pub permission_expires_at: Option<DateTime<Utc>>,
    pub acquisition: Acquisition,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Success,
    Forbidden,
    RateLimited,
    MissingPermission,
    Disabled,
    InvalidData,
    Failed,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRequest {
    pub operation_id: String,
    pub captured_at: DateTime<Utc>,
    pub status: Status,
    #[serde(default)]
    pub items: Vec<Item>,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub stable_id: String,
    pub detail_url: String,
    pub record: Record,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Record {
    PriceAi {
        name: String,
        website_url: Option<String>,
        api_url: Option<String>,
        pricing_url: Option<String>,
        #[serde(default)]
        ambiguous: bool,
        #[serde(default)]
        facts: Facts,
    },
    Veridrop {
        label: String,
        homepage: Option<String>,
        endpoint: Option<String>,
        #[serde(default)]
        ambiguous: bool,
        detected_models: Option<Vec<String>>,
        #[serde(default)]
        facts: Facts,
    },
    OriginalNewApi {
        name: String,
        website_url: Option<String>,
        api_url: Option<String>,
        pricing_url: Option<String>,
        #[serde(default)]
        permission_evidence_reference: Option<String>,
        #[serde(default)]
        ambiguous: bool,
        pricing: NewApiPricing,
    },
    Administrator {
        name: String,
        website_url: Option<String>,
        api_url: Option<String>,
        pricing_url: Option<String>,
        #[serde(default)]
        ambiguous: bool,
        #[serde(default)]
        facts: Facts,
    },
}
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Facts {
    pub category: Option<String>,
    pub declared_models: Option<Vec<Model>>,
    pub groups: Option<Vec<Group>>,
    pub recharge: Option<Recharge>,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub name: String,
    pub price: Option<String>,
    pub model_ratio: Option<String>,
    pub completion_ratio: Option<String>,
    pub billing_unit: Option<String>,
    pub currency: Option<String>,
    pub groups: Option<Vec<String>>,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub key: String,
    pub name: Option<String>,
    #[serde(default, alias = "desc", skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub multiplier: Option<String>,
}

// 上游备注是可选的展示文本，空值或无法显示的内容不影响同组倍率。
fn group_description(value: &serde_json::Value) -> Option<String> {
    let text = value.as_str()?.trim();
    if text.is_empty() || text.len() > 4096 || text.contains('\0') {
        return None;
    }
    Some(text.to_owned())
}

fn usable_descriptions<'de, D>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let data = serde_json::Value::deserialize(deserializer)?;
    let mut descriptions = BTreeMap::new();
    if let Some(groups) = data.as_object() {
        for (key, value) in groups {
            if let Some(text) = group_description(value) {
                descriptions.insert(key.clone(), text);
            }
        }
    }
    Ok(descriptions)
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Recharge {
    pub paid: Option<String>,
    pub paid_currency: Option<String>,
    pub credited: Option<String>,
    pub credited_currency: Option<String>,
}
// 原站响应可含其他字段；反序列化时丢弃，不保存原文或扩展字段。
#[derive(Debug, Deserialize, Serialize)]
pub struct NewApiPricing {
    pub success: bool,
    pub data: Option<Vec<NewApiModel>>,
    pub group_ratio: Option<BTreeMap<String, serde_json::Number>>,
    pub group_names: Option<BTreeMap<String, String>>,
    #[serde(
        default,
        deserialize_with = "usable_descriptions",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub usable_group: BTreeMap<String, String>,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct NewApiModel {
    pub model_name: String,
    pub quota_type: Option<u8>,
    pub model_price: Option<serde_json::Number>,
    pub model_ratio: Option<serde_json::Number>,
    pub completion_ratio: Option<serde_json::Number>,
    pub model_price_unit: Option<String>,
    pub enable_groups: Option<Vec<String>>,
}

use api_manger_catalog::domain::{normalize_entry, valid_key, valid_name, validate_source_url};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;

fn digest(value: &impl Serialize) -> Result<String, Error> {
    let bytes = serde_json::to_vec(value).map_err(|_| Error::Invalid)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

impl SourceConfig {
    pub fn validate(&self) -> Result<(), Error> {
        if !valid_key(&self.id) || self.permission_reference.len() > 200 {
            return Err(Error::Invalid);
        }
        if self.permission == Permission::AdministratorOwned
            && self.kind != SourceKind::Administrator
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    fn permitted(&self) -> bool {
        self.enabled
            && self.permission != Permission::Missing
            && !self.permission_reference.trim().is_empty()
            && self
                .permission_expires_at
                .is_none_or(|expires| expires > Utc::now())
    }
}

fn evidence(value: Value, item: &Item, request: &ImportRequest) -> Value {
    json!({"state": if value.is_null() {"not_published"} else {"reported"}, "value": value,
        "source_url": item.detail_url, "captured_at": request.captured_at})
}
fn decimal(value: &str) -> Result<(), Error> {
    let parsed = value
        .parse::<rust_decimal::Decimal>()
        .map_err(|_| Error::Invalid)?;
    if parsed.is_sign_negative() || parsed.scale() > 12 || value.len() > 40 {
        return Err(Error::Invalid);
    }
    Ok(())
}
fn validate_facts(facts: &Facts) -> Result<(), Error> {
    if facts.category.as_ref().is_some_and(|v| !valid_name(v)) {
        return Err(Error::Invalid);
    }
    if let Some(models) = &facts.declared_models {
        if models.len() > 500 {
            return Err(Error::Invalid);
        }
        for model in models {
            if !valid_name(&model.name) {
                return Err(Error::Invalid);
            }
            for number in [&model.price, &model.model_ratio, &model.completion_ratio]
                .into_iter()
                .flatten()
            {
                decimal(number)?;
            }
            for text in [&model.billing_unit, &model.currency].into_iter().flatten() {
                if !valid_name(text) {
                    return Err(Error::Invalid);
                }
            }
            if let Some(groups) = &model.groups
                && (groups.len() > 100 || groups.iter().any(|g| !valid_name(g)))
            {
                return Err(Error::Invalid);
            }
        }
    }
    if let Some(groups) = &facts.groups {
        if groups.len() > 100 {
            return Err(Error::Invalid);
        }
        for group in groups {
            if !valid_name(&group.key)
                || group.name.as_ref().is_some_and(|n| !valid_name(n))
                || group
                    .description
                    .as_ref()
                    .is_some_and(|d| d.len() > 4096 || d.contains('\0'))
            {
                return Err(Error::Invalid);
            }
            if let Some(ratio) = &group.multiplier {
                decimal(ratio)?;
            }
        }
    }
    if let Some(recharge) = &facts.recharge {
        for n in [&recharge.paid, &recharge.credited].into_iter().flatten() {
            decimal(n)?;
        }
        for unit in [&recharge.paid_currency, &recharge.credited_currency]
            .into_iter()
            .flatten()
        {
            if !valid_name(unit) {
                return Err(Error::Invalid);
            }
        }
    }
    Ok(())
}

fn newapi_facts(pricing: &NewApiPricing) -> Result<Facts, Error> {
    if !pricing.success {
        return Err(Error::Invalid);
    }
    let declared_models = pricing
        .data
        .as_ref()
        .map(|models| {
            models
                .iter()
                .map(|m| {
                    if m.quota_type.is_some_and(|q| q > 1) {
                        return Err(Error::Invalid);
                    }
                    Ok(Model {
                        name: m.model_name.clone(),
                        price: if m.quota_type == Some(1) {
                            m.model_price.as_ref().map(ToString::to_string)
                        } else {
                            None
                        },
                        model_ratio: m.model_ratio.as_ref().map(ToString::to_string),
                        completion_ratio: m.completion_ratio.as_ref().map(ToString::to_string),
                        billing_unit: m
                            .model_price_unit
                            .clone()
                            .filter(|s| !s.is_empty())
                            .or_else(|| match m.quota_type {
                                Some(0) => Some("token_ratio".into()),
                                Some(1) => Some("request".into()),
                                _ => None,
                            }),
                        currency: None,
                        groups: m.enable_groups.clone(),
                    })
                })
                .collect::<Result<Vec<_>, Error>>()
        })
        .transpose()?;
    let groups = if pricing.group_ratio.is_none() && pricing.group_names.is_none() {
        None
    } else {
        let mut all = BTreeMap::<String, Group>::new();
        for (key, value) in pricing.group_ratio.iter().flatten() {
            all.insert(
                key.clone(),
                Group {
                    key: key.clone(),
                    name: None,
                    description: pricing.usable_group.get(key).cloned(),
                    multiplier: Some(value.to_string()),
                },
            );
        }
        for (key, name) in pricing.group_names.iter().flatten() {
            all.entry(key.clone())
                .or_insert_with(|| Group {
                    key: key.clone(),
                    name: None,
                    description: pricing.usable_group.get(key).cloned(),
                    multiplier: None,
                })
                .name = Some(name.clone());
        }
        Some(all.into_values().collect())
    };
    Ok(Facts {
        declared_models,
        groups,
        ..Facts::default()
    })
}

pub fn prepare(config: &SourceConfig, request: &ImportRequest) -> Result<Vec<Snapshot>, Error> {
    config.validate()?;
    if !config.permitted()
        || request.status != Status::Success
        || request.items.is_empty()
        || request.items.len() > 100
    {
        return Err(Error::Invalid);
    }
    if serde_json::to_vec(request)
        .map_err(|_| Error::Invalid)?
        .len()
        > 1_048_576
    {
        return Err(Error::Invalid);
    }
    let mut result = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    for item in &request.items {
        if item.stable_id.trim().is_empty()
            || item.stable_id.len() > 500
            || !ids.insert(&item.stable_id)
        {
            return Err(Error::Invalid);
        }
        validate_source_url(&item.detail_url)?;
        let newapi;
        let mut permission_evidence_reference = None;
        let (kind, name, website, api, pricing, ambiguous, facts, detected) = match &item.record {
            Record::PriceAi {
                name,
                website_url,
                api_url,
                pricing_url,
                ambiguous,
                facts,
            } => (
                SourceKind::PriceAi,
                name,
                website_url,
                api_url,
                pricing_url,
                *ambiguous,
                facts,
                None,
            ),
            Record::Administrator {
                name,
                website_url,
                api_url,
                pricing_url,
                ambiguous,
                facts,
            } => (
                SourceKind::Administrator,
                name,
                website_url,
                api_url,
                pricing_url,
                *ambiguous,
                facts,
                None,
            ),
            Record::Veridrop {
                label,
                homepage,
                endpoint,
                ambiguous,
                detected_models,
                facts,
            } => (
                SourceKind::Veridrop,
                label,
                homepage,
                endpoint,
                &None,
                *ambiguous,
                facts,
                detected_models.as_ref(),
            ),
            Record::OriginalNewApi {
                name,
                website_url,
                api_url,
                pricing_url,
                permission_evidence_reference: reference,
                ambiguous,
                pricing,
            } => {
                if reference.as_ref().is_some_and(|reference| {
                    reference.trim().is_empty()
                        || reference.len() > 200
                        || reference.chars().any(char::is_control)
                }) {
                    return Err(Error::Invalid);
                }
                permission_evidence_reference.clone_from(reference);
                newapi = newapi_facts(pricing)?;
                (
                    SourceKind::OriginalNewApi,
                    name,
                    website_url,
                    api_url,
                    pricing_url,
                    *ambiguous,
                    &newapi,
                    None,
                )
            }
        };
        if kind != config.kind || !valid_name(name) {
            return Err(Error::Invalid);
        }
        validate_facts(facts)?;
        if let Some(models) = detected
            && (models.len() > 500 || models.iter().any(|m| !valid_name(m)))
        {
            return Err(Error::Invalid);
        }
        for url in [website, api, pricing].into_iter().flatten() {
            validate_source_url(url)?;
        }
        let website = website.as_deref().map(normalize_entry).transpose()?;
        let entry = website.clone().unwrap_or(format!(
            "https://unconfirmed.invalid/{}/{}",
            config.id,
            digest(&item.stable_id)?
        ));
        let cross_origin = website
            .as_ref()
            .zip(api.as_ref())
            .is_some_and(
                |(home, api)| match (url::Url::parse(home), url::Url::parse(api)) {
                    (Ok(home), Ok(api)) => home.origin() != api.origin(),
                    _ => true,
                },
            );
        let ambiguous = ambiguous || website.is_none() || cross_origin;
        let mut payload = json!({"kind":kind, "acquisition":config.acquisition, "permission":config.permission, "permission_reference":config.permission_reference, "permission_evidence_reference":permission_evidence_reference});
        for (key, value) in [
            ("website_url", json!(website)),
            ("api_url", json!(api)),
            ("pricing_url", json!(pricing)),
            ("category", json!(facts.category)),
            ("declared_models", json!(facts.declared_models)),
            ("detected_models", json!(detected)),
            ("groups", json!(facts.groups)),
            ("recharge", json!(facts.recharge)),
        ] {
            payload[key] = evidence(value, item, request);
        }
        // 内容指纹不含观察时间和操作号；列表顺序统一后再比较版本。
        let mut version = payload.clone();
        for field in version.as_object_mut().ok_or(Error::Invalid)?.values_mut() {
            if let Some(object) = field.as_object_mut() {
                object.remove("captured_at");
            }
        }
        canonical_lists(&mut version);
        let revision_key = digest(&json!([name, entry, item.detail_url, ambiguous, version]))?;
        result.push(Snapshot {
            source: format!("discovery:{}", config.id),
            stable_id: item.stable_id.clone(),
            revision_key,
            name: name.clone(),
            entry_url: entry,
            source_url: item.detail_url.clone(),
            captured_at: request.captured_at,
            ambiguous,
            payload,
        });
    }
    Ok(result)
}
fn canonical_lists(value: &mut Value) {
    match value {
        Value::Array(values) => {
            for item in values.iter_mut() {
                canonical_lists(item);
            }
            values.sort_by_key(Value::to_string);
        }
        Value::Object(map) => {
            for value in map.values_mut() {
                canonical_lists(value);
            }
        }
        _ => {}
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ImportReceipt {
    pub source_id: String,
    pub operation_id: String,
    pub status: Status,
    pub captured_at: DateTime<Utc>,
    pub source_kind: SourceKind,
    pub permission: Permission,
    pub permission_reference: String,
    pub acquisition: Acquisition,
    pub snapshots: Vec<api_manger_catalog::SnapshotReceipt>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FetchState {
    Reserved,
    Unknown,
    Succeeded,
    Failed,
    Disabled,
    MissingPermission,
    RateLimited,
    BlockedUnknown,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct FetchOperation {
    pub source_id: String,
    pub operation_id: String,
    pub state: FetchState,
    pub failure_code: Option<String>,
    pub receipt: Option<ImportReceipt>,
    pub version: i64,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}
impl FetchOperation {
    pub fn should_execute(&self) -> bool {
        self.state == FetchState::Reserved
    }
}

#[derive(Clone)]
pub struct Discovery {
    pool: sqlx::PgPool,
    identity: Option<api_manger_access::authorization::RequestIdentity>,
}
impl Discovery {
    pub fn new(pool: sqlx::PgPool) -> Self {
        Self {
            pool,
            identity: None,
        }
    }

    pub fn authorized(
        pool: sqlx::PgPool,
        identity: api_manger_access::authorization::RequestIdentity,
    ) -> Self {
        Self {
            pool,
            identity: Some(identity),
        }
    }

    /// 启动时以可信安装配置刷新版本表；旧版本请求的最终事务会因此失败关闭。
    pub async fn activate_fetch_sources(
        &self,
        sources: &[(SourceConfig, String, bool)],
    ) -> Result<(), Error> {
        if sources.len() > 32 {
            return Err(Error::Invalid);
        }
        let mut ids = std::collections::BTreeSet::new();
        for (config, version, _) in sources {
            config.validate()?;
            if config.kind != SourceKind::OriginalNewApi
                || config.acquisition != Acquisition::ServerFetch
                || version.len() != 64
                || !version.bytes().all(|byte| byte.is_ascii_hexdigit())
                || !ids.insert(&config.id)
            {
                return Err(Error::Invalid);
            }
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SELECT pg_advisory_xact_lock(20003)")
            .execute(&mut *tx)
            .await?;
        let ids = sources
            .iter()
            .map(|(config, _, _)| config.id.clone())
            .collect::<Vec<_>>();
        sqlx::query("UPDATE discovery_source_authorizations SET enabled=false,permission_valid=false WHERE NOT(source_id=ANY($1))")
            .bind(&ids).execute(&mut *tx).await?;
        for (config, version, icon_valid) in sources {
            sqlx::query("INSERT INTO discovery_source_authorizations(source_id,config_version,enabled,permission_valid,icon_valid) VALUES($1,$2,$3,$4,$5) ON CONFLICT(source_id) DO UPDATE SET config_version=EXCLUDED.config_version,enabled=EXCLUDED.enabled,permission_valid=EXCLUDED.permission_valid,icon_valid=EXCLUDED.icon_valid,activated_at=clock_timestamp()")
                .bind(&config.id).bind(version).bind(config.enabled).bind(config.permitted()).bind(icon_valid).execute(&mut *tx).await?;
        }
        sqlx::query("DELETE FROM catalog_site_icons i WHERE NOT EXISTS(SELECT 1 FROM discovery_source_authorizations a WHERE a.source_id=i.source_id AND a.config_version=i.config_version AND a.enabled AND a.permission_valid AND a.icon_valid)")
            .execute(&mut *tx).await?;
        sqlx::query("DELETE FROM discovery_icon_cache c WHERE NOT EXISTS(SELECT 1 FROM catalog_site_icons i WHERE i.sha256=c.sha256)")
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn import(
        &self,
        config: &SourceConfig,
        request: ImportRequest,
    ) -> Result<ImportReceipt, Error> {
        if matches!(config.acquisition, Acquisition::ServerFetch) {
            return Err(Error::Invalid);
        }
        self.import_inner(config, request, None).await
    }

    pub(crate) async fn import_fetched(
        &self,
        config: &SourceConfig,
        request: ImportRequest,
        config_version: &str,
    ) -> Result<ImportReceipt, Error> {
        self.import_inner(config, request, Some(config_version))
            .await
    }

    pub async fn fail_fetch(
        &self,
        config: &SourceConfig,
        operation_id: &str,
        config_version: &str,
        failure: fetch::Failure,
    ) -> Result<ImportReceipt, Error> {
        let status = match failure {
            fetch::Failure::Disabled => Status::Disabled,
            fetch::Failure::MissingPermission => Status::MissingPermission,
            fetch::Failure::Forbidden => Status::Forbidden,
            fetch::Failure::RateLimited => Status::RateLimited,
            fetch::Failure::InvalidData
            | fetch::Failure::ContentType
            | fetch::Failure::TooLarge => Status::InvalidData,
            _ => Status::Failed,
        };
        self.import_fetched(
            config,
            ImportRequest {
                operation_id: operation_id.into(),
                captured_at: Utc::now(),
                status,
                items: Vec::new(),
            },
            config_version,
        )
        .await
    }

    async fn import_inner(
        &self,
        config: &SourceConfig,
        request: ImportRequest,
        fetch_version: Option<&str>,
    ) -> Result<ImportReceipt, Error> {
        config.validate()?;
        if !valid_key(&request.operation_id)
            || request.items.len() > 100
            || (request.status != Status::Success && !request.items.is_empty())
        {
            return Err(Error::Invalid);
        }
        if serde_json::to_vec(&request)
            .map_err(|_| Error::Invalid)?
            .len()
            > 1_048_576
        {
            return Err(Error::Invalid);
        }
        let mut content = json!([request.status, request.items]);
        canonical_lists(&mut content);
        let request_hash = digest(&content)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await?;
        let actor_id = if let Some(identity) = &self.identity {
            Some(identity.installation(&mut tx, true).await?.id)
        } else {
            None
        };
        // 先串行化操作重放，再取得目录身份锁，固定加锁顺序。
        sqlx::query("SELECT pg_advisory_xact_lock(20003)")
            .execute(&mut *tx)
            .await?;
        if let Some(version) = fetch_version {
            let actor_id = actor_id.ok_or(Error::Forbidden)?;
            let authorized: bool = sqlx::query_scalar("SELECT o.config_version=$3 AND o.actor_id=$4 AND o.state='unknown' AND a.config_version=$3 AND a.enabled AND a.permission_valid FROM discovery_fetch_operations o JOIN discovery_source_authorizations a USING(source_id) WHERE o.source_id=$1 AND o.operation_id=$2 FOR UPDATE OF o,a")
                .bind(&config.id).bind(&request.operation_id).bind(version).bind(actor_id).fetch_optional(&mut *tx).await?.ok_or(Error::Forbidden)?;
            if !authorized || !config.enabled || !config.permitted() {
                return Err(Error::Forbidden);
            }
        }
        let prior: Option<(String, Value)> = sqlx::query_as("SELECT request_hash,receipt FROM discovery_operations WHERE source_id=$1 AND operation_id=$2")
            .bind(&config.id).bind(&request.operation_id).fetch_optional(&mut *tx).await?;
        if let Some((hash, receipt)) = prior {
            if hash != request_hash {
                return Err(Error::Conflict);
            }
            let receipt: ImportReceipt =
                serde_json::from_value(receipt).map_err(|_| Error::Unavailable)?;
            if let Some(identity) = &self.identity {
                let version:i64=sqlx::query_scalar("SELECT import_order FROM discovery_operations WHERE source_id=$1 AND operation_id=$2").bind(&config.id).bind(&request.operation_id).fetch_one(&mut *tx).await?;
                identity
                    .audit_resource(
                        &mut tx,
                        None,
                        "discovery_import",
                        &format!("{}:{}", config.id, request.operation_id),
                        version,
                        "replayed",
                    )
                    .await?;
            }
            if let Some(fetch_version) = fetch_version {
                let (state, failure) = fetch_result(&receipt.status);
                sqlx::query("UPDATE discovery_fetch_operations SET state=$4,failure_code=$5,finished_at=clock_timestamp(),version=version+1 WHERE source_id=$1 AND operation_id=$2 AND config_version=$3 AND state='unknown'")
                    .bind(&config.id).bind(&request.operation_id).bind(fetch_version).bind(state).bind(failure).execute(&mut *tx).await?;
                if let Some(identity) = &self.identity {
                    let version:i64=sqlx::query_scalar("SELECT version FROM discovery_fetch_operations WHERE source_id=$1 AND operation_id=$2").bind(&config.id).bind(&request.operation_id).fetch_one(&mut *tx).await?;
                    identity
                        .audit_resource(
                            &mut tx,
                            None,
                            "discovery_fetch",
                            &format!("{}:{}", config.id, request.operation_id),
                            version,
                            "replayed",
                        )
                        .await?;
                }
            }
            tx.commit().await?;
            return Ok(receipt);
        }
        let mut status = if !config.enabled {
            Status::Disabled
        } else if !config.permitted() {
            Status::MissingPermission
        } else {
            request.status.clone()
        };
        let prepared = if status == Status::Success {
            match prepare(config, &request) {
                Ok(batch) => batch,
                Err(_) => {
                    status = Status::InvalidData;
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        let mut snapshots = Vec::new();
        for snapshot in prepared {
            snapshots
                .push(api_manger_catalog::Catalog::record_snapshot_in(&mut tx, snapshot).await?);
        }
        let receipt = ImportReceipt {
            source_id: config.id.clone(),
            operation_id: request.operation_id.clone(),
            status: status.clone(),
            captured_at: request.captured_at,
            source_kind: config.kind.clone(),
            permission: config.permission.clone(),
            permission_reference: config.permission_reference.clone(),
            acquisition: config.acquisition.clone(),
            snapshots,
        };
        let value = serde_json::to_value(&receipt).map_err(|_| Error::Invalid)?;
        let status = serde_json::to_value(status).map_err(|_| Error::Invalid)?;
        // import_order 的数据库默认序列只在已持有导入锁后分配，锁一直保留到提交。
        sqlx::query("INSERT INTO discovery_operations(source_id,operation_id,request_hash,status,receipt) VALUES($1,$2,$3,$4,$5)")
            .bind(&config.id).bind(&request.operation_id).bind(request_hash).bind(status.as_str()).bind(value).execute(&mut *tx).await?;
        if let Some(identity) = &self.identity {
            let version:i64=sqlx::query_scalar("SELECT import_order FROM discovery_operations WHERE source_id=$1 AND operation_id=$2").bind(&config.id).bind(&request.operation_id).fetch_one(&mut *tx).await?;
            identity
                .audit_resource(
                    &mut tx,
                    None,
                    "discovery_import",
                    &format!("{}:{}", config.id, request.operation_id),
                    version,
                    "committed",
                )
                .await?;
        }
        if let Some(version) = fetch_version {
            let (state, failure) = fetch_result(&receipt.status);
            let updated=sqlx::query("UPDATE discovery_fetch_operations SET state=$3,failure_code=$4,finished_at=clock_timestamp(),version=version+1 WHERE source_id=$1 AND operation_id=$2 AND config_version=$5 AND state='unknown'")
                .bind(&config.id).bind(&request.operation_id).bind(state).bind(failure).bind(version).execute(&mut *tx).await?;
            if updated.rows_affected() != 1 {
                return Err(Error::Conflict);
            }
            if let Some(identity) = &self.identity {
                let version:i64=sqlx::query_scalar("SELECT version FROM discovery_fetch_operations WHERE source_id=$1 AND operation_id=$2").bind(&config.id).bind(&request.operation_id).fetch_one(&mut *tx).await?;
                identity
                    .audit_resource(
                        &mut tx,
                        None,
                        "discovery_fetch",
                        &format!("{}:{}", config.id, request.operation_id),
                        version,
                        "committed",
                    )
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(receipt)
    }

    pub async fn reserve_fetch(
        &self,
        config: &SourceConfig,
        operation_id: &str,
        config_version: &str,
    ) -> Result<FetchOperation, Error> {
        if self.identity.is_none()
            || config.validate().is_err()
            || config.kind != SourceKind::OriginalNewApi
            || config.acquisition != Acquisition::ServerFetch
            || !valid_key(operation_id)
            || config_version.len() != 64
            || !config_version.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(Error::Invalid);
        }
        let identity = self.identity.as_ref().ok_or(Error::Forbidden)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await?;
        let actor = identity.installation(&mut tx, true).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,15015))")
            .bind(&config.id)
            .execute(&mut *tx)
            .await?;
        let current_version: Option<String> = sqlx::query_scalar(
            "SELECT config_version FROM discovery_source_authorizations WHERE source_id=$1 FOR SHARE",
        )
        .bind(&config.id)
        .fetch_optional(&mut *tx)
        .await?;
        if current_version.as_deref() != Some(config_version) {
            return Err(Error::Forbidden);
        }
        let existing=sqlx::query("SELECT state,failure_code,version,config_version,actor_id,started_at,finished_at FROM discovery_fetch_operations WHERE source_id=$1 AND operation_id=$2 FOR UPDATE")
            .bind(&config.id).bind(operation_id).fetch_optional(&mut *tx).await?;
        if let Some(row) = existing {
            if row.try_get::<String, _>("config_version")? != config_version
                || row.try_get::<i64, _>("actor_id")? != actor.id
            {
                return Err(Error::Conflict);
            }
            let state = parse_fetch_state(row.try_get::<&str, _>("state")?)?;
            let receipt = self
                .fetch_receipt_in(&mut tx, &config.id, operation_id)
                .await?;
            let result = FetchOperation {
                source_id: config.id.clone(),
                operation_id: operation_id.into(),
                state,
                failure_code: row.try_get("failure_code")?,
                receipt,
                version: row.try_get("version")?,
                started_at: row.try_get("started_at")?,
                finished_at: row.try_get("finished_at")?,
            };
            tx.commit().await?;
            return Ok(result);
        }
        let blocked_unknown:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM discovery_fetch_operations WHERE source_id=$1 AND config_version=$2 AND state IN ('reserved','unknown'))").bind(&config.id).bind(config_version).fetch_one(&mut *tx).await?;
        let recent:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM discovery_fetch_operations WHERE source_id=$1 AND started_at>clock_timestamp()-interval '60 seconds')").bind(&config.id).fetch_one(&mut *tx).await?;
        let (state, failure) = if !config.enabled {
            ("disabled", Some("disabled"))
        } else if !config.permitted() {
            ("missing_permission", Some("missing_permission"))
        } else if blocked_unknown {
            ("blocked_unknown", Some("unknown"))
        } else if recent {
            ("rate_limited", Some("rate_limited"))
        } else {
            ("reserved", None)
        };
        sqlx::query("INSERT INTO discovery_fetch_operations(source_id,operation_id,config_version,actor_id,state,failure_code,finished_at) VALUES($1,$2,$3,$4,$5,$6,CASE WHEN $5 IN ('reserved','unknown') THEN NULL ELSE clock_timestamp() END)")
            .bind(&config.id).bind(operation_id).bind(config_version).bind(actor.id).bind(state).bind(failure).execute(&mut *tx).await?;
        identity
            .audit_resource(
                &mut tx,
                None,
                "discovery_fetch",
                &format!("{}:{}", config.id, operation_id),
                1,
                "committed",
            )
            .await?;
        let row=sqlx::query("SELECT started_at,finished_at FROM discovery_fetch_operations WHERE source_id=$1 AND operation_id=$2")
            .bind(&config.id).bind(operation_id).fetch_one(&mut *tx).await?;
        let started_at = row.try_get("started_at")?;
        let finished_at = row.try_get("finished_at")?;
        tx.commit().await?;
        Ok(FetchOperation {
            source_id: config.id.clone(),
            operation_id: operation_id.into(),
            state: parse_fetch_state(state)?,
            failure_code: failure.map(str::to_owned),
            receipt: None,
            version: 1,
            started_at,
            finished_at,
        })
    }

    pub async fn start_fetch(
        &self,
        config: &SourceConfig,
        operation_id: &str,
        config_version: &str,
    ) -> Result<bool, Error> {
        let identity = self.identity.as_ref().ok_or(Error::Forbidden)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        let actor = identity.installation(&mut tx, true).await?;
        let row=sqlx::query("SELECT state,config_version,actor_id FROM discovery_fetch_operations WHERE source_id=$1 AND operation_id=$2 FOR UPDATE").bind(&config.id).bind(operation_id).fetch_optional(&mut *tx).await?.ok_or(Error::NotFound)?;
        if row.try_get::<String, _>("config_version")? != config_version
            || row.try_get::<i64, _>("actor_id")? != actor.id
            || !config.enabled
            || !config.permitted()
        {
            return Err(Error::Forbidden);
        }
        if row.try_get::<&str, _>("state")? != "reserved" {
            return Ok(false);
        }
        let enabled:bool=sqlx::query_scalar("SELECT enabled AND permission_valid AND config_version=$2 FROM discovery_source_authorizations WHERE source_id=$1 FOR SHARE").bind(&config.id).bind(config_version).fetch_optional(&mut *tx).await?.ok_or(Error::Forbidden)?;
        if !enabled {
            return Err(Error::Forbidden);
        }
        sqlx::query("UPDATE discovery_fetch_operations SET state='unknown',version=version+1 WHERE source_id=$1 AND operation_id=$2").bind(&config.id).bind(operation_id).execute(&mut *tx).await?;
        let version: i64 = sqlx::query_scalar(
            "SELECT version FROM discovery_fetch_operations WHERE source_id=$1 AND operation_id=$2",
        )
        .bind(&config.id)
        .bind(operation_id)
        .fetch_one(&mut *tx)
        .await?;
        identity
            .audit_resource(
                &mut tx,
                None,
                "discovery_fetch",
                &format!("{}:{}", config.id, operation_id),
                version,
                "observed",
            )
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn fetch_operation(
        &self,
        source_id: &str,
        operation_id: &str,
    ) -> Result<FetchOperation, Error> {
        // 一个语句共用一个 MVCC 快照；双键连接避免同操作号跨来源拼接，且不加行锁。
        let row = sqlx::query(
            "SELECT f.state,f.failure_code,f.version,f.started_at,f.finished_at,o.receipt
             FROM discovery_fetch_operations f
             LEFT JOIN discovery_operations o
               ON o.source_id=f.source_id AND o.operation_id=f.operation_id
             WHERE f.source_id=$1 AND f.operation_id=$2",
        )
        .bind(source_id)
        .bind(operation_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(Error::NotFound)?;
        Ok(FetchOperation {
            source_id: source_id.into(),
            operation_id: operation_id.into(),
            state: parse_fetch_state(row.try_get::<&str, _>("state")?)?,
            failure_code: row.try_get("failure_code")?,
            receipt: decode_fetch_receipt(row.try_get("receipt")?, source_id, operation_id)?,
            version: row.try_get("version")?,
            started_at: row.try_get("started_at")?,
            finished_at: row.try_get("finished_at")?,
        })
    }

    async fn fetch_receipt_in(
        &self,
        conn: &mut sqlx::PgConnection,
        source_id: &str,
        operation_id: &str,
    ) -> Result<Option<ImportReceipt>, Error> {
        let receipt: Option<Value> = sqlx::query_scalar(
            "SELECT receipt FROM discovery_operations WHERE source_id=$1 AND operation_id=$2",
        )
        .bind(source_id)
        .bind(operation_id)
        .fetch_optional(&mut *conn)
        .await?;
        receipt
            .map(|value| serde_json::from_value(value).map_err(|_| Error::Unavailable))
            .transpose()
    }

    pub async fn receipts(&self, source_id: &str) -> Result<Value, Error> {
        // 一个语句使用一个 MVCC 快照，避免并发提交插入到两次读取之间。
        let receipts = sqlx::query_scalar(
            "SELECT jsonb_build_object(
                'latest', (SELECT receipt FROM discovery_operations WHERE source_id=$1 ORDER BY import_order DESC LIMIT 1),
                'last_success', (SELECT receipt FROM discovery_operations WHERE source_id=$1 AND status='success' ORDER BY import_order DESC LIMIT 1)
            )",
        ).bind(source_id).fetch_one(&self.pool).await?;
        Ok(receipts)
    }
}

fn decode_fetch_receipt(
    value: Option<Value>,
    source_id: &str,
    operation_id: &str,
) -> Result<Option<ImportReceipt>, Error> {
    value
        .map(|value| {
            let receipt: ImportReceipt =
                serde_json::from_value(value).map_err(|_| Error::Unavailable)?;
            if receipt.source_id != source_id || receipt.operation_id != operation_id {
                return Err(Error::Unavailable);
            }
            Ok(receipt)
        })
        .transpose()
}

fn parse_fetch_state(state: &str) -> Result<FetchState, Error> {
    match state {
        "reserved" => Ok(FetchState::Reserved),
        "unknown" => Ok(FetchState::Unknown),
        "succeeded" => Ok(FetchState::Succeeded),
        "failed" => Ok(FetchState::Failed),
        "disabled" => Ok(FetchState::Disabled),
        "missing_permission" => Ok(FetchState::MissingPermission),
        "rate_limited" => Ok(FetchState::RateLimited),
        "blocked_unknown" => Ok(FetchState::BlockedUnknown),
        _ => Err(Error::Unavailable),
    }
}

fn fetch_result(status: &Status) -> (&'static str, Option<&'static str>) {
    match status {
        Status::Success => ("succeeded", None),
        Status::Forbidden => ("failed", Some("forbidden")),
        Status::RateLimited => ("failed", Some("rate_limited")),
        Status::MissingPermission => ("failed", Some("missing_permission")),
        Status::Disabled => ("failed", Some("disabled")),
        Status::InvalidData => ("failed", Some("invalid_data")),
        Status::Failed => ("failed", Some("network")),
    }
}

#[cfg(test)]
mod fetch_read_tests {
    use super::*;

    fn receipt(status: Status) -> Value {
        serde_json::json!({
            "source_id": "read_source", "operation_id": "read_operation", "status": status,
            "captured_at": "2026-12-01T00:00:00Z", "source_kind": "original_new_api",
            "permission": "approved_export", "permission_reference": "synthetic-contract",
            "acquisition": "server_fetch", "snapshots": []
        })
    }

    #[test]
    fn absent_receipt_stays_absent() {
        assert!(
            decode_fetch_receipt(None, "read_source", "read_operation")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn committed_failure_receipts_keep_their_status() {
        for status in [
            Status::Success,
            Status::Forbidden,
            Status::RateLimited,
            Status::MissingPermission,
            Status::Disabled,
            Status::InvalidData,
            Status::Failed,
        ] {
            let decoded = decode_fetch_receipt(
                Some(receipt(status.clone())),
                "read_source",
                "read_operation",
            )
            .unwrap()
            .unwrap();
            assert_eq!(decoded.status, status);
            assert!(decoded.snapshots.is_empty());
        }
    }

    #[test]
    fn malformed_receipt_is_a_fixed_unavailable_error() {
        for value in [
            Value::Null,
            serde_json::json!({"diagnostic": "synthetic-private-marker"}),
        ] {
            assert_eq!(
                decode_fetch_receipt(Some(value), "read_source", "read_operation").unwrap_err(),
                Error::Unavailable
            );
        }
    }

    #[test]
    fn receipt_must_match_both_requested_keys() {
        for (source, operation) in [
            ("other_source", "read_operation"),
            ("read_source", "other_operation"),
        ] {
            assert_eq!(
                decode_fetch_receipt(Some(receipt(Status::Success)), source, operation)
                    .unwrap_err(),
                Error::Unavailable
            );
        }
    }
}
