use crate::{Catalog, Error};
use serde_json::Value;

impl Catalog {
    /// Only the personal administrator can inspect archived upstream accounts.
    /// Expose a bounded projection, never the raw imported token or price rows.
    pub async fn imported_channels(&self, page: u32) -> Result<Value, Error> {
        if page == 0 {
            return Err(Error::Invalid);
        }
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        let mut tx = self.pool.begin().await?;
        let actor = identity.installation(&mut tx, false).await?;
        let scopes: Vec<(i64, i64)> =
            sqlx::query_as("SELECT actor_id,instance_id FROM access_personal_scope LIMIT 2")
                .fetch_all(&mut *tx)
                .await?;
        let [(owner, instance)] = scopes.as_slice() else {
            return Err(Error::Forbidden);
        };
        if actor.id != *owner || actor.role != api_manger_access::Role::Administrator {
            return Err(Error::Forbidden);
        }
        let result:Value=sqlx::query_scalar(r#"
            WITH channels AS MATERIALIZED (
              SELECT f.batch,f.ordinal,f.data,r.target_id,b.source_instance
              FROM catalog_apw_facts f JOIN catalog_apw_receipts r USING(batch,kind,ordinal)
              JOIN catalog_apw_batches b USING(batch)
              WHERE f.kind='channels' AND b.actor_id=$1 AND b.instance_id=$2
                AND (SELECT count(*) FROM access_personal_scope)=1
                AND EXISTS(SELECT FROM access_personal_scope WHERE actor_id=$1 AND instance_id=$2)
                AND NOT EXISTS(SELECT FROM catalog_apw_rollbacks rb WHERE rb.batch=b.batch)
            ), selected AS (
              SELECT * FROM channels ORDER BY source_instance,ordinal LIMIT 10 OFFSET $3
            )
            SELECT jsonb_build_object('total',(SELECT count(*) FROM channels),'items',COALESCE(jsonb_agg(
              jsonb_build_object('source',c.source_instance,'id',c.data->>'id','name',c.data->>'name',
              'parent',c.data->>'parent_channel_id','platform',c.data->>'platform','enabled',c.data->'enabled',
              'site_id',c.target_id,'entry',c.data->>'base_url','balance_scale',c.data->>'balance_scale',
              'token_count',(SELECT count(*) FROM catalog_apw_facts t WHERE t.batch=c.batch AND t.kind='token_entries' AND t.data->>'channel_id'=c.data->>'id'),
              'groups',COALESCE((SELECT jsonb_agg(jsonb_build_object('id',g.data->>'id','name',g.data->>'name',
                 'rate',g.data->>'rate','available',g.data->'available') ORDER BY g.ordinal)
                 FROM catalog_apw_facts g WHERE g.batch=c.batch AND g.kind='group_rates' AND g.data->>'channel_id'=c.data->>'id'),'[]'::jsonb)
              ) ORDER BY c.source_instance,c.ordinal),'[]'::jsonb)) FROM selected c
        "#).bind(owner).bind(instance).bind((i64::from(page)-1)*10).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(result)
    }
}
