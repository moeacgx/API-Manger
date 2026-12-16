use crate::{Catalog, Error, MAX_METADATA_VERSION, ManualCreate, metadata_name};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountEdit {
    pub display_name: String,
    pub expected_version: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyAccountResolve {
    pub expected_account_version: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenHistoryQuery {
    pub page: Option<u32>,
    pub limit: Option<u32>,
}

impl Catalog {
    async fn account_site(
        &self,
        conn: &mut PgConnection,
        site: &str,
        write: bool,
    ) -> Result<i64, Error> {
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        let actor = identity.installation(conn, write).await?;
        if actor.role != api_manger_access::Role::Administrator {
            return Err(Error::Forbidden);
        }
        let lock = if write {
            "FOR NO KEY UPDATE"
        } else {
            "FOR SHARE"
        };
        // The first account must be accessible before the first login is saved.
        sqlx::query_scalar::<_, String>(&format!(
            "SELECT id FROM catalog_sites WHERE id=$1 {lock}"
        ))
        .bind(site)
        .fetch_one(conn)
        .await?;
        Ok(actor.id)
    }

    pub async fn site_accounts(&self, site: &str) -> Result<Value, Error> {
        let mut tx = self.pool.begin().await?;
        let actor = self.account_site(&mut tx, site, false).await?;
        let result = sqlx::query_scalar::<_, Value>(r#"
            SELECT jsonb_build_object('site_id',$1::text,
              'legacy_pending',EXISTS(SELECT FROM catalog_legacy_connection_review WHERE site_id=$1 AND resolved_at IS NULL),
              'items',COALESCE(jsonb_agg(jsonb_build_object(
                'id',a.id,'display_name',a.display_name,'version',a.version,
                'source',a.source_instance,'channel_id',a.channel_id,
                'platform',(SELECT f.data->>'platform' FROM catalog_apw_facts f WHERE f.batch=a.apw_batch AND f.kind='channels' AND f.data->>'id'=a.channel_id LIMIT 1),
                'configured',c.version IS NOT NULL,'verified_at',c.verified_at
              ) ORDER BY a.display_name COLLATE "C",a.id),'[]'::jsonb))
            FROM catalog_account_directory a
            LEFT JOIN catalog_site_api_connections c ON c.site_id=a.site_id AND c.account_id=a.id
            WHERE a.site_id=$1 AND (a.actor_id IS NULL OR a.actor_id=$2)
        "#).bind(site).bind(actor).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn token_history(
        &self,
        site: &str,
        account: &str,
        query: TokenHistoryQuery,
    ) -> Result<Value, Error> {
        let page = i64::from(query.page.unwrap_or(1));
        let limit = i64::from(query.limit.unwrap_or(10));
        if page == 0 || !(1..=50).contains(&limit) || account.is_empty() || account.len() > 512 {
            return Err(Error::Invalid);
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout='4s'")
            .execute(&mut *tx)
            .await?;
        let actor = self.account_site(&mut tx, site, false).await?;
        let result = sqlx::query_scalar::<_, Value>(include_str!("token_history.sql"))
            .bind(site)
            .bind(account)
            .bind(actor)
            .bind(page)
            .bind(limit)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::NotFound)?;
        if self.account_site(&mut tx, site, false).await? != actor {
            return Err(Error::Unauthenticated);
        }
        tx.commit().await?;
        Ok(result)
    }

    pub async fn edit_account(
        &self,
        site: &str,
        account_id: String,
        input: AccountEdit,
    ) -> Result<Value, Error> {
        let name = metadata_name(&input.display_name)?;
        let mut tx = self.pool.begin().await?;
        let actor = self.account_site(&mut tx, site, true).await?;
        let row = match account_id.as_str() {
            "" if input.expected_version == 0 => {
                sqlx::query("INSERT INTO catalog_upstream_accounts(site_id,display_name) VALUES($1,$2) RETURNING id,version")
                    .bind(site).bind(&name).fetch_one(&mut *tx).await?
            }
            id if (1..MAX_METADATA_VERSION).contains(&input.expected_version) => {
                sqlx::query("UPDATE catalog_upstream_accounts a SET display_name=$3,version=a.version+1 FROM catalog_account_directory d WHERE a.site_id=$1 AND a.id=$2 AND d.id=a.id AND (d.actor_id IS NULL OR d.actor_id=$4) AND a.version=$5 RETURNING a.id,a.version")
                    .bind(site).bind(id).bind(&name).bind(actor).bind(input.expected_version)
                    .fetch_optional(&mut *tx).await?.ok_or(Error::Conflict)?
            }
            _ => return Err(Error::Invalid),
        };
        let id: String = row.try_get("id")?;
        let version: i64 = row.try_get("version")?;
        self.audit_write(&mut tx, &id, Some(version)).await?;
        tx.commit().await?;
        Ok(json!({"site_id":site,"id":id,"version":version,"display_name":name}))
    }

    pub async fn resolve_legacy_account(
        &self,
        site: &str,
        account_id: &str,
        expected_version: i64,
    ) -> Result<Value, Error> {
        if !(1..MAX_METADATA_VERSION).contains(&expected_version) {
            return Err(Error::Invalid);
        }
        let mut tx = self.pool.begin().await?;
        let actor = self.account_site(&mut tx, site, true).await?;
        let target_version: Option<i64> = sqlx::query_scalar(
            "SELECT version FROM catalog_account_directory WHERE site_id=$1 AND id=$2 FOR UPDATE",
        )
        .bind(site)
        .bind(account_id)
        .fetch_optional(&mut *tx)
        .await?;
        if target_version != Some(expected_version) {
            return Err(Error::Conflict);
        }
        let account_row:Option<(Option<String>,Option<i64>)>=sqlx::query_as("SELECT apw_batch,actor_id FROM catalog_upstream_accounts WHERE site_id=$1 AND id=$2 FOR UPDATE")
            .bind(site).bind(account_id).fetch_optional(&mut *tx).await?;
        let Some((_source_batch, owner)) = account_row else {
            return Err(Error::Invalid);
        };
        if owner.is_some_and(|owner| owner != actor) {
            return Err(Error::Forbidden);
        }
        let legacy:Option<(i64,i64)>=sqlx::query_as("SELECT connection_version,grant_count FROM catalog_legacy_connection_review WHERE site_id=$1 AND resolved_at IS NULL FOR UPDATE")
            .bind(site).fetch_optional(&mut *tx).await?;
        let (legacy_version, expected_grants) = legacy.ok_or(Error::NotFound)?;
        let connection_scope:Option<(String,String,String,i64)>=sqlx::query_as("SELECT api_base_url,method,encode(sealed,'hex'),version FROM catalog_site_api_connections WHERE site_id=$1 AND account_id IS NULL")
            .bind(site).fetch_optional(&mut *tx).await?;
        let old_grants: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM catalog_site_api_grants WHERE site_id=$1 AND account_id IS NULL",
        )
        .bind(site)
        .fetch_one(&mut *tx)
        .await?;
        if old_grants != expected_grants
            || connection_scope
                .as_ref()
                .is_some_and(|row| row.3 != legacy_version)
        {
            return Err(Error::Conflict);
        }
        sqlx::query("UPDATE catalog_legacy_connection_review SET resolved_at=clock_timestamp() WHERE site_id=$1 AND resolved_at IS NULL")
            .bind(site).execute(&mut *tx).await?;
        let connection=sqlx::query("UPDATE catalog_site_api_connections SET account_id=$2 WHERE site_id=$1 AND account_id IS NULL AND version=$3")
            .bind(site).bind(account_id).bind(legacy_version).execute(&mut *tx).await?;
        if connection.rows_affected() != u64::from(connection_scope.is_some()) {
            return Err(Error::Conflict);
        }
        let moved=sqlx::query("UPDATE catalog_site_api_grants SET account_id=$2 WHERE site_id=$1 AND account_id IS NULL")
            .bind(site).bind(account_id).execute(&mut *tx).await?;
        if moved.rows_affected() != expected_grants as u64 {
            return Err(Error::Conflict);
        }
        sqlx::query("UPDATE catalog_site_api_audit SET account_id=$2 WHERE site_id=$1 AND account_id IS NULL")
            .bind(site).bind(account_id).execute(&mut *tx).await?;
        sqlx::query("UPDATE catalog_upstream_accounts SET version=version+1 WHERE site_id=$1 AND id=$2 AND version=$3")
            .bind(site).bind(account_id).bind(expected_version).execute(&mut *tx).await?;
        self.audit_write(&mut tx, account_id, Some(expected_version + 1))
            .await?;
        sqlx::query("UPDATE catalog_legacy_connection_review SET state='needs_review' WHERE site_id=$1 AND resolved_at IS NOT NULL")
            .bind(site).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(
            json!({"site_id":site,"id":account_id,"version":expected_version+1,"connection_moved":connection.rows_affected()==1,"legacy_reference":connection_scope.map(|(address,method,ciphertext,_)|json!({"api_base_url":address,"method":method,"sealed_sha256":format!("{:x}",sha2::Sha256::digest(ciphertext.as_bytes()))}))}),
        )
    }

    pub async fn create_account_group(
        &self,
        site: &str,
        account: &str,
        input: &ManualCreate,
    ) -> Result<Value, Error> {
        let name = input.validate()?;
        let mut tx = self.pool.begin().await?;
        let actor = self.account_site(&mut tx, site, true).await?;
        let version: i64 = sqlx::query_scalar("SELECT a.version FROM catalog_upstream_accounts a WHERE a.site_id=$1 AND a.id=$2 AND (a.apw_batch IS NULL OR EXISTS(SELECT FROM access_personal_scope p WHERE p.actor_id=a.actor_id AND p.instance_id=a.instance_id AND p.actor_id=$3)) FOR UPDATE")
            .bind(site).bind(account).bind(actor).fetch_optional(&mut *tx).await?.ok_or(Error::NotFound)?;
        if version != input.expected_parent_version {
            return Err(Error::Conflict);
        }
        // Keep the old site/key invariant while storing the true source key on the account edge.
        let upstream_key = format!(
            "acct_{}",
            Sha256::digest(json!([account, &input.stable_key]).to_string().as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let group: String = sqlx::query_scalar(
            r#"
            INSERT INTO catalog_groups(site_id,upstream_key,name,listed)
            VALUES($1,$2,$3,false)
            RETURNING id
        "#,
        )
        .bind(site)
        .bind(&upstream_key)
        .bind(&name)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO catalog_account_groups(site_id,account_id,group_id,upstream_key) VALUES($1,$2,$3,$4)")
            .bind(site).bind(account).bind(&group).bind(&input.stable_key).execute(&mut *tx).await?;
        self.audit_write(&mut tx, &group, Some(1)).await?;
        tx.commit().await?;
        Ok(
            json!({"site_id":site,"account_id":account,"group_id":group,"upstream_key":input.stable_key,"listed":false}),
        )
    }
}
