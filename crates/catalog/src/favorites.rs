use crate::{Catalog, Error};
use serde_json::{Value, json};
use sqlx::Row;
impl Catalog {
    pub async fn favorites(&self, after: Option<&str>) -> Result<Value, Error> {
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        let mut tx = self.pool.begin().await?;
        let actor = identity.installation(&mut tx, false).await?;
        let rows=sqlx::query(&format!("WITH viewer AS (SELECT $1::bigint actor_id), {} SELECT f.site_id,f.created_at,s.name,s.entry_url,s.collected FROM catalog_favorites f JOIN directory_sites s ON s.id=f.site_id WHERE f.actor_id=$1 AND ($2::text IS NULL OR f.site_id COLLATE \"C\">$2 COLLATE \"C\") ORDER BY f.site_id COLLATE \"C\" LIMIT 51", crate::postgres::SITE_COLLECTION))
            .bind(actor.id).bind(after).fetch_all(&mut *tx).await?;
        let items=rows.iter().take(50).map(|r|Ok(json!({"site_id":r.try_get::<String,_>("site_id")?,"name":r.try_get::<String,_>("name")?,"entry_url":r.try_get::<String,_>("entry_url")?,"collected":r.try_get::<bool,_>("collected")?,"created_at":r.try_get::<chrono::DateTime<chrono::Utc>,_>("created_at")?}))).collect::<Result<Vec<Value>,sqlx::Error>>()?;
        let next = if rows.len() > 50 {
            items.last().and_then(|v| v.get("site_id")).cloned()
        } else {
            None
        };
        Ok(json!({"items":items,"next_after":next,"limit":50}))
    }
    pub async fn set_favorite(&self, site_id: &str, enabled: bool) -> Result<(), Error> {
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        let actor = identity.installation(&mut tx, false).await?;
        let version: i64 =
            sqlx::query_scalar("SELECT version FROM catalog_sites WHERE id=$1 FOR SHARE")
                .bind(site_id)
                .fetch_one(&mut *tx)
                .await?;
        let result = if enabled {
            sqlx::query("INSERT INTO catalog_favorites(actor_id,site_id) VALUES($1,$2) ON CONFLICT DO NOTHING").bind(actor.id).bind(site_id).execute(&mut *tx).await?
        } else {
            sqlx::query("DELETE FROM catalog_favorites WHERE actor_id=$1 AND site_id=$2")
                .bind(actor.id)
                .bind(site_id)
                .execute(&mut *tx)
                .await?
        };
        if result.rows_affected() > 0 {
            identity.activity(&mut tx).await?;
            identity
                .audit_resource(
                    &mut tx,
                    None,
                    if enabled {
                        "favorite_add"
                    } else {
                        "favorite_remove"
                    },
                    site_id,
                    version,
                    "committed",
                )
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
