use crate::{Catalog, Error};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupCatalogQuery {
    pub scope: Option<String>,
    pub site_id: Option<String>,
    pub account_id: Option<String>,
    pub q: Option<String>,
    pub vendor: Option<String>,
    pub platform: Option<String>,
    pub category_key: Option<String>,
    pub classification_state: Option<String>,
    pub tag_key: Option<String>,
    pub model_key: Option<String>,
    pub sort: Option<String>,
    pub page: Option<u32>,
    pub limit: Option<u32>,
}

impl Catalog {
    /// Persistent group projection from account-channel imports, live catalog groups,
    /// and the latest reviewed public source snapshots. It never creates eligibility.
    pub async fn group_catalog(&self, query: &GroupCatalogQuery) -> Result<Value, Error> {
        let page = i64::from(query.page.unwrap_or(1));
        let limit = i64::from(query.limit.unwrap_or(25));
        if page < 1
            || !(1..=100).contains(&limit)
            || query.q.as_ref().is_some_and(|v| v.len() > 200)
            || query.vendor.as_ref().is_some_and(|v| v.len() > 128)
            || query.platform.as_ref().is_some_and(|v| v.len() > 128)
            || query.category_key.as_ref().is_some_and(|v| v.len() > 64)
            || query.classification_state.as_deref().is_some_and(|v| !matches!(v, "confirmed" | "needs_review" | "uncategorized"))
            || query.site_id.as_ref().is_some_and(|v| v.len() > 200)
            || query.account_id.as_ref().is_some_and(|v| v.len() > 512)
            || query.tag_key.as_ref().is_some_and(|v| v.len() > 64)
            || query.model_key.as_ref().is_some_and(|v| v.len() > 200)
            || query
                .scope
                .as_deref()
                .is_some_and(|v| !matches!(v, "all" | "collected" | "uncollected"))
            || query
                .sort
                .as_deref()
                .is_some_and(|v| !matches!(v, "group" | "price"))
        {
            return Err(Error::Invalid);
        }

        let actor_id = if let Some(identity) = &self.identity {
            let mut connection = self.pool.acquire().await?;
            Some(identity.installation(&mut connection, false).await?.id)
        } else {
            None
        };
        let terms = query
            .q
            .as_deref()
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        let result: Value = sqlx::query_scalar(include_str!("group_catalog.sql"))
            .bind(query.scope.as_deref().unwrap_or("all"))
            .bind(&terms)
            .bind(query.vendor.as_deref())
            .bind(query.platform.as_deref())
            .bind(&query.category_key)
            .bind(&query.tag_key)
            .bind(&query.model_key)
            .bind(query.sort.as_deref().unwrap_or("group"))
            .bind(limit)
            .bind((page - 1) * limit)
            .bind(actor_id)
            .bind(&query.site_id)
            .bind(&query.account_id)
            .bind(page)
            .bind(&query.classification_state)
            .fetch_one(&self.pool)
            .await?;
        Ok(sanitize_citations(result))
    }
}

fn sanitize_citations(mut response: Value) -> Value {
    let Some(items) = response.get_mut("items").and_then(Value::as_array_mut) else {
        return response;
    };
    for item in items {
        let Some(sources) = item
            .get_mut("source_references")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        for source in sources {
            let safe = source
                .get("url")
                .and_then(Value::as_str)
                .and_then(safe_citation_url);
            source["url"] = safe.map_or(Value::Null, Value::String);
        }
    }
    response
}

fn safe_citation_url(raw: &str) -> Option<String> {
    if raw.len() > 2048 {
        return None;
    }
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}
