use crate::{Catalog, Error};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

mod index_settings;
pub use index_settings::{CatalogIndexRules, CatalogIndexSettings};

enum DirectoryView<'a> {
    Groups,
    Models,
    Preview(&'a CatalogIndexRules),
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupCatalogQuery {
    pub source_records: Option<bool>,
    pub scope: Option<String>,
    pub site_id: Option<String>,
    pub account_id: Option<String>,
    pub sync_revision: Option<String>,
    pub section: Option<String>,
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
        self.directory_query(query, DirectoryView::Groups).await
    }

    pub async fn model_directory(&self, query: &GroupCatalogQuery) -> Result<Value, Error> {
        if query.section.is_some()
            || query.sync_revision.is_some()
            || query.model_key.is_some()
            || !matches!(
                query.sort.as_deref(),
                Some("multiplier" | "multiplier_desc")
            )
        {
            return Err(Error::Invalid);
        }
        self.directory_query(query, DirectoryView::Models).await
    }

    async fn directory_query(
        &self,
        query: &GroupCatalogQuery,
        view: DirectoryView<'_>,
    ) -> Result<Value, Error> {
        let by_model = matches!(view, DirectoryView::Models);
        let source_records = query.source_records.unwrap_or(false);
        let preview = match view {
            DirectoryView::Preview(rules) => Some(rules),
            _ => None,
        };
        // 只有账号管理在指定站点和账号下可以核对原始分组。
        if source_records
            && (by_model
                || query.site_id.as_deref().is_none_or(str::is_empty)
                || query.account_id.as_deref().is_none_or(str::is_empty))
        {
            return Err(Error::Invalid);
        }
        let admin_only = query.sync_revision.is_some() || source_records || preview.is_some();
        let page = i64::from(query.page.unwrap_or(1));
        let limit = i64::from(query.limit.unwrap_or(25));
        if page < 1
            || query.sync_revision.as_ref().is_some_and(|revision| {
                query.section.is_none()
                    || query.account_id.as_deref().is_none_or(str::is_empty)
                    || revision.parse::<i64>().map_or(true, |value| value <= 0)
            })
            || query.section.as_ref().is_some_and(|section| {
                query.site_id.as_deref().is_none_or(str::is_empty)
                    || section.len() > 72
                    || !(matches!(section.as_str(), "all" | "mixed" | "unknown")
                        || section.starts_with("vendor:"))
                    || query.scope.as_deref().unwrap_or("all") != "all"
                    || query.sort.as_deref().unwrap_or("group") != "group"
                    || (query.model_key.is_some() && query.sync_revision.is_none())
                    || query.vendor.is_some()
                    || query.platform.is_some()
                    || query.category_key.is_some()
                    || query.classification_state.is_some()
            })
            || !(1..=100).contains(&limit)
            || query.q.as_ref().is_some_and(|v| v.len() > 200)
            || query.vendor.as_ref().is_some_and(|v| v.len() > 128)
            || query.platform.as_ref().is_some_and(|v| v.len() > 128)
            || query.category_key.as_ref().is_some_and(|v| v.len() > 64)
            || query
                .classification_state
                .as_deref()
                .is_some_and(|v| !matches!(v, "confirmed" | "needs_review" | "uncategorized"))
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
                .is_some_and(|v| !matches!(v, "group" | "multiplier" | "multiplier_desc" | "price"))
        {
            return Err(Error::Invalid);
        }

        // installation() locks the session FOR UPDATE. Keep that lock out of the
        // catalog snapshot, then recheck expiry/revocation before returning data.
        let mut conn = self.pool.acquire().await?;
        let mut can_read_tokens = false;
        let actor_id = if let Some(identity) = &self.identity {
            let mut auth = sqlx::Connection::begin(&mut *conn).await?;
            sqlx::query("SET LOCAL lock_timeout='1s'")
                .execute(&mut *auth)
                .await?;
            let actor = identity.installation(&mut auth, false).await?;
            if admin_only && actor.role != api_manger_access::Role::Administrator {
                return Err(Error::Forbidden);
            }
            can_read_tokens = actor.role == api_manger_access::Role::Administrator;
            auth.commit().await?;
            Some(actor.id)
        } else if admin_only {
            return Err(Error::Unauthenticated);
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
        let mut tx = sqlx::Connection::begin(&mut *conn).await?;
        sqlx::query("SET LOCAL lock_timeout='1s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='4s'")
            .execute(&mut *tx)
            .await?;
        // 同一查询有站点、全局和账号快照三条路径。按实参裁剪无关分支，
        // 避免为单页读取编译整套归档、授权、分类和报价表达式。
        sqlx::query("SET LOCAL jit=off").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL plan_cache_mode=force_custom_plan")
            .execute(&mut *tx)
            .await?;
        let statement = format!(
            "WITH viewer AS (SELECT $11::bigint AS actor_id,$12::text AS site_id,$19::boolean AS can_read_tokens), {}, {}, {} {}",
            crate::postgres::SITE_COLLECTION,
            include_str!("archived_groups.sql"),
            include_str!("group_catalog_scope.sql"),
            match view {
                DirectoryView::Groups => include_str!("group_catalog.sql"),
                DirectoryView::Models => include_str!("model_directory.sql"),
                DirectoryView::Preview(_) => include_str!("group_catalog/index_preview.sql"),
            }
        );
        let result: Value = sqlx::query_scalar(&statement)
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
            .bind(&query.section)
            .bind(&query.sync_revision)
            .bind(by_model)
            .bind(can_read_tokens)
            .bind(preview.map(|rules| rules.match_field.as_str()))
            .bind(preview.map(|rules| rules.keywords.as_slice()))
            .bind(source_records)
            .fetch_one(&mut *tx)
            .await?;
        if let Some(identity) = &self.identity {
            let actor = identity.installation(&mut tx, false).await?;
            if can_read_tokens && actor.role != api_manger_access::Role::Administrator {
                return Err(Error::Forbidden);
            }
            if Some(actor.id) != actor_id {
                return Err(Error::Unauthenticated);
            }
            if let Some(revision) = &query.sync_revision {
                if actor.role != api_manger_access::Role::Administrator {
                    return Err(Error::Forbidden);
                }
                let current: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT FROM catalog_current_account_sync j
                     JOIN catalog_account_directory a ON a.site_id=j.site_id AND a.id=j.account_id
                     WHERE j.site_id=$1 AND j.account_id=$2 AND j.resource='catalog'
                       AND j.revision::text=$3 AND j.snapshot_id IS NOT NULL
                       AND (a.actor_id IS NULL OR a.actor_id=$4))",
                )
                .bind(&query.site_id)
                .bind(&query.account_id)
                .bind(revision)
                .bind(actor.id)
                .fetch_one(&mut *tx)
                .await?;
                if !current || result["sync_revision"].as_str() != Some(revision.as_str()) {
                    return Err(Error::Conflict);
                }
            }
        }
        tx.commit().await?;
        drop(conn);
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
