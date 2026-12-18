use super::{Catalog, DirectoryView, Error, GroupCatalogQuery};
use api_manger_access::Role;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogIndexRules {
    pub match_field: String,
    pub keywords: Vec<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CatalogIndexSettings {
    pub version: i64,
    pub match_field: String,
    pub keywords: Vec<String>,
}

impl CatalogIndexRules {
    fn normalize(&mut self) -> Result<(), Error> {
        if !matches!(self.match_field.as_str(), "group" | "site" | "both") {
            return Err(Error::Invalid);
        }
        let mut seen = HashSet::new();
        let mut keywords = Vec::new();
        for value in &self.keywords {
            let word = value.trim();
            if word.is_empty() || !seen.insert(word.to_ascii_lowercase()) {
                continue;
            }
            if keywords.len() >= 100
                || word.chars().count() > 100
                || word.chars().any(char::is_control)
            {
                return Err(Error::Invalid);
            }
            keywords.push(word.to_owned());
        }
        self.keywords = keywords;
        Ok(())
    }
}

impl Catalog {
    pub async fn index_settings(&self) -> Result<CatalogIndexSettings, Error> {
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='1s'")
            .execute(&mut *tx)
            .await?;
        if identity.installation(&mut tx, false).await?.role != Role::Administrator {
            return Err(Error::Forbidden);
        }
        let settings = sqlx::query_as(
            "SELECT version,match_field,keywords FROM catalog_index_settings WHERE singleton",
        )
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(settings)
    }

    pub async fn save_index_settings(
        &self,
        expected_version: i64,
        mut rules: CatalogIndexRules,
    ) -> Result<CatalogIndexSettings, Error> {
        self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        rules.normalize()?;
        let mut tx = self.write_transaction().await?;
        let settings: CatalogIndexSettings = sqlx::query_as(
            "UPDATE catalog_index_settings SET version=version+1,match_field=$2,keywords=$3
             WHERE singleton AND version=$1 RETURNING version,match_field,keywords",
        )
        .bind(expected_version)
        .bind(rules.match_field)
        .bind(rules.keywords)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::Conflict)?;
        self.audit_write(&mut tx, "catalog:index_settings", Some(settings.version))
            .await?;
        tx.commit().await?;
        Ok(settings)
    }

    pub async fn preview_index_settings(
        &self,
        mut rules: CatalogIndexRules,
        page: u32,
    ) -> Result<Value, Error> {
        rules.normalize()?;
        let query = GroupCatalogQuery {
            page: Some(page),
            limit: Some(10),
            ..Default::default()
        };
        self.directory_query(&query, DirectoryView::Preview(&rules))
            .await
    }
}
