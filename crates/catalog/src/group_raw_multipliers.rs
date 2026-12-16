use crate::{Catalog, Error};
use serde_json::Value;

impl Catalog {
    /// Batch projection for a single site's groups. The historical rate does not
    /// require a model, quote, API grant or upstream request.
    pub(crate) async fn site_group_raw_multipliers(&self, site: &str) -> Result<Value, Error> {
        let Some(identity) = &self.identity else {
            return Ok(serde_json::json!({}));
        };
        let mut conn = self.pool.acquire().await?;
        let mut auth = sqlx::Connection::begin(&mut *conn).await?;
        sqlx::query("SET LOCAL lock_timeout='1s'")
            .execute(&mut *auth)
            .await?;
        let actor = identity.installation(&mut auth, false).await?;
        auth.commit().await?;

        let mut tx = sqlx::Connection::begin(&mut *conn).await?;
        sqlx::query("SET LOCAL lock_timeout='1s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='4s'")
            .execute(&mut *tx)
            .await?;
        let statement = format!(
            "WITH viewer AS (SELECT $1::bigint AS actor_id,$2::text AS site_id), {}, {}",
            include_str!("archived_groups.sql"),
            r#"
            projected AS (
              SELECT a.group_id,
                CASE WHEN count(*)=1 THEN (jsonb_agg(jsonb_build_object(
                  'raw_multiplier',a.raw_multiplier,
                  'raw_source',jsonb_build_object('source',a.source_instance,
                    'channel_id',a.channel_id,'upstream_key',ag.upstream_key,
                    'account_id',account.id,'captured_at',a.exported_at,'snapshot_id',a.snapshot_id)
                ))->0) ELSE jsonb_build_object('raw_multiplier',NULL::text,'raw_source',NULL::jsonb) END AS value
              FROM archived_values a
              JOIN catalog_account_directory account ON account.source_instance=a.source_instance
                AND account.channel_id=a.channel_id AND account.site_id=a.site_id
              JOIN viewer v ON v.actor_id=account.actor_id AND v.site_id=account.site_id
              JOIN catalog_account_groups ag ON ag.account_id=account.id AND ag.site_id=account.site_id
                AND ag.group_id=a.group_id AND ag.upstream_key=a.group_data->>'id'
              GROUP BY a.group_id
            )
            SELECT coalesce(jsonb_object_agg(group_id,value),'{}'::jsonb) FROM projected
            "#
        );
        let result = sqlx::query_scalar::<_, Value>(&statement)
            .bind(actor.id)
            .bind(site)
            .fetch_one(&mut *tx)
            .await?;
        if identity.installation(&mut tx, false).await?.id != actor.id {
            return Err(Error::Unauthenticated);
        }
        tx.commit().await?;
        Ok(result)
    }
}
