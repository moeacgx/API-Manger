use crate::{
    Catalog, Error,
    domain::{valid_key, valid_name, validate_source_url},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;
use url::Url;

fn safe_evidence_url(raw: &str) -> Result<String, Error> {
    let validated = validate_source_url(raw)?;
    let mut url = Url::parse(&validated).map_err(|_| Error::Invalid)?;
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateVendor {
    pub key: String,
    pub name: String,
    pub evidence_url: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveGroupModelVendor {
    pub expected_group_version: i64,
    pub model_key: String,
    pub expected_attribution_version: i64,
    pub vendor_key: Option<String>,
    pub state: String,
    pub evidence_url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveModelVendorRule {
    pub namespace: String,
    pub identifier: String,
    pub expected_version: i64,
    pub vendor_key: Option<String>,
    pub evidence_url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelVendorRuleQuery {
    pub namespace: String,
    pub identifier: String,
}

#[derive(Debug, Serialize)]
pub struct VendorRecord {
    pub key: String,
    pub name: String,
    pub evidence_url: String,
    pub active: bool,
}

impl Catalog {
    pub async fn model_vendor_rule(&self, query: &ModelVendorRuleQuery) -> Result<Value, Error> {
        if !matches!(query.namespace.as_str(), "model_key" | "public_name")
            || query.identifier.is_empty()
            || query.identifier.len() > 200
            || query.identifier.trim() != query.identifier
            || query.identifier.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
        let row = sqlx::query("SELECT r.namespace,r.identifier,r.version,r.vendor_key,v.name vendor_name,r.evidence_url FROM catalog_latest_model_vendor r LEFT JOIN catalog_vendors v ON v.key=r.vendor_key WHERE r.namespace=$1 AND r.identifier=$2")
            .bind(&query.namespace).bind(&query.identifier).fetch_optional(&self.pool).await?;
        let Some(row) = row else {
            return Ok(
                json!({"namespace":query.namespace,"identifier":query.identifier,"version":0,"vendor_key":null,"vendor_name":null,"evidence_url":null,"state":"needs_review"}),
            );
        };
        Ok(
            json!({"namespace":row.try_get::<String,_>("namespace")?,"identifier":row.try_get::<String,_>("identifier")?,"version":row.try_get::<i64,_>("version")?,"vendor_key":row.try_get::<Option<String>,_>("vendor_key")?,"vendor_name":row.try_get::<Option<String>,_>("vendor_name")?,"evidence_url":row.try_get::<Option<String>,_>("evidence_url")?,"state":if row.try_get::<Option<String>,_>("vendor_key")?.is_some(){"confirmed"}else{"needs_review"}}),
        )
    }

    pub async fn vendors(&self) -> Result<Value, Error> {
        let rows = sqlx::query(
            "SELECT key,name,evidence_url,active FROM catalog_vendors WHERE active ORDER BY name COLLATE \"C\",key COLLATE \"C\"",
        )
        .fetch_all(&self.pool)
        .await?;
        let items = rows
            .iter()
            .map(|row| {
                Ok(VendorRecord {
                    key: row.try_get("key")?,
                    name: row.try_get("name")?,
                    evidence_url: row.try_get("evidence_url")?,
                    active: row.try_get("active")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()?;
        Ok(json!({"items":items}))
    }

    pub async fn create_vendor(&self, input: CreateVendor) -> Result<VendorRecord, Error> {
        if !valid_key(&input.key) || !valid_name(&input.name) {
            return Err(Error::Invalid);
        }
        let evidence_url = safe_evidence_url(&input.evidence_url)?;
        let mut tx = self.write_transaction().await?;
        let actor = self
            .identity
            .as_ref()
            .ok_or(Error::Unauthenticated)?
            .installation(&mut tx, true)
            .await?;
        let row = sqlx::query(
            "INSERT INTO catalog_vendors(key,name,evidence_url,actor_id) VALUES($1,$2,$3,$4) RETURNING key,name,evidence_url,active",
        )
        .bind(input.key)
        .bind(input.name)
        .bind(evidence_url)
        .bind(actor.id)
        .fetch_one(&mut *tx)
        .await?;
        let vendor = VendorRecord {
            key: row.try_get("key")?,
            name: row.try_get("name")?,
            evidence_url: row.try_get("evidence_url")?,
            active: row.try_get("active")?,
        };
        self.audit_write(&mut tx, &format!("vendor:{}", vendor.key), Some(1))
            .await?;
        tx.commit().await?;
        Ok(vendor)
    }

    pub async fn group_vendor_attributions(&self, group_id: &str) -> Result<Value, Error> {
        let mut conn = self.pool.acquire().await?;
        let _actor = self
            .identity
            .as_ref()
            .ok_or(Error::Unauthenticated)?
            .installation(&mut conn, false)
            .await?;
        let group = sqlx::query("SELECT site_id,version FROM catalog_groups WHERE id=$1")
            .bind(group_id)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(Error::NotFound)?;
        let site_id: String = group.try_get("site_id")?;
        let group_version: i64 = group.try_get("version")?;
        let items: Vec<Value> = sqlx::query_scalar(
            "SELECT jsonb_build_object('model_key',a.model_key,'vendor_key',a.vendor_key,'vendor_name',v.name,'state',a.state,'evidence_url',a.evidence_url,'version',a.version,'actor_id',a.actor_id,'updated_at',a.updated_at) FROM catalog_group_model_vendors a LEFT JOIN catalog_vendors v ON v.key=a.vendor_key WHERE a.group_id=$1 ORDER BY a.model_key COLLATE \"C\"",
        )
        .bind(group_id)
        .fetch_all(&mut *conn)
        .await?;
        Ok(
            json!({"site_id":site_id,"group_id":group_id,"group_version":group_version,"items":items}),
        )
    }

    pub async fn save_group_model_vendor(
        &self,
        group_id: &str,
        input: SaveGroupModelVendor,
    ) -> Result<Value, Error> {
        if input.expected_group_version < 1
            || input.expected_attribution_version < 0
            || input.model_key.trim() != input.model_key
            || input.model_key.is_empty()
            || input.model_key.len() > 200
            || input.model_key.chars().any(char::is_control)
            || !matches!(input.state.as_str(), "confirmed" | "needs_review")
        {
            return Err(Error::Invalid);
        }
        let evidence = input
            .evidence_url
            .as_deref()
            .map(safe_evidence_url)
            .transpose()?;
        if input.state == "confirmed" && (input.vendor_key.is_none() || evidence.is_none())
            || input.state == "needs_review" && input.vendor_key.is_some()
        {
            return Err(Error::Invalid);
        }
        if input.vendor_key.as_ref().is_some_and(|key| !valid_key(key)) {
            return Err(Error::Invalid);
        }

        let mut tx = self.write_transaction().await?;
        let actor = self
            .identity
            .as_ref()
            .ok_or(Error::Unauthenticated)?
            .installation(&mut tx, true)
            .await?;
        let current_group: (String, i64) =
            sqlx::query_as("SELECT site_id,version FROM catalog_groups WHERE id=$1 FOR UPDATE")
                .bind(group_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(Error::NotFound)?;
        if current_group.1 != input.expected_group_version {
            return Err(Error::Conflict);
        }
        let linked: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM catalog_lines WHERE group_id=$1 AND model_key=$2)",
        )
        .bind(group_id)
        .bind(&input.model_key)
        .fetch_one(&mut *tx)
        .await?;
        if !linked {
            return Err(Error::NotFound);
        }
        if let Some(vendor_key) = &input.vendor_key {
            let active: bool =
                sqlx::query_scalar("SELECT active FROM catalog_vendors WHERE key=$1 FOR SHARE")
                    .bind(vendor_key)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or(Error::NotFound)?;
            if !active {
                return Err(Error::Invalid);
            }
        }
        let current: Option<i64> = sqlx::query_scalar(
            "SELECT version FROM catalog_group_model_vendors WHERE group_id=$1 AND model_key=$2 FOR UPDATE",
        )
        .bind(group_id)
        .bind(&input.model_key)
        .fetch_optional(&mut *tx)
        .await?;
        if current.unwrap_or(0) != input.expected_attribution_version {
            return Err(Error::Conflict);
        }
        let next_attribution_version = input.expected_attribution_version + 1;
        sqlx::query(
            "INSERT INTO catalog_group_model_vendors(group_id,model_key,vendor_key,state,evidence_url,version,actor_id) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(group_id,model_key) DO UPDATE SET vendor_key=EXCLUDED.vendor_key,state=EXCLUDED.state,evidence_url=EXCLUDED.evidence_url,version=EXCLUDED.version,actor_id=EXCLUDED.actor_id,updated_at=clock_timestamp()",
        )
        .bind(group_id)
        .bind(&input.model_key)
        .bind(&input.vendor_key)
        .bind(&input.state)
        .bind(&evidence)
        .bind(next_attribution_version)
        .bind(actor.id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO catalog_group_model_vendor_history(group_id,model_key,vendor_key,state,evidence_url,version,actor_id) VALUES($1,$2,$3,$4,$5,$6,$7)",
        )
        .bind(group_id)
        .bind(&input.model_key)
        .bind(&input.vendor_key)
        .bind(&input.state)
        .bind(&evidence)
        .bind(next_attribution_version)
        .bind(actor.id)
        .execute(&mut *tx)
        .await?;
        self.audit_write(&mut tx, group_id, Some(next_attribution_version))
            .await?;
        let result = json!({
            "group_id":group_id,
            "site_id":current_group.0,
            "group_version":current_group.1,
            "model_key":input.model_key,
            "vendor_key":input.vendor_key,
            "state":input.state,
            "evidence_url":evidence,
            "version":next_attribution_version
        });
        tx.commit().await?;
        Ok(result)
    }

    pub async fn save_model_vendor_rule(&self, input: SaveModelVendorRule) -> Result<Value, Error> {
        if !matches!(input.namespace.as_str(), "model_key" | "public_name")
            || input.identifier.is_empty()
            || input.identifier.len() > 200
            || input.identifier.trim() != input.identifier
            || input.identifier.chars().any(char::is_control)
            || input.expected_version < 0
            || input.vendor_key.as_ref().is_some_and(|key| !valid_key(key))
        {
            return Err(Error::Invalid);
        }
        let evidence = input
            .evidence_url
            .as_deref()
            .map(safe_evidence_url)
            .transpose()?;
        if input.vendor_key.is_some() != evidence.is_some() {
            return Err(Error::Invalid);
        }
        let mut tx = self.write_transaction().await?;
        let actor = self
            .identity
            .as_ref()
            .ok_or(Error::Unauthenticated)?
            .installation(&mut tx, true)
            .await?;
        if let Some(key) = &input.vendor_key {
            let active: bool =
                sqlx::query_scalar("SELECT active FROM catalog_vendors WHERE key=$1 FOR SHARE")
                    .bind(key)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or(Error::NotFound)?;
            if !active {
                return Err(Error::Invalid);
            }
        }
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1 || ':' || $2,0))")
            .bind(&input.namespace)
            .bind(&input.identifier)
            .execute(&mut *tx)
            .await?;
        let current: i64 = sqlx::query_scalar("SELECT coalesce(max(version),0) FROM catalog_model_vendor_rules WHERE namespace=$1 AND identifier=$2")
            .bind(&input.namespace).bind(&input.identifier).fetch_one(&mut *tx).await?;
        if current != input.expected_version {
            return Err(Error::Conflict);
        }
        let version = current + 1;
        sqlx::query("INSERT INTO catalog_model_vendor_rules(namespace,identifier,version,vendor_key,evidence_url,actor_id) VALUES($1,$2,$3,$4,$5,$6)")
            .bind(&input.namespace).bind(&input.identifier).bind(version).bind(&input.vendor_key).bind(&evidence).bind(actor.id).execute(&mut *tx).await?;
        let digest =
            Sha256::digest(format!("{}\0{}", input.namespace, input.identifier).as_bytes());
        let resource = format!("vendor-rule-{:x}", digest);
        self.audit_write(&mut tx, &resource, Some(version)).await?;
        tx.commit().await?;
        Ok(
            json!({"namespace":input.namespace,"identifier":input.identifier,"version":version,"vendor_key":input.vendor_key,"state":if input.vendor_key.is_some(){"confirmed"}else{"needs_review"},"evidence_url":evidence}),
        )
    }
}
