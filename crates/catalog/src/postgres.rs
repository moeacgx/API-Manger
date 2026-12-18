use chrono::{DateTime, Timelike, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row, postgres::PgRow};

use crate::{
    Error,
    domain::{
        Eligibility, Quote, QuoteInput, normalize_entry, valid_key, valid_name, validate_source_url,
    },
};

#[derive(Clone)]
pub struct Catalog {
    pub(crate) pool: PgPool,
    pub(crate) identity: Option<api_manger_access::authorization::RequestIdentity>,
}

#[derive(Debug, Serialize)]
pub struct Site {
    pub id: String,
    pub name: String,
    pub entry_url: String,
    pub collection_state: &'static str,
    pub authorization_state: String,
    pub group_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configured_count: Option<i64>,
    pub review_required: bool,
    pub version: i64,
}
#[derive(Debug)]
pub struct CachedSiteIcon {
    pub source_id: String,
    pub stable_id: String,
    pub config_version: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
    pub width: i32,
    pub height: i32,
}
pub struct StoreSiteIcon<'a> {
    pub site_id: &'a str,
    pub source_id: &'a str,
    pub stable_id: &'a str,
    pub config_version: &'a str,
    pub bytes: &'a [u8],
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSite {
    pub name: String,
    pub entry_url: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineSearch {
    pub q: Option<String>,
    pub page: Option<u32>,
    pub limit: Option<u32>,
    pub model_key: Option<String>,
    pub category_key: Option<String>,
    pub tag_key: Option<String>,
    pub sort: Option<String>,
}

impl LineSearch {
    fn pagination(&self) -> Result<(i64, i64, i64), Error> {
        let page = i64::from(self.page.unwrap_or(1));
        let limit = i64::from(self.limit.unwrap_or(25));
        if page < 1
            || !(1..=100).contains(&limit)
            || self.q.as_ref().is_some_and(|q| q.len() > 200)
            || self
                .sort
                .as_deref()
                .is_some_and(|s| !matches!(s, "multiplier" | "name"))
        {
            return Err(Error::Invalid);
        }
        Ok((page, limit, (page - 1) * limit))
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectionState {
    Collected,
    Uncollected,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteSearch {
    pub discovery_source: Option<String>,
    pub q: Option<String>,
    pub page: Option<u32>,
    pub limit: Option<u32>,
    pub collection_state: Option<CollectionState>,
}

impl SiteSearch {
    fn pagination(&self) -> Result<(i64, i64, i64), Error> {
        if let Some(id) = &self.discovery_source
            && (id.len() > 64
                || !id.starts_with(|c: char| c.is_ascii_lowercase())
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'))
        {
            return Err(Error::Invalid);
        }
        let page = i64::from(self.page.unwrap_or(1));
        let limit = i64::from(self.limit.unwrap_or(25));
        if page < 1 || !(1..=100).contains(&limit) || self.q.as_ref().is_some_and(|q| q.len() > 200)
        {
            return Err(Error::Invalid);
        }
        Ok((page, limit, (page - 1) * limit))
    }
}

#[derive(Debug, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub page: i64,
    pub limit: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Tag {
    pub key: String,
    pub name: String,
    pub category_key: String,
    pub active: bool,
    pub description: String,
    pub match_prompt: String,
    pub exclude_prompt: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateTag {
    pub key: String,
    pub name: String,
    pub category_key: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub match_prompt: String,
    #[serde(default)]
    pub exclude_prompt: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Classification {
    #[serde(deserialize_with = "Option::deserialize")]
    pub category_key: Option<String>,
    pub tag_keys: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Line {
    pub id: String,
    pub model_key: String,
    pub model_name: String,
    pub listed: bool,
    pub site_id: String,
    pub site_name: String,
    pub group_id: String,
    pub group_name: String,
    pub group_listed: bool,
    pub collection_state: &'static str,
    pub authorization_state: String,
    pub category_key: Option<String>,
    pub confirmed_tag_keys: Vec<String>,
    pub quote: Quote,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub source: String,
    pub stable_id: String,
    pub revision_key: String,
    pub name: String,
    pub entry_url: String,
    pub source_url: String,
    pub captured_at: DateTime<Utc>,
    #[serde(default)]
    pub ambiguous: bool,
    pub payload: Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SnapshotReceipt {
    pub site_id: String,
    pub snapshot_id: String,
    pub review_required: bool,
}

pub(crate) const SITE_COLLECTION: &str = include_str!("site_collection.sql");
const LINE_SELECT: &str = "SELECT l.id,l.model_key,l.model_name,l.listed,g.id group_id,g.name group_name,g.listed group_listed,g.category_key,s.id site_id,s.name site_name,s.collected,s.authorization_state,s.review_required, ARRAY(SELECT tag_key FROM catalog_group_tags t WHERE t.group_id=g.id ORDER BY tag_key) confirmed_tag_keys,q.nominal_multiplier::text nominal,q.paid_cny::text paid,q.credited_usd::text credited,q.already_effective,q.currency,q.billing_unit,q.checked_at,q.valid_until,q.rank_multiplier::text rank_multiplier,q.rank_ready FROM catalog_lines l JOIN catalog_groups g ON g.id=l.group_id JOIN catalog_sites s ON s.id=g.site_id LEFT JOIN catalog_quotes q ON q.id=l.current_quote_id";

fn catalog_now() -> DateTime<Utc> {
    let now = Utc::now();
    // PostgreSQL timestamptz 精确到微秒；对齐后 SQL 排序与 Rust 报价状态使用同一时点。
    now.with_nanosecond((now.nanosecond() / 1_000) * 1_000)
        .expect("有效 UTC 时间可转换为微秒精度")
}

fn site(row: &PgRow, admin: bool) -> Result<Site, Error> {
    Ok(Site {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        entry_url: row.try_get("entry_url")?,
        collection_state: if row.try_get("collected")? {
            "collected"
        } else {
            "uncollected"
        },
        authorization_state: row.try_get("authorization_state")?,
        group_count: row.try_get("group_count")?,
        account_count: if admin {
            Some(row.try_get("account_count")?)
        } else {
            None
        },
        configured_count: if admin {
            Some(row.try_get("configured_count")?)
        } else {
            None
        },
        review_required: row.try_get("review_required")?,
        version: row.try_get("version")?,
    })
}

fn quote_input(row: &PgRow) -> Result<QuoteInput, Error> {
    fn decimal(row: &PgRow, key: &str) -> Result<Option<Decimal>, Error> {
        row.try_get::<Option<String>, _>(key)?
            .map(|s| s.parse().map_err(|_| Error::Unavailable))
            .transpose()
    }
    Ok(QuoteInput {
        nominal_multiplier: decimal(row, "nominal")?,
        paid_cny: decimal(row, "paid")?,
        credited_usd: decimal(row, "credited")?,
        already_effective: row
            .try_get::<Option<bool>, _>("already_effective")?
            .unwrap_or(false),
        currency: row.try_get("currency")?,
        billing_unit: row.try_get("billing_unit")?,
        checked_at: row.try_get("checked_at")?,
        valid_until: row.try_get("valid_until")?,
    })
}

fn line(row: &PgRow, now: DateTime<Utc>) -> Result<Line, Error> {
    Ok(Line {
        id: row.try_get("id")?,
        model_key: row.try_get("model_key")?,
        model_name: row.try_get("model_name")?,
        listed: row.try_get("listed")?,
        site_id: row.try_get("site_id")?,
        site_name: row.try_get("site_name")?,
        group_id: row.try_get("group_id")?,
        group_name: row.try_get("group_name")?,
        group_listed: row.try_get("group_listed")?,
        collection_state: if row.try_get("collected")? {
            "collected"
        } else {
            "uncollected"
        },
        authorization_state: row.try_get("authorization_state")?,
        category_key: row.try_get("category_key")?,
        confirmed_tag_keys: row.try_get("confirmed_tag_keys")?,
        quote: quote_input(row)?.evaluate(now),
    })
}

impl Catalog {
    pub fn authorized(
        pool: PgPool,
        identity: api_manger_access::authorization::RequestIdentity,
    ) -> Self {
        Self {
            pool,
            identity: Some(identity),
        }
    }
    pub(crate) async fn write_transaction(
        &self,
    ) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await?;
        if let Some(identity) = &self.identity {
            identity.installation(&mut tx, true).await?;
        }
        Ok(tx)
    }

    pub(crate) async fn audit_write(
        &self,
        conn: &mut sqlx::PgConnection,
        resource: &str,
        version: Option<i64>,
    ) -> Result<(), Error> {
        if let Some(identity) = &self.identity {
            let version = match version {
                Some(v) => v,
                None => {
                    sqlx::query_scalar("SELECT version FROM catalog_sites WHERE id=$1")
                        .bind(resource)
                        .fetch_one(&mut *conn)
                        .await?
                }
            };
            identity
                .audit_resource(conn, None, "catalog_write", resource, version, "committed")
                .await?;
        }
        Ok(())
    }
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            identity: None,
        }
    }

    /// 分批使用领域 Decimal 规则回填新增的数据库排序键，不让 SQL 重算价格。
    pub async fn backfill_quote_rank_keys(&self) -> Result<(), Error> {
        let now = catalog_now();
        loop {
            let rows = sqlx::query("SELECT id,nominal_multiplier::text nominal,paid_cny::text paid,credited_usd::text credited,already_effective,currency,billing_unit,checked_at,valid_until FROM catalog_quotes WHERE NOT rank_ready ORDER BY id LIMIT 100")
                .fetch_all(&self.pool).await?;
            if rows.is_empty() {
                return Ok(());
            }
            for row in rows {
                let id: String = row.try_get("id")?;
                let rank = quote_input(&row)?.evaluate(now).effective_multiplier;
                sqlx::query("UPDATE catalog_quotes SET rank_multiplier=$2::numeric,rank_ready=true WHERE id=$1 AND NOT rank_ready")
                    .bind(id).bind(rank).execute(&self.pool).await?;
            }
        }
    }

    async fn directory_viewer(&self) -> Result<(Option<i64>, bool), Error> {
        let Some(identity) = &self.identity else {
            return Ok((None, false));
        };
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='1s'")
            .execute(&mut *tx)
            .await?;
        let actor = identity.installation(&mut tx, false).await?;
        tx.commit().await?;
        Ok((
            Some(actor.id),
            actor.role == api_manger_access::Role::Administrator,
        ))
    }

    pub async fn site(&self, id: &str) -> Result<Site, Error> {
        let (actor, admin) = self.directory_viewer().await?;
        let row = sqlx::query(&format!("WITH viewer AS (SELECT $2::bigint actor_id), {SITE_COLLECTION}
            SELECT s.*, (SELECT count(*) FROM catalog_groups g WHERE g.site_id=s.id) group_count FROM directory_sites s WHERE s.id=$1"))
            .bind(id).bind(actor).fetch_one(&self.pool).await?;
        site(&row, admin)
    }

    pub async fn sites(&self, search: &SiteSearch) -> Result<Page<Site>, Error> {
        let (page, limit, offset) = search.pagination()?;
        let collected = search
            .collection_state
            .map(|state| matches!(state, CollectionState::Collected));
        let (actor, admin) = self.directory_viewer().await?;
        // 总数和分页共用同一快照，空页也保留完整筛选总数。
        let filter = " WHERE ($2::boolean IS NULL OR s.collected=$2)
            AND ($3::text IS NULL OR EXISTS (SELECT 1 FROM catalog_sources c
                WHERE c.site_id=s.id AND c.source='discovery:' || $3))
            AND ($1::text IS NULL OR strpos(lower(s.name || ' ' || s.entry_url),lower($1))>0 OR EXISTS(SELECT 1 FROM catalog_groups g WHERE g.site_id=s.id AND strpos(lower(g.name),lower($1))>0))";
        let rows = sqlx::query(&format!(
            "WITH viewer AS (SELECT $6::bigint actor_id), {SITE_COLLECTION},
             matched AS MATERIALIZED (SELECT s.* FROM directory_sites s{filter}),
             page_rows AS (SELECT m.*,(SELECT count(*) FROM catalog_groups g WHERE g.site_id=m.id) group_count
                           FROM matched m ORDER BY m.name,m.id LIMIT $4 OFFSET $5)
             SELECT totals.total,p.* FROM (SELECT count(*) total FROM matched) totals
             LEFT JOIN page_rows p ON true ORDER BY p.name,p.id"
        ))
        .bind(&search.q)
        .bind(collected)
        .bind(&search.discovery_source)
        .bind(limit)
        .bind(offset)
        .bind(actor)
        .fetch_all(&self.pool)
        .await?;
        let total: i64 = rows.first().ok_or(Error::Unavailable)?.try_get("total")?;
        let items = if total <= offset {
            vec![]
        } else {
            rows.iter()
                .map(|row| site(row, admin))
                .collect::<Result<_, _>>()?
        };
        Ok(Page {
            items,
            total,
            page,
            limit,
        })
    }

    pub async fn create_site(&self, input: CreateSite) -> Result<Site, Error> {
        if !valid_name(&input.name) {
            return Err(Error::Invalid);
        }
        let entry = normalize_entry(&input.entry_url)?;
        let mut tx = self.write_transaction().await?;
        // 所有身份写入共用事务锁，避免“查不到后分别插入”的并发窗口。
        sqlx::query("SELECT pg_advisory_xact_lock(20002)")
            .execute(&mut *tx)
            .await?;
        let existing: Option<String> =
            sqlx::query_scalar("SELECT site_id FROM catalog_identities WHERE entry_url=$1")
                .bind(&entry)
                .fetch_optional(&mut *tx)
                .await?;
        let id = if let Some(id) = existing {
            id
        } else {
            let id: String = sqlx::query_scalar("INSERT INTO catalog_sites(name,entry_url,collected) VALUES($1,$2,false) RETURNING id")
                .bind(input.name).bind(&entry).fetch_one(&mut *tx).await?;
            sqlx::query("INSERT INTO catalog_identities(entry_url,site_id,confirmed_by) VALUES($1,$2,'entry')")
                .bind(&entry).bind(&id).execute(&mut *tx).await?;
            id
        };
        self.audit_write(&mut tx, &id, None).await?;
        tx.commit().await?;
        self.site(&id).await
    }

    pub async fn collect_site(&self, id: &str) -> Result<Site, Error> {
        // Compatibility endpoint: a public record alone cannot collect a site.
        let current = self.site(id).await?;
        if current.collection_state != "collected" {
            return Err(Error::Conflict);
        }
        Ok(current)
    }

    pub async fn add_alias(&self, id: &str, entry_url: &str) -> Result<(), Error> {
        let entry = normalize_entry(entry_url)?;
        let mut tx = self.write_transaction().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(20002)")
            .execute(&mut *tx)
            .await?;
        let existing: Option<String> =
            sqlx::query_scalar("SELECT site_id FROM catalog_identities WHERE entry_url=$1")
                .bind(&entry)
                .fetch_optional(&mut *tx)
                .await?;
        if existing.as_deref().is_some_and(|other| other != id) {
            return Err(Error::Conflict);
        }
        sqlx::query("INSERT INTO catalog_identities(entry_url,site_id,confirmed_by) VALUES($1,$2,'administrator') ON CONFLICT(entry_url) DO NOTHING")
            .bind(entry).bind(id).execute(&mut *tx).await?;
        if sqlx::query("SELECT 1 FROM catalog_sites WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .is_none()
        {
            return Err(Error::NotFound);
        }
        self.audit_write(&mut tx, id, None).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn record_snapshot(&self, input: Snapshot) -> Result<SnapshotReceipt, Error> {
        if input.source.is_empty()
            || input.source.len() > 100
            || input.stable_id.is_empty()
            || input.stable_id.len() > 500
            || input.revision_key.is_empty()
            || input.revision_key.len() > 200
            || !valid_name(&input.name)
        {
            return Err(Error::Invalid);
        }
        validate_source_url(&input.source_url)?;
        normalize_entry(&input.entry_url)?;
        let mut tx = self.write_transaction().await?;
        let result = Self::record_snapshot_in(&mut tx, input).await?;
        tx.commit().await?;
        Ok(result)
    }

    /// ???????????????????????????????
    pub async fn record_snapshot_in(
        tx: &mut sqlx::PgConnection,
        input: Snapshot,
    ) -> Result<SnapshotReceipt, Error> {
        if input.source.is_empty()
            || input.source.len() > 100
            || input.stable_id.is_empty()
            || input.stable_id.len() > 500
            || input.revision_key.is_empty()
            || input.revision_key.len() > 200
            || !valid_name(&input.name)
        {
            return Err(Error::Invalid);
        }
        let source_url = validate_source_url(&input.source_url)?;
        let entry = normalize_entry(&input.entry_url)?;
        // 所有 snapshot 写入先获取 discovery operation 锁，使分页水位对应已提交前缀。
        sqlx::query("SELECT pg_advisory_xact_lock(20003)")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SELECT pg_advisory_xact_lock(20002)")
            .execute(&mut *tx)
            .await?;
        // ????????????????????????????????
        let known = sqlx::query("SELECT c.id,c.site_id,s.entry_url,s.review_required FROM catalog_sources c JOIN catalog_sites s ON s.id=c.site_id WHERE c.source=$1 AND c.stable_id=$2")
            .bind(&input.source).bind(&input.stable_id).fetch_optional(&mut *tx).await?;
        let existing: Option<String> =
            sqlx::query_scalar("SELECT site_id FROM catalog_identities WHERE entry_url=$1")
                .bind(&entry)
                .fetch_optional(&mut *tx)
                .await?;
        let (source_id, site_id, review, changed) = if let Some(row) = known {
            let id: String = row.try_get("site_id")?;
            let original: String = row.try_get("entry_url")?;
            let changed = original != entry && existing.as_deref() != Some(&id);
            let review = input.ambiguous || changed || row.try_get::<bool, _>("review_required")?;
            (row.try_get::<String, _>("id")?, id, review, changed)
        } else {
            let (id, review) = if let Some(id) = existing.filter(|_| !input.ambiguous) {
                let review: bool =
                    sqlx::query_scalar("SELECT review_required FROM catalog_sites WHERE id=$1")
                        .bind(&id)
                        .fetch_one(&mut *tx)
                        .await?;
                (id, review)
            } else {
                let same_name: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM catalog_sites WHERE lower(name)=lower($1))",
                )
                .bind(&input.name)
                .fetch_one(&mut *tx)
                .await?;
                let review = input.ambiguous || same_name;
                let id: String = sqlx::query_scalar("INSERT INTO catalog_sites(name,entry_url,review_required) VALUES($1,$2,$3) RETURNING id")
                    .bind(&input.name).bind(&entry).bind(review).fetch_one(&mut *tx).await?;
                // ???????????????????????????????
                if !input.ambiguous {
                    sqlx::query("INSERT INTO catalog_identities(entry_url,site_id,confirmed_by) VALUES($1,$2,'entry')")
                        .bind(&entry).bind(&id).execute(&mut *tx).await?;
                }
                (id, review)
            };
            let source_id: String = sqlx::query_scalar("INSERT INTO catalog_sources(source,stable_id,site_id) VALUES($1,$2,$3) RETURNING id")
                .bind(&input.source).bind(&input.stable_id).bind(&id).fetch_one(&mut *tx).await?;
            (source_id, id, review, false)
        };
        // ???????????????????????????????
        let payload =
            json!({"claimed_name": input.name, "claimed_entry_url":entry, "fields":input.payload});
        let duplicate: Option<String> = sqlx::query_scalar("SELECT id FROM catalog_snapshots WHERE source_id=$1 AND url=$2 AND payload=$3 AND review_required=$4 ORDER BY captured_at,id LIMIT 1")
            .bind(&source_id).bind(&source_url).bind(&payload).bind(review).fetch_optional(&mut *tx).await?;
        let snapshot_id = if let Some(id) = duplicate {
            id
        } else {
            // ????????????????/????????????
            sqlx::query_scalar("INSERT INTO catalog_snapshots(source_id,revision_key,url,captured_at,payload,review_required) VALUES($1, CASE WHEN $7 THEN $2 || ':identity:' || md5($8) ELSE $2 END,$3,$4,$5,$6) ON CONFLICT(source_id,revision_key) DO UPDATE SET revision_key=EXCLUDED.revision_key RETURNING id")
                .bind(&source_id).bind(input.revision_key).bind(source_url).bind(input.captured_at).bind(payload).bind(review).bind(changed || input.ambiguous).bind(format!("{entry}:{}",input.ambiguous))
                .fetch_one(&mut *tx).await?
        };
        Ok(SnapshotReceipt {
            site_id,
            snapshot_id,
            review_required: review,
        })
    }

    pub async fn resolve_ambiguity(&self, id: &str, canonical_entry: &str) -> Result<(), Error> {
        let entry = normalize_entry(canonical_entry)?;
        let mut tx = self.write_transaction().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(20002)")
            .execute(&mut *tx)
            .await?;
        let collision: Option<String> =
            sqlx::query_scalar("SELECT site_id FROM catalog_identities WHERE entry_url=$1")
                .bind(&entry)
                .fetch_optional(&mut *tx)
                .await?;
        if collision.as_deref().is_some_and(|other| other != id) {
            return Err(Error::Conflict);
        }
        sqlx::query("UPDATE catalog_sites SET entry_url=$2,review_required=false,version=version+1 WHERE id=$1").bind(id).bind(&entry).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO catalog_identities(entry_url,site_id,confirmed_by) VALUES($1,$2,'administrator') ON CONFLICT(entry_url) DO NOTHING").bind(entry).bind(id).execute(&mut *tx).await?;
        self.audit_write(&mut tx, id, None).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn set_authorization(&self, id: &str, state: &str) -> Result<(), Error> {
        if !matches!(state, "unconfigured" | "authorized" | "expired") {
            return Err(Error::Invalid);
        }
        let mut tx = self.write_transaction().await?;
        let result = sqlx::query(
            "UPDATE catalog_sites SET authorization_state=$2,version=version+1 WHERE id=$1 AND ($2<>'authorized' OR NOT review_required)",
        )
        .bind(id)
        .bind(state)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn create_tag(&self, input: CreateTag) -> Result<Tag, Error> {
        if self.identity.is_some() {
            return self.create_legacy_taxonomy_tag(input).await;
        }
        if !valid_key(&input.key)
            || !valid_name(&input.name)
            || input.description.len() > 4000
            || input.match_prompt.len() > 4000
            || input.exclude_prompt.len() > 4000
        {
            return Err(Error::Invalid);
        }
        let mut tx = self.write_transaction().await?;
        let result=sqlx::query_as::<_,Tag>("INSERT INTO catalog_tags(key,name,category_key,description,match_prompt,exclude_prompt) VALUES($1,$2,$3,$4,$5,$6) RETURNING key,name,category_key,active,description,match_prompt,exclude_prompt")
            .bind(input.key).bind(input.name).bind(input.category_key).bind(input.description).bind(input.match_prompt).bind(input.exclude_prompt).fetch_one(&mut *tx).await?;
        self.audit_write(&mut tx, &result.key, Some(1)).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn tags(&self) -> Result<Vec<Tag>, Error> {
        Ok(sqlx::query_as("SELECT key,name,category_key,active,description,match_prompt,exclude_prompt FROM catalog_tags ORDER BY key").fetch_all(&self.pool).await?)
    }

    pub async fn classify(
        &self,
        id: &str,
        expected_version: i64,
        input: Classification,
    ) -> Result<(), Error> {
        self.classify_with_policy(id, expected_version, input, None)
            .await
    }

    pub async fn classify_with_policy(
        &self,
        id: &str,
        expected_version: i64,
        input: Classification,
        expected_policy_version: Option<i64>,
    ) -> Result<(), Error> {
        if expected_version < 1
            || input
                .category_key
                .as_deref()
                .is_some_and(|key| !valid_key(key))
            || (input.category_key.is_none() && !input.tag_keys.is_empty())
            || input.tag_keys.iter().any(|key| !valid_key(key))
        {
            return Err(Error::Invalid);
        }
        let mut keys = input.tag_keys;
        keys.sort();
        keys.dedup();
        let mut tx = self.write_transaction().await?;
        let actor_id = if let Some(identity) = &self.identity {
            Some(identity.lock(&mut tx).await?.id)
        } else {
            None
        };
        if let Some(expected) = expected_policy_version {
            let current: i64 = sqlx::query_scalar(
                "SELECT version FROM catalog_taxonomy_policy WHERE singleton FOR SHARE",
            )
            .fetch_one(&mut *tx)
            .await?;
            if current != expected {
                return Err(Error::Conflict);
            }
        }
        let version: Option<i64> =
            sqlx::query_scalar("SELECT version FROM catalog_groups WHERE id=$1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        let version = version.ok_or(Error::NotFound)?;
        if version != expected_version {
            return Err(Error::Conflict);
        }
        if let Some(actor) = actor_id {
            Self::check_group_owner(&mut tx, id, actor).await?;
        }
        if let Some(category_key) = &input.category_key {
            let category: Option<bool> =
                sqlx::query_scalar("SELECT active FROM catalog_categories WHERE key=$1 FOR SHARE")
                    .bind(category_key)
                    .fetch_optional(&mut *tx)
                    .await?;
            if category != Some(true) {
                return Err(Error::Invalid);
            }
            let allowed: Vec<String> = sqlx::query_scalar(
                "SELECT t.key FROM catalog_tags t WHERE t.key=ANY($1) AND t.category_key=$2 AND (t.active OR EXISTS(SELECT 1 FROM catalog_group_tags gt WHERE gt.group_id=$3 AND gt.tag_key=t.key)) ORDER BY t.key FOR SHARE OF t",
            )
            .bind(&keys)
            .bind(category_key)
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
            if allowed.len() != keys.len() {
                return Err(Error::Invalid);
            }
        }
        sqlx::query("UPDATE catalog_groups SET category_key=$2,version=version+1 WHERE id=$1")
            .bind(id)
            .bind(&input.category_key)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM catalog_group_tags WHERE group_id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        for key in keys {
            sqlx::query("INSERT INTO catalog_group_tags(group_id,tag_key) VALUES($1,$2)")
                .bind(id)
                .bind(key)
                .execute(&mut *tx)
                .await?;
        }
        let state = if input
            .category_key
            .as_deref()
            .is_some_and(|key| key != "other")
        {
            "confirmed"
        } else {
            "needs_review"
        };
        sqlx::query("INSERT INTO catalog_group_classification_reviews(group_id,state,source,actor_id,decided_at) VALUES($1,$2,'administrator',$3,clock_timestamp()) ON CONFLICT(group_id) DO UPDATE SET state=EXCLUDED.state,source=EXCLUDED.source,actor_id=EXCLUDED.actor_id,decided_at=EXCLUDED.decided_at")
            .bind(id).bind(state).bind(actor_id).execute(&mut *tx).await?;
        self.audit_write(&mut tx, id, Some(expected_version + 1))
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn suggest(
        &self,
        id: &str,
        tag_key: &str,
        verdict: &str,
        confidence: u8,
        reason: &str,
        evidence: &str,
    ) -> Result<(), Error> {
        if !matches!(verdict, "match" | "no_match" | "insufficient")
            || confidence > 100
            || reason.is_empty()
            || evidence.is_empty()
        {
            return Err(Error::Invalid);
        }
        let mut tx = self.write_transaction().await?;
        sqlx::query("SELECT id FROM catalog_groups WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        let result = sqlx::query("INSERT INTO catalog_suggestions(group_id,tag_key,verdict,confidence,reason,evidence) SELECT $1,key,$3,$4,$5,$6 FROM catalog_tags WHERE key=$2 AND active")
            .bind(id).bind(tag_key).bind(verdict).bind(i16::from(confidence)).bind(reason).bind(evidence).execute(&mut *tx).await?;
        if result.rows_affected() != 1 {
            return Err(Error::NotFound);
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn lines(&self, search: &LineSearch) -> Result<Page<Line>, Error> {
        let (page, limit, offset) = search.pagination()?;
        let (actor, _) = self.directory_viewer().await?;
        // Only the read projection changes. Intake uses its existing eligibility query.
        let directory_lines = LINE_SELECT.replace("JOIN catalog_sites s", "JOIN directory_sites s");
        let now = catalog_now();
        let scope = format!(
            "WITH viewer AS (SELECT $5::bigint actor_id,NULL::text site_id), {SITE_COLLECTION}, {}",
            include_str!("archived_groups.sql")
        );
        // 线路选择器沿用原有用途。按模型进入详情时，使用与排行相同的上游原名，
        // 避免把导入分组展示名里的渠道前缀当作分组名匹配。
        let filter = "
            LEFT JOIN catalog_account_groups ag ON ag.group_id=g.id
            LEFT JOIN catalog_account_directory a ON a.id=ag.account_id AND a.site_id=g.site_id
            CROSS JOIN catalog_index_settings policy
            WHERE (ag.account_id IS NULL OR (a.id IS NOT NULL AND (a.actor_id IS NULL OR a.actor_id=$5)))
              AND ($1::text IS NULL OR l.model_key=$1)
              AND ($2::text IS NULL OR g.category_key=$2)
              AND ($3::text IS NULL OR EXISTS(SELECT 1 FROM catalog_group_tags t WHERE t.group_id=g.id AND t.tag_key=$3))
              AND ($4::text IS NULL OR strpos(lower(l.model_name || ' ' || g.name || ' ' || s.name),lower($4))>0)
              AND CASE WHEN $1 IS NULL OR cardinality(policy.keywords)=0 THEN true
                  WHEN a.apw_batch IS NULL OR NOT EXISTS (SELECT FROM catalog_apw_receipts r
                      WHERE r.kind='group_rates' AND r.target_id=g.id) THEN cardinality(catalog_index_hits(
                      policy.match_field,policy.keywords,g.name,s.name,a.display_name,NULL))=0
                  ELSE (g.id,a.id,ag.upstream_key) IN (
                      SELECT av.group_id,av.account_id,av.group_data->>'id' FROM archived_values av
                      LEFT JOIN catalog_sites origin ON origin.id=coalesce(av.site_id,av.account_site_id)
                      CROSS JOIN catalog_index_settings rules
                      WHERE av.actor_id=$5 AND cardinality(catalog_index_hits(
                        rules.match_field,rules.keywords,av.group_data->>'name',origin.name,
                        av.account_name,av.channel_data->>'name'))=0) END";
        let order = if search.sort.as_deref() == Some("multiplier") {
            " ORDER BY CASE WHEN q.rank_ready AND q.rank_multiplier IS NOT NULL AND q.rank_multiplier>0 AND q.currency='CNY' AND q.billing_unit='token_reference' AND q.checked_at<=$8 AND q.valid_until>$8 THEN 0 ELSE 1 END, CASE WHEN q.rank_ready AND q.rank_multiplier IS NOT NULL AND q.rank_multiplier>0 AND q.currency='CNY' AND q.billing_unit='token_reference' AND q.checked_at<=$8 AND q.valid_until>$8 THEN q.rank_multiplier END ASC, l.id ASC"
        } else {
            " ORDER BY s.name COLLATE \"C\", g.name COLLATE \"C\", l.model_name COLLATE \"C\", l.id COLLATE \"C\""
        };
        // 计数和分页共用同一快照，避免并发修改索引规则造成总数与明细错位。
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL jit=off").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL plan_cache_mode=force_custom_plan")
            .execute(&mut *tx)
            .await?;
        let total = sqlx::query_scalar(&format!(
            "{scope} SELECT count(*) FROM catalog_lines l JOIN catalog_groups g ON g.id=l.group_id
             JOIN catalog_sites s ON s.id=g.site_id{filter}"
        ))
        .bind(&search.model_key)
        .bind(&search.category_key)
        .bind(&search.tag_key)
        .bind(&search.q)
        .bind(actor)
        .fetch_one(&mut *tx)
        .await?;
        let statement = format!("{scope} {directory_lines}{filter}{order} LIMIT $6 OFFSET $7");
        let mut query = sqlx::query(&statement)
            .bind(&search.model_key)
            .bind(&search.category_key)
            .bind(&search.tag_key)
            .bind(&search.q)
            .bind(actor)
            .bind(limit)
            .bind(offset);
        if search.sort.as_deref() == Some("multiplier") {
            query = query.bind(now);
        }
        let rows = query.fetch_all(&mut *tx).await?;
        tx.commit().await?;
        let items = rows
            .iter()
            .map(|row| line(row, now))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Page {
            items,
            total,
            page,
            limit,
        })
    }

    pub async fn eligibility(&self, id: &str, max: Option<Decimal>) -> Result<Eligibility, Error> {
        let mut connection = self.pool.acquire().await?;
        Self::intake_candidate_on(&mut connection, id)
            .await?
            .ok_or(Error::NotFound)?
            .eligibility(max, Utc::now())
    }

    /// 只冻结一条线路所属站点、分组、线路和关联标签；不锁全表。
    /// 建议写入和人工分类必须先锁对应分组，防止关联集合发生幻读。
    pub async fn lock_intake_line(
        connection: &mut sqlx::PgConnection,
        id: &str,
    ) -> Result<(), Error> {
        sqlx::query("SELECT s.id FROM catalog_sites s JOIN catalog_groups g ON g.site_id=s.id JOIN catalog_lines l ON l.group_id=g.id WHERE l.id=$1 FOR SHARE OF s")
            .bind(id).fetch_optional(&mut *connection).await?;
        sqlx::query("SELECT g.id FROM catalog_groups g JOIN catalog_lines l ON l.group_id=g.id WHERE l.id=$1 FOR SHARE OF g")
            .bind(id).fetch_optional(&mut *connection).await?;
        sqlx::query("SELECT id FROM catalog_lines WHERE id=$1 FOR SHARE")
            .bind(id)
            .fetch_optional(&mut *connection)
            .await?;
        sqlx::query("SELECT t.key FROM catalog_tags t WHERE EXISTS(SELECT 1 FROM catalog_group_tags gt JOIN catalog_lines l ON l.group_id=gt.group_id WHERE l.id=$1 AND gt.tag_key=t.key) OR EXISTS(SELECT 1 FROM catalog_suggestions sg JOIN catalog_lines l ON l.group_id=sg.group_id WHERE l.id=$1 AND sg.tag_key=t.key) ORDER BY t.key FOR SHARE OF t")
            .bind(id).fetch_all(&mut *connection).await?;
        Ok(())
    }

    pub async fn intake_scope_on(
        connection: &mut sqlx::PgConnection,
    ) -> Result<(String, i64), Error> {
        let snapshot: String = sqlx::query_scalar("SELECT pg_current_snapshot()::text")
            .fetch_one(&mut *connection)
            .await?;
        let count:i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_lines WHERE pg_visible_in_snapshot(intake_created_xid,$1::pg_snapshot)").bind(&snapshot).fetch_one(connection).await?;
        Ok((snapshot, count))
    }

    /// 稳定键集扫描，数据库最多返回 limit 条；scope 固定创建执行时已提交的线路集合。
    pub async fn trial_origin(
        conn: &mut sqlx::PgConnection,
        line: &str,
        actor: i64,
    ) -> Result<Value, Error> {
        let origin = sqlx::query_scalar::<_,Value>(r#"
            SELECT jsonb_build_object('account',a.id,'upstream',ag.upstream_key,
                'connection',c.version,'grant',perm.generation,'vendor',v.key,'vendor_version',mv.version)
            FROM catalog_lines l JOIN catalog_account_groups ag ON ag.group_id=l.group_id
            JOIN catalog_account_directory a ON a.site_id=ag.site_id AND a.id=ag.account_id
            JOIN catalog_site_api_connections c ON c.site_id=a.site_id AND c.account_id=a.id AND c.envelope_scope='account'
            JOIN catalog_site_api_grants perm ON perm.site_id=c.site_id AND perm.account_id=c.account_id
              AND perm.method=c.method AND perm.api_base_url=c.api_base_url
            JOIN catalog_group_model_vendors mv ON mv.group_id=l.group_id AND mv.model_key=l.model_key AND mv.state='confirmed'
            JOIN catalog_vendors v ON v.key=mv.vendor_key AND v.active
            WHERE l.id=$1 AND (a.actor_id IS NULL OR a.actor_id=$2) AND perm.enabled AND perm.expires_at>clock_timestamp()
            FOR SHARE OF c,perm,mv,v
        "#).bind(line).bind(actor).fetch_optional(conn).await?;
        origin.ok_or(Error::Forbidden)
    }

    pub async fn intake_origins(
        conn: &mut sqlx::PgConnection,
        groups: &[String],
        actor: Option<i64>,
    ) -> Result<std::collections::BTreeMap<String, (Option<String>, String, String)>, Error> {
        let rows: Vec<(String, Option<String>, String, String)> = sqlx::query_as(
            r#"
            SELECT g.id,ag.account_id,COALESCE(ag.upstream_key,g.upstream_key),
                   COALESCE(catalog_purpose_facts(g.id)->>'group',g.name)
            FROM catalog_groups g LEFT JOIN catalog_account_groups ag ON ag.group_id=g.id
            LEFT JOIN catalog_account_directory a ON a.id=ag.account_id AND a.site_id=g.site_id
            WHERE g.id=ANY($1) AND (ag.account_id IS NULL OR
                (a.id IS NOT NULL AND (a.actor_id IS NULL OR a.actor_id=$2)))
        "#,
        )
        .bind(groups)
        .bind(actor)
        .fetch_all(conn)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, a, k, n)| (id, (a, k, n)))
            .collect())
    }

    pub async fn intake_page_on(
        connection: &mut sqlx::PgConnection,
        after: Option<(&str, &str)>,
        limit: i64,
        scope: Option<&str>,
    ) -> Result<Vec<crate::domain::IntakeCandidate>, Error> {
        if !(1..=100).contains(&limit) {
            return Err(Error::Invalid);
        }
        let query = format!(
            "{} WHERE ($1::text IS NULL OR (g.id COLLATE \"C\",l.id COLLATE \"C\")>($1 COLLATE \"C\",$2 COLLATE \"C\")) AND ($4::text IS NULL OR pg_visible_in_snapshot(l.intake_created_xid,$4::pg_snapshot)) ORDER BY g.id COLLATE \"C\",l.id COLLATE \"C\" LIMIT $3",
            intake_select()
        );
        sqlx::query(&query)
            .bind(after.map(|a| a.0))
            .bind(after.map(|a| a.1))
            .bind(limit)
            .bind(scope)
            .fetch_all(connection)
            .await?
            .iter()
            .map(intake_candidate)
            .collect()
    }

    pub async fn intake_candidate_on(
        connection: &mut sqlx::PgConnection,
        id: &str,
    ) -> Result<Option<crate::domain::IntakeCandidate>, Error> {
        sqlx::query(&format!("{} WHERE l.id=$1", intake_select()))
            .bind(id)
            .fetch_optional(connection)
            .await?
            .as_ref()
            .map(intake_candidate)
            .transpose()
    }

    pub async fn insert_group(
        &self,
        site_id: &str,
        key: &str,
        name: &str,
        description: &str,
        listed: bool,
    ) -> Result<String, Error> {
        if key.is_empty() || name.trim().is_empty() {
            return Err(Error::Invalid);
        }
        let mut tx = self.write_transaction().await?;
        let result=sqlx::query_scalar("INSERT INTO catalog_groups(site_id,upstream_key,name,description,listed) VALUES($1,$2,$3,$4,$5) ON CONFLICT(site_id,upstream_key) DO UPDATE SET upstream_key=EXCLUDED.upstream_key RETURNING id")
            .bind(site_id).bind(key).bind(name).bind(description).bind(listed).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn insert_line(
        &self,
        group_id: &str,
        key: &str,
        name: &str,
        listed: bool,
    ) -> Result<String, Error> {
        if key.is_empty() || name.trim().is_empty() {
            return Err(Error::Invalid);
        }
        let mut tx = self.write_transaction().await?;
        let result=sqlx::query_scalar("INSERT INTO catalog_lines(group_id,model_key,model_name,listed) VALUES($1,$2,$3,$4) ON CONFLICT(group_id,model_key) DO UPDATE SET model_key=EXCLUDED.model_key RETURNING id")
            .bind(group_id).bind(key).bind(name).bind(listed).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn add_quote(
        &self,
        id: &str,
        expected_version: i64,
        quote: QuoteInput,
    ) -> Result<(), Error> {
        let now = Utc::now();
        quote.validate(now)?;
        let rank_multiplier = quote.evaluate(now).effective_multiplier;
        let mut tx = self.write_transaction().await?;
        let exists = sqlx::query("SELECT version FROM catalog_lines WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::NotFound)?;
        if exists.try_get::<i64, _>("version")? != expected_version {
            return Err(Error::Conflict);
        }
        let quote_id:String=sqlx::query_scalar("INSERT INTO catalog_quotes(line_id,nominal_multiplier,paid_cny,credited_usd,already_effective,currency,billing_unit,checked_at,valid_until,rank_multiplier,rank_ready) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10::numeric,true) RETURNING id")
            .bind(id).bind(quote.nominal_multiplier).bind(quote.paid_cny).bind(quote.credited_usd).bind(quote.already_effective).bind(quote.currency).bind(quote.billing_unit).bind(quote.checked_at).bind(quote.valid_until).bind(rank_multiplier).fetch_one(&mut *tx).await?;
        sqlx::query("UPDATE catalog_lines SET current_quote_id=$2,version=version+1 WHERE id=$1")
            .bind(id)
            .bind(quote_id)
            .execute(&mut *tx)
            .await?;
        self.audit_write(&mut tx, id, Some(expected_version + 1))
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn set_line_state(
        &self,
        id: &str,
        expected_version: i64,
        group_listed: bool,
        listed: bool,
    ) -> Result<(), Error> {
        let mut tx = self.write_transaction().await?;
        // 发布事件与既有版本门禁共享同一事务；先站点、分组再线路，避免并发消费同一版本。
        sqlx::query("SELECT s.id FROM catalog_sites s JOIN catalog_groups g ON g.site_id=s.id JOIN catalog_lines l ON l.group_id=g.id WHERE l.id=$1 FOR SHARE OF s")
            .bind(id).fetch_optional(&mut *tx).await?.ok_or(Error::NotFound)?;
        let version: i64 = sqlx::query_scalar("SELECT g.version FROM catalog_groups g JOIN catalog_lines l ON l.group_id=g.id WHERE l.id=$1 FOR UPDATE OF g")
            .bind(id).fetch_one(&mut *tx).await?;
        if version != expected_version {
            return Err(Error::Conflict);
        }
        let result=sqlx::query("UPDATE catalog_lines l SET listed=$3,version=l.version+1 FROM catalog_groups g WHERE l.id=$1 AND l.group_id=g.id AND g.version=$2")
            .bind(id).bind(expected_version).bind(listed).execute(&mut *tx).await?;
        if result.rows_affected() == 0 {
            return Err(Error::Conflict);
        }
        sqlx::query("UPDATE catalog_groups SET listed=$2,version=version+1 WHERE id=(SELECT group_id FROM catalog_lines WHERE id=$1) AND listed<>$2")
            .bind(id).bind(group_listed).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// 仅供集成测试建立隔离场景，不接收、保存或返回任何凭据。
    #[cfg(feature = "postgres-integration")]
    pub async fn fixture_connect(&self, id: &str) -> Result<(), Error> {
        sqlx::query(
            "WITH account AS (
                INSERT INTO catalog_upstream_accounts(site_id,display_name)
                VALUES($1,'fixture account') RETURNING site_id,id
             ) INSERT INTO catalog_site_api_connections
             (site_id,account_id,envelope_scope,version,api_base_url,method,sealed,verified_at)
             SELECT site_id,id,'account',1,'https://connected.example.test','key',
                    decode(repeat('ab',33),'hex'),clock_timestamp() FROM account",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    #[cfg(feature = "postgres-integration")]
    pub async fn fixture_authorize(&self, id: &str) -> Result<(), Error> {
        self.set_authorization(id, "authorized").await
    }

    pub async fn site_detail(&self, id: &str) -> Result<Value, Error> {
        let site = self.site(id).await?;
        let groups=sqlx::query("SELECT id,name,description,listed,category_key,version FROM catalog_groups WHERE site_id=$1 ORDER BY name,id").bind(id).fetch_all(&self.pool).await?;
        // Fetch each detail collection once for the site, including groups that
        // have no lines. The suggestion limit remains per group.
        let bucket =
            |rows: Vec<PgRow>| -> Result<std::collections::BTreeMap<String, Vec<PgRow>>, Error> {
                let mut result = std::collections::BTreeMap::<String, Vec<PgRow>>::new();
                for row in rows {
                    result
                        .entry(row.try_get("group_id")?)
                        .or_default()
                        .push(row);
                }
                Ok(result)
            };
        let mut tags_by_group = bucket(sqlx::query(
            "SELECT t.group_id,t.tag_key FROM catalog_group_tags t JOIN catalog_groups g ON g.id=t.group_id WHERE g.site_id=$1 ORDER BY t.group_id,t.tag_key"
        ).bind(id).fetch_all(&self.pool).await?)?;
        let detail_lines = LINE_SELECT.replace("s.collected,", "$2::boolean AS collected,");
        let mut lines_by_group = bucket(
            sqlx::query(&format!(
                "{detail_lines} WHERE s.id=$1 ORDER BY g.id,l.model_name,l.id"
            ))
            .bind(id)
            .bind(site.collection_state == "collected")
            .fetch_all(&self.pool)
            .await?,
        )?;
        let mut suggestions_by_group = bucket(sqlx::query(
            "SELECT g.id AS group_id,s.* FROM catalog_groups g CROSS JOIN LATERAL (SELECT s.id AS suggestion_id,s.tag_key,s.verdict,s.confidence,s.reason,s.evidence,s.created_at,s.analysis_id,s.evidence_keys,s.rule_version,EXISTS(SELECT 1 FROM catalog_current_suggestions c WHERE c.id=s.id) current_for_trial FROM catalog_suggestions s WHERE s.group_id=g.id ORDER BY s.created_at DESC,s.id DESC LIMIT 100) s WHERE g.site_id=$1 ORDER BY g.id,s.created_at DESC,s.suggestion_id DESC"
        ).bind(id).fetch_all(&self.pool).await?)?;
        let mut data = Vec::new();
        for group in groups {
            let gid: String = group.try_get("id")?;
            let tags = tags_by_group
                .remove(&gid)
                .unwrap_or_default()
                .iter()
                .map(|row| row.try_get::<String, _>("tag_key"))
                .collect::<Result<Vec<_>, _>>()?;
            let lines = lines_by_group.remove(&gid).unwrap_or_default();
            let suggestions = suggestions_by_group.remove(&gid).unwrap_or_default();
            data.push(json!({"id":gid,"version":group.try_get::<i64,_>("version")?,"name":group.try_get::<String,_>("name")?,"description":group.try_get::<String,_>("description")?,"listed":group.try_get::<bool,_>("listed")?,"category_key":group.try_get::<Option<String>,_>("category_key")?,"confirmed_tag_keys":tags,"suggested_tag_keys":suggestions.iter().map(|r|json!({"key":r.get::<String,_>("tag_key"),"verdict":r.get::<String,_>("verdict"),"confidence":r.get::<i16,_>("confidence"),"reason":r.get::<String,_>("reason"),"analysis_id":r.get::<Option<String>,_>("analysis_id"),"evidence_keys":r.get::<Option<Value>,_>("evidence_keys"),"current_for_trial":r.get::<bool,_>("current_for_trial"),"record_kind":"candidate_suggestion","evidence":if self.identity.is_some(){"按稳定证据键读取".to_owned()}else{r.get::<String,_>("evidence")},"created_at":r.get::<DateTime<Utc>,_>("created_at")})).collect::<Vec<_>>(),"lines":lines.iter().map(|r|line(r,Utc::now())).collect::<Result<Vec<_>,_>>()?}));
        }
        let sources=sqlx::query("WITH ranked AS (SELECT c.source,c.stable_id,s.url,s.captured_at,s.payload,s.review_required,count(*) OVER(PARTITION BY c.id) AS history_count,row_number() OVER(PARTITION BY c.id ORDER BY s.snapshot_order DESC) AS position FROM catalog_sources c JOIN catalog_snapshots s ON s.source_id=c.id WHERE c.site_id=$1) SELECT * FROM ranked WHERE position=1 ORDER BY source,stable_id LIMIT 32").bind(id).fetch_all(&self.pool).await?;
        let source_data=sources.iter().map(|r|json!({"name":r.get::<String,_>("source"),"url":r.get::<String,_>("url"),"captured_at":r.get::<DateTime<Utc>,_>("captured_at"),"stable_id":r.get::<String,_>("stable_id"),"review_required":r.get::<bool,_>("review_required"),"history_count":r.get::<i64,_>("history_count"),"raw_snapshot":crate::taxonomy_postgres::safe_catalog_source(&r.get::<Value,_>("payload"))})).collect::<Vec<_>>();
        let history_count: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_sources c JOIN catalog_snapshots s ON s.source_id=c.id WHERE c.site_id=$1").bind(id).fetch_one(&self.pool).await?;
        // Read private archive data last, rechecking the session at the end of
        // that bounded transaction without holding its lock over other reads.
        let raw_multipliers = self.site_group_raw_multipliers(id).await?;
        for group in &mut data {
            let gid = group["id"].as_str().ok_or(Error::Unavailable)?;
            let raw = &raw_multipliers[gid];
            group["raw_multiplier"] = raw["raw_multiplier"].clone();
            group["raw_source"] = raw["raw_source"].clone();
        }
        Ok(
            json!({"site":site,"groups":data,"sources":source_data,"source_history_count":history_count}),
        )
    }

    /// 稳定 keyset 分页；第一页的最大写入序号固定整个分页视图。
    pub async fn source_history(
        &self,
        site_id: &str,
        source_name: Option<&str>,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<Value, Error> {
        if !(1..=10).contains(&limit)
            || source_name.is_some_and(|source| source.is_empty() || source.len() > 100)
            || cursor.is_some_and(|value| value.len() > 48)
        {
            return Err(Error::Invalid);
        }
        self.site(site_id).await?;
        let (watermark, before) = if let Some(cursor) = cursor {
            let (watermark, before) = cursor.split_once('-').ok_or(Error::Invalid)?;
            let watermark = watermark.parse::<i64>().map_err(|_| Error::Invalid)?;
            let before = before.parse::<i64>().map_err(|_| Error::Invalid)?;
            if watermark < before || before < 1 {
                return Err(Error::Invalid);
            }
            (watermark, before)
        } else {
            let watermark: i64 = sqlx::query_scalar("SELECT coalesce(max(s.snapshot_order),0) FROM catalog_sources c JOIN catalog_snapshots s ON s.source_id=c.id WHERE c.site_id=$1 AND ($2::text IS NULL OR c.source=$2)")
                .bind(site_id).bind(source_name).fetch_one(&self.pool).await?;
            (watermark, i64::MAX)
        };
        let total: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_sources c JOIN catalog_snapshots s ON s.source_id=c.id WHERE c.site_id=$1 AND s.snapshot_order<=$2 AND ($3::text IS NULL OR c.source=$3)")
            .bind(site_id).bind(watermark).bind(source_name).fetch_one(&self.pool).await?;
        let mut rows = sqlx::query("SELECT c.source,c.stable_id,s.id,s.url,s.captured_at,s.payload,s.review_required,s.snapshot_order FROM catalog_sources c JOIN catalog_snapshots s ON s.source_id=c.id WHERE c.site_id=$1 AND s.snapshot_order<=$2 AND s.snapshot_order<$3 AND ($4::text IS NULL OR c.source=$4) ORDER BY s.snapshot_order DESC LIMIT $5")
            .bind(site_id).bind(watermark).bind(before).bind(source_name).bind(i64::from(limit)+1).fetch_all(&self.pool).await?;
        let has_more = rows.len() > limit as usize;
        if has_more {
            rows.pop();
        }
        let next_before = rows.last().map(|row| row.get::<i64, _>("snapshot_order"));
        let items = rows.iter().map(|r|json!({
            "source_id":r.get::<String,_>("source"), "stable_id":r.get::<String,_>("stable_id"),
            "snapshot_id":r.get::<String,_>("id"), "url":r.get::<String,_>("url"),
            "captured_at":r.get::<DateTime<Utc>,_>("captured_at"),
            "review_required":r.get::<bool,_>("review_required"),
            "raw_snapshot":crate::taxonomy_postgres::safe_catalog_source(&r.get::<Value,_>("payload"))
        })).collect::<Vec<_>>();
        let next_cursor = if has_more {
            next_before.map(|before| format!("{watermark}-{before}"))
        } else {
            None
        };
        Ok(
            json!({"items":items,"total":total,"limit":limit,"cursor":next_cursor,"watermark":watermark}),
        )
    }

    pub async fn store_site_icon(&self, icon: StoreSiteIcon<'_>) -> Result<String, Error> {
        let StoreSiteIcon {
            site_id,
            source_id,
            stable_id,
            config_version,
            bytes,
            width,
            height,
        } = icon;
        if source_id.is_empty()
            || source_id.len() > 64
            || stable_id.is_empty()
            || stable_id.len() > 500
            || config_version.len() != 64
            || !config_version.bytes().all(|b| b.is_ascii_hexdigit())
            || bytes.len() < 8
            || bytes.len() > 262_144
            || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || width == 0
            || width > 512
            || height == 0
            || height > 512
        {
            return Err(Error::Invalid);
        }
        let sha256 = format!("{:x}", Sha256::digest(bytes));
        let mut tx = self.write_transaction().await?;
        let permission_valid: bool = sqlx::query_scalar("SELECT enabled AND permission_valid AND icon_valid AND config_version=$2 FROM discovery_source_authorizations WHERE source_id=$1 FOR SHARE")
            .bind(source_id).bind(config_version).fetch_optional(&mut *tx).await?.ok_or(Error::Forbidden)?;
        if !permission_valid {
            return Err(Error::Forbidden);
        }
        let version: i64 =
            sqlx::query_scalar("SELECT version FROM catalog_sites WHERE id=$1 FOR UPDATE")
                .bind(site_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(Error::NotFound)?;
        let cache_count: i64 = sqlx::query_scalar("SELECT count(*) FROM discovery_icon_cache")
            .fetch_one(&mut *tx)
            .await?;
        if cache_count >= 128 {
            sqlx::query("DELETE FROM discovery_icon_cache WHERE sha256 IN (SELECT c.sha256 FROM discovery_icon_cache c LEFT JOIN catalog_site_icons i USING(sha256) WHERE i.sha256 IS NULL ORDER BY c.created_at LIMIT 16)")
                .execute(&mut *tx).await?;
        }
        let still_full: bool =
            sqlx::query_scalar("SELECT count(*)>=128 FROM discovery_icon_cache WHERE sha256<>$1")
                .bind(&sha256)
                .fetch_one(&mut *tx)
                .await?;
        if still_full {
            return Err(Error::Unavailable);
        }
        sqlx::query("INSERT INTO discovery_icon_cache(sha256,bytes,width,height) VALUES($1,$2,$3,$4) ON CONFLICT(sha256) DO NOTHING")
            .bind(&sha256).bind(bytes).bind(width as i32).bind(height as i32).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO catalog_site_icons(site_id,source_id,stable_id,config_version,sha256) VALUES($1,$2,$3,$4,$5) ON CONFLICT(site_id) DO UPDATE SET source_id=EXCLUDED.source_id,stable_id=EXCLUDED.stable_id,config_version=EXCLUDED.config_version,sha256=EXCLUDED.sha256,updated_at=clock_timestamp()")
            .bind(site_id).bind(source_id).bind(stable_id).bind(config_version).bind(&sha256).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM discovery_icon_cache c WHERE c.sha256 NOT IN (SELECT sha256 FROM catalog_site_icons)")
            .execute(&mut *tx).await?;
        if let Some(identity) = &self.identity {
            let resource = format!(
                "icon:{site_id}:{source_id}:{:x}",
                Sha256::digest(stable_id.as_bytes())
            );
            identity
                .audit_resource(
                    &mut tx,
                    None,
                    "discovery_icon",
                    &resource,
                    version,
                    "committed",
                )
                .await?;
        }
        tx.commit().await?;
        Ok(sha256)
    }

    pub async fn audit_discovery_fetch(
        &self,
        source_id: &str,
        operation_id: &str,
        version: i64,
    ) -> Result<(), Error> {
        let mut tx = self.write_transaction().await?;
        if let Some(identity) = &self.identity {
            identity
                .audit_resource(
                    &mut tx,
                    None,
                    "discovery_fetch",
                    &format!("{source_id}:{operation_id}"),
                    version,
                    "committed",
                )
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn site_icon(&self, site_id: &str) -> Result<Option<CachedSiteIcon>, Error> {
        let row=sqlx::query("SELECT i.source_id,i.stable_id,i.config_version,c.sha256,c.bytes,c.width,c.height FROM catalog_site_icons i JOIN discovery_icon_cache c USING(sha256) WHERE i.site_id=$1")
            .bind(site_id).fetch_optional(&self.pool).await?;
        row.map(|r| {
            Ok(CachedSiteIcon {
                source_id: r.try_get("source_id")?,
                stable_id: r.try_get("stable_id")?,
                config_version: r.try_get("config_version")?,
                sha256: r.try_get("sha256")?,
                bytes: r.try_get("bytes")?,
                width: r.try_get("width")?,
                height: r.try_get("height")?,
            })
        })
        .transpose()
    }

    pub async fn site_detail_for_group(&self, id: &str) -> Result<Value, Error> {
        let row = sqlx::query("SELECT site_id FROM catalog_groups WHERE id=$1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(Error::NotFound)?;
        self.site_detail(row.try_get("site_id")?).await
    }
}

fn intake_select() -> String {
    LINE_SELECT.replace("SELECT l.id,", r#"SELECT l.current_quote_id,s.version site_version,g.version group_version,l.version line_version,
        NOT EXISTS(SELECT FROM catalog_account_groups ag WHERE ag.group_id=g.id AND NOT EXISTS(
            SELECT FROM catalog_account_directory a
            JOIN catalog_site_api_connections c ON c.site_id=a.site_id AND c.account_id=a.id AND c.envelope_scope='account'
            JOIN catalog_site_api_grants grant_row ON grant_row.site_id=c.site_id AND grant_row.account_id=c.account_id
              AND grant_row.api_base_url=c.api_base_url AND grant_row.method=c.method
            WHERE a.site_id=g.site_id AND a.id=ag.account_id AND grant_row.enabled AND grant_row.expires_at>statement_timestamp()
        )) AS account_allowed,
        ARRAY(SELECT t.key FROM catalog_group_tags gt JOIN catalog_tags t ON t.key=gt.tag_key
            JOIN catalog_categories cat ON cat.key=t.category_key AND cat.active AND cat.key=g.category_key
            WHERE gt.group_id=g.id AND t.active AND cat.key<>'other'
              AND NOT EXISTS(SELECT FROM catalog_group_classification_reviews rev WHERE rev.group_id=g.id AND rev.state='needs_review')
            ORDER BY t.key) active_confirmed_tags,
        ARRAY(SELECT DISTINCT tag_key FROM catalog_current_suggestions WHERE group_id=g.id ORDER BY tag_key) evidence_suggested_tags,
        ARRAY(SELECT id FROM catalog_current_suggestions WHERE group_id=g.id ORDER BY id) suggestion_evidence_ids, l.id,"#)
        // Unbound lines may only use a shared account. Bound groups must use
        // their own visible account and still pass the grant check above.
        .replace("s.collected,", r#"EXISTS (
            SELECT FROM catalog_account_directory a
            JOIN catalog_site_api_connections c ON c.site_id=a.site_id AND c.account_id=a.id
                AND c.envelope_scope='account'
            LEFT JOIN catalog_account_groups ag ON ag.site_id=a.site_id AND ag.group_id=g.id
            WHERE a.site_id=s.id AND (ag.account_id=a.id OR (ag.account_id IS NULL AND a.actor_id IS NULL))
        ) AS collected,"#)
        .replace("q.id=l.current_quote_id", "q.id=l.current_quote_id AND q.line_id=l.id")
}
fn intake_candidate(row: &PgRow) -> Result<crate::domain::IntakeCandidate, Error> {
    let mut quote = quote_input(row)?;
    let now = Utc::now();
    // Already expired at insertion: no ranking value, but the verification
    // timestamp must survive so eligibility reports the stale quote.
    let expired = quote.valid_until.is_some_and(|until| until <= now);
    if !row
        .try_get::<Option<bool>, _>("rank_ready")?
        .unwrap_or(false)
        || (!expired
            && row
                .try_get::<Option<String>, _>("rank_multiplier")?
                .is_none())
        || quote.validate(now).is_err()
    {
        quote.checked_at = None;
    }
    Ok(crate::domain::IntakeCandidate {
        line_id: row.try_get("id")?,
        site_id: row.try_get("site_id")?,
        site_name: row.try_get("site_name")?,
        group_id: row.try_get("group_id")?,
        group_name: row.try_get("group_name")?,
        model_key: row.try_get("model_key")?,
        collected: row.try_get("collected")?,
        review_required: row.try_get("review_required")?,
        authorization_state: if row.try_get::<bool, _>("account_allowed")? {
            row.try_get("authorization_state")?
        } else {
            "account_unauthorized".into()
        },
        group_listed: row.try_get("group_listed")?,
        listed: row.try_get("listed")?,
        site_version: row.try_get("site_version")?,
        group_version: row.try_get("group_version")?,
        line_version: row.try_get("line_version")?,
        quote_id: row.try_get("current_quote_id")?,
        quote,
        confirmed_tags: row.try_get("active_confirmed_tags")?,
        suggested_tags: row.try_get("evidence_suggested_tags")?,
        suggestion_evidence_ids: row.try_get("suggestion_evidence_ids")?,
    })
}
