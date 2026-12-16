//! Read-only target inspection. No credentials, registration creation or outbound requests.
use super::*;

impl QualityJobs {
    pub async fn search_targets(&self, q: &str, page: i64) -> Result<Value, Error> {
        if q.len() > 200 || !(1..=10000).contains(&page) {
            return Err(Error::Invalid);
        }
        let mut tx = transaction(&self.pool).await?;
        let actor = self.actor(&mut tx, false).await?;
        let rows = sqlx::query(
            "SELECT l.id,l.group_id,l.model_key,l.model_name,l.listed,g.name AS group_name,
                    g.site_id,s.name AS site_name,a.id AS account_id,a.display_name AS account_name
             FROM catalog_lines l JOIN catalog_groups g ON g.id=l.group_id
             JOIN catalog_sites s ON s.id=g.site_id
             LEFT JOIN catalog_account_groups ag ON ag.group_id=g.id AND ag.site_id=g.site_id
             LEFT JOIN catalog_account_directory a ON a.id=ag.account_id AND a.site_id=g.site_id
                  AND (a.actor_id IS NULL OR a.actor_id=$2)
             WHERE (ag.account_id IS NULL OR a.id IS NOT NULL)
               AND strpos(lower(concat_ws(' ',s.name,g.name,l.model_name,l.model_key,a.display_name)),lower($1))>0
             ORDER BY s.name,g.name,l.model_name,l.id LIMIT 9 OFFSET $3",
        ).bind(q).bind(actor).bind((page-1)*8).fetch_all(&mut *tx).await?;
        let has_more = rows.len() > 8;
        let mut items = Vec::new();
        for row in rows.into_iter().take(8) {
            items.push(json!({
                "line_id":row.try_get::<String,_>("id")?,
                "group_id":row.try_get::<String,_>("group_id")?,
                "site_id":row.try_get::<String,_>("site_id")?,
                "site_name":row.try_get::<String,_>("site_name")?,
                "group_name":row.try_get::<String,_>("group_name")?,
                "model_key":row.try_get::<String,_>("model_key")?,
                "model_name":row.try_get::<String,_>("model_name")?,
                "listed":row.try_get::<bool,_>("listed")?,
                "account_id":row.try_get::<Option<String>,_>("account_id")?,
                "account_name":row.try_get::<Option<String>,_>("account_name")?
            }));
        }
        tx.commit().await?;
        Ok(json!({"items":items,"page":page,"has_more":has_more}))
    }

    pub async fn inspect_target(&self, line: &str) -> Result<Value, Error> {
        if !text(line) {
            return Err(Error::Invalid);
        }
        let mut tx = transaction(&self.pool).await?;
        let actor = self.actor(&mut tx, false).await?;
        let target = load_target(&mut tx, line).await?;
        if let Some(instance) = target.as_ref().and_then(|t| t.instance_id) {
            self.identity
                .as_ref()
                .ok_or(Error::Unauthenticated)?
                .instance(&mut tx, instance, Permission::Read)
                .await?;
        }
        let row = sqlx::query(
            "SELECT l.group_id,l.model_key,l.model_name,l.listed,g.name AS group_name,
                    g.site_id,s.name AS site_name,ag.account_id,a.display_name AS account_name
             FROM catalog_lines l JOIN catalog_groups g ON g.id=l.group_id JOIN catalog_sites s ON s.id=g.site_id
             LEFT JOIN catalog_account_groups ag ON ag.group_id=g.id AND ag.site_id=g.site_id
             LEFT JOIN catalog_account_directory a ON a.id=ag.account_id AND a.site_id=g.site_id
                  AND (a.actor_id IS NULL OR a.actor_id=$2)
             WHERE l.id=$1 AND (ag.account_id IS NULL OR a.id IS NOT NULL)",
        ).bind(line).bind(actor).fetch_optional(&mut *tx).await?.ok_or(Error::NotFound)?;
        let mut reason = Some("target_not_registered");
        if let Some(snapshot) = &target {
            reason =
                if !crate::worker::worker_authority(&mut tx, actor, snapshot.instance_id).await? {
                    Some("configure_forbidden")
                } else if !crate::worker::credential_authority(&mut tx, actor, snapshot).await? {
                    Some("credential_unavailable")
                } else {
                    current_target(&mut tx, snapshot, false).await?
                };
            if reason.is_none() {
                let unknown_query = format!(
                    "SELECT EXISTS(SELECT FROM quality_jobs j WHERE j.line_id=$1 AND j.target_version=$2 AND (j.status='unknown' OR (j.status NOT IN ('queued','running') AND {UNACCOUNTED_INTENT})))"
                );
                let unknown: bool = sqlx::query_scalar(&unknown_query)
                    .bind(line)
                    .bind(snapshot.registration_version)
                    .fetch_one(&mut *tx)
                    .await?;
                let busy: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT FROM quality_jobs WHERE line_id=$1 AND status IN ('queued','running'))"
                ).bind(line).fetch_one(&mut *tx).await?;
                reason = if unknown {
                    Some("prior_unknown")
                } else if busy {
                    Some("target_busy")
                } else {
                    None
                };
            }
        }
        // The scheduler owns exact plan/version approval and adapter registration.
        // This read model cannot certify those runtime capabilities.
        let value = json!({
            "line_id":line,
            "group_id":row.try_get::<String,_>("group_id")?,
            "site_id":row.try_get::<String,_>("site_id")?,
            "site_name":row.try_get::<String,_>("site_name")?,
            "group_name":row.try_get::<String,_>("group_name")?,
            "model_key":row.try_get::<String,_>("model_key")?,
            "model_name":row.try_get::<String,_>("model_name")?,
            "listed":row.try_get::<bool,_>("listed")?,
            "account_id":if row.try_get::<Option<String>,_>("account_name")?.is_some() { row.try_get::<Option<String>,_>("account_id")? } else { None },
            "account_name":row.try_get::<Option<String>,_>("account_name")?,
            "reason":reason,
            "source":target.as_ref().map(|t|t.source),
            "registration_version":target.as_ref().map(|t|t.registration_version),
            "request_token_ceiling":target.as_ref().map(|t|t.request_token_ceiling),
            "request_cost_micros_cny":target.as_ref().map(|t|t.request_cost_micros_cny),
            "executor_verified":false
        });
        tx.commit().await?;
        Ok(value)
    }
}
