//! PostgreSQL 工作单元：只负责事务、版本持久化、幂等和租约，不复制领域判断。
use crate::{Error, domain::*};
use api_manger_catalog::Catalog;
use chrono::Utc;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};

#[derive(Clone)]
pub struct Intake {
    pub(super) pool: PgPool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateRule {
    pub expected_version: i64,
    pub rule: RuleSpec,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedVersion {
    pub expected_version: i64,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manual {
    pub line_ids: Vec<String>,
    pub max_multiplier: Decimal,
    pub plan: Plan,
}
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobSearch {
    pub rule_id: Option<String>,
    pub site_id: Option<String>,
    pub status: Option<Status>,
    pub source: Option<String>,
    pub page: Option<u32>,
    pub limit: Option<u32>,
}
#[derive(Debug, Serialize)]
pub struct Preview {
    pub total: i64,
    pub page: i64,
    pub limit: i64,
    pub rule_id: String,
    pub rule_version: i64,
    pub matched_groups: i64,
    pub eligible_models: i64,
    pub blocked_models: i64,
    pub items: Vec<PreviewItem>,
    pub simulated: bool,
}
#[derive(Debug, Serialize)]
pub struct Enqueued {
    pub job: Job,
    pub created: bool,
}
#[derive(Debug, Serialize)]
pub struct Excluded {
    pub line_id: String,
    pub reasons: Vec<String>,
    pub conflicts: Vec<String>,
}
#[derive(Debug, Serialize)]
pub struct EnqueueResult {
    pub items: Vec<Enqueued>,
    pub excluded: Vec<Excluded>,
}

pub(super) fn encode(value: &impl Serialize) -> Result<Value, Error> {
    serde_json::to_value(value).map_err(|_| Error::Invalid)
}
pub(super) fn decode<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|_| Error::Unavailable)
}

pub(super) async fn rules_on(conn: &mut PgConnection) -> Result<Vec<Rule>, Error> {
    sqlx::query("SELECT r.id,v.version,v.spec,v.deleted FROM intake_rules r JOIN intake_rule_versions v ON v.rule_id=r.id AND v.version=r.current_version ORDER BY r.id")
        .fetch_all(conn).await?.iter().map(|r| Ok(Rule { id:r.try_get("id")?, version:r.try_get("version")?,
            deleted:r.try_get("deleted")?, spec: decode(r.try_get("spec")?)? })).collect()
}
pub(super) fn find_rule(rules: &[Rule], id: &str) -> Result<Rule, Error> {
    rules
        .iter()
        .find(|r| r.id == id && !r.deleted)
        .cloned()
        .ok_or(Error::NotFound)
}
async fn register_plan(conn: &mut PgConnection, plan: &Plan) -> Result<(), Error> {
    plan.validate()?;
    let spec = encode(plan)?;
    sqlx::query(
        "INSERT INTO intake_plans(key,version,spec) VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
    )
    .bind(&plan.key)
    .bind(plan.version)
    .bind(&spec)
    .execute(&mut *conn)
    .await?;
    let saved: Value =
        sqlx::query_scalar("SELECT spec FROM intake_plans WHERE key=$1 AND version=$2")
            .bind(&plan.key)
            .bind(plan.version)
            .fetch_one(conn)
            .await?;
    if saved != spec {
        return Err(Error::Conflict);
    }
    Ok(())
}

impl Intake {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub(super) async fn transaction(
        &self,
        write: bool,
    ) -> Result<Transaction<'_, Postgres>, Error> {
        let mut tx = self.pool.begin().await?;
        if !write {
            sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("SET LOCAL statement_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL lock_timeout = '2s'")
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    pub async fn rules(&self) -> Result<Vec<Rule>, Error> {
        let mut conn = self.pool.acquire().await?;
        Ok(rules_on(&mut conn)
            .await?
            .into_iter()
            .filter(|r| !r.deleted)
            .collect())
    }
    pub async fn rule(&self, id: &str) -> Result<Rule, Error> {
        find_rule(&self.rules().await?, id)
    }
    pub async fn create(&self, spec: RuleSpec) -> Result<Rule, Error> {
        spec.validate()?;
        // 新规则必须保存为停用；启用是带预期版本的独立管理员操作。
        if spec.enabled {
            return Err(Error::Invalid);
        }
        let mut tx = self.transaction(true).await?;
        lock_rules(&mut tx, true).await?;
        register_plan(&mut tx, &spec.plan).await?;
        let id: String = sqlx::query_scalar("INSERT INTO intake_rules DEFAULT VALUES RETURNING id")
            .fetch_one(&mut *tx)
            .await?;
        let rule = Rule {
            id,
            version: 1,
            deleted: false,
            spec,
        };
        save_version(&mut tx, &rule).await?;
        tx.commit().await?;
        Ok(rule)
    }
    pub async fn update(&self, id: &str, input: UpdateRule) -> Result<Rule, Error> {
        input.rule.validate()?;
        let mut tx = self.transaction(true).await?;
        lock_rules(&mut tx, true).await?;
        let old = find_rule(&rules_on(&mut tx).await?, id)?;
        if old.version != input.expected_version {
            return Err(Error::Conflict);
        }
        register_plan(&mut tx, &input.rule.plan).await?;
        let rule = Rule {
            id: old.id,
            version: old.version.checked_add(1).ok_or(Error::Conflict)?,
            deleted: false,
            spec: input.rule,
        };
        save_version(&mut tx, &rule).await?;
        tx.commit().await?;
        Ok(rule)
    }
    pub async fn delete(&self, id: &str, expected: i64) -> Result<(), Error> {
        let mut tx = self.transaction(true).await?;
        lock_rules(&mut tx, true).await?;
        let mut rule = find_rule(&rules_on(&mut tx).await?, id)?;
        if rule.version != expected {
            return Err(Error::Conflict);
        }
        rule.version = rule.version.checked_add(1).ok_or(Error::Conflict)?;
        rule.deleted = true;
        rule.spec.enabled = false;
        save_version(&mut tx, &rule).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn preview(&self, id: &str, query: &Pagination) -> Result<Preview, Error> {
        let (page, limit, offset) = query.values()?;
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            let mut tx = self.transaction(false).await?;
            let rules = rules_on(&mut tx).await?;
            let rule = find_rule(&rules, id)?;
            let now = Utc::now();
            let mut cursor: Option<(String, String)> = None;
            let mut items = Vec::new();
            let (mut total, mut eligible_models, mut matched_groups) = (0, 0, 0);
            let mut last_matched_group: Option<String> = None;
            loop {
                let candidates = Catalog::intake_page_on(
                    &mut tx,
                    cursor.as_ref().map(|c| (c.0.as_str(), c.1.as_str())),
                    100,
                    None,
                )
                .await?;
                if candidates.is_empty() {
                    break;
                }
                for candidate in candidates {
                    cursor = Some((candidate.group_id.clone(), candidate.line_id.clone()));
                    let item = preview_item(&rule, &rules, candidate, now)?;
                    if item.matched
                        && last_matched_group.as_deref() != Some(&item.candidate.group_id)
                    {
                        matched_groups += 1;
                        last_matched_group = Some(item.candidate.group_id.clone());
                    }
                    if item.eligible {
                        eligible_models += 1;
                    }
                    if total >= offset && items.len() < (limit as usize) {
                        items.push(item);
                    }
                    total += 1;
                }
            }
            tx.commit().await?;
            Ok(Preview {
                rule_id: rule.id,
                rule_version: rule.version,
                matched_groups,
                eligible_models,
                blocked_models: total - eligible_models,
                items,
                simulated: true,
                total,
                page,
                limit,
            })
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }
    pub async fn manual(&self, input: Manual) -> Result<EnqueueResult, Error> {
        input.plan.validate()?;
        validate_max(input.max_multiplier)?;
        if input.line_ids.is_empty()
            || input.line_ids.len() > 100
            || input.line_ids.iter().any(|id| id.len() > 200)
        {
            return Err(Error::Invalid);
        }
        let mut tx = self.transaction(true).await?;
        register_plan(&mut tx, &input.plan).await?;
        tx.commit().await?;
        let mut result = EnqueueResult {
            items: vec![],
            excluded: vec![],
        };
        let ids: std::collections::BTreeSet<_> = input.line_ids.into_iter().collect();
        for id in ids {
            let mut tx = self.transaction(true).await?;
            Catalog::lock_intake_line(&mut tx, &id).await?;
            let candidate = Catalog::intake_candidate_on(&mut tx, &id).await?;
            let Some(candidate) = candidate else {
                result.excluded.push(Excluded {
                    line_id: id,
                    reasons: vec!["line_not_found".into()],
                    conflicts: vec![],
                });
                continue;
            };
            let now = Utc::now();
            let qualification = candidate.eligibility(Some(input.max_multiplier), now)?;
            if qualification.eligible {
                match assess_job_at(
                    &mut tx,
                    None,
                    candidate,
                    input.max_multiplier,
                    &input.plan,
                    &[],
                    now,
                )
                .await?
                {
                    Ok(item) => result.items.push(item),
                    Err(excluded) => result.excluded.push(excluded),
                }
            } else {
                result.excluded.push(Excluded {
                    line_id: id,
                    reasons: qualification.reasons.iter().map(|s| (*s).into()).collect(),
                    conflicts: vec![],
                });
            }
            tx.commit().await?;
        }
        Ok(result)
    }
    pub async fn job(&self, id: &str) -> Result<Job, Error> {
        let row = sqlx::query("SELECT payload,status FROM intake_jobs WHERE id=$1")
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        job_from_row(&row)
    }
    pub async fn jobs(&self, search: &JobSearch) -> Result<api_manger_catalog::Page<Job>, Error> {
        let page = i64::from(search.page.unwrap_or(1));
        let limit = i64::from(search.limit.unwrap_or(25));
        if page < 1
            || !(1..=100).contains(&limit)
            || search
                .source
                .as_deref()
                .is_some_and(|s| !matches!(s, "rule" | "manual"))
        {
            return Err(Error::Invalid);
        }
        let mut tx = self.transaction(false).await?;
        let filter = "FROM intake_jobs WHERE ($1::text IS NULL OR rule_id=$1) AND ($2::text IS NULL OR site_id=$2) AND ($3::text IS NULL OR status=$3) AND ($4::text IS NULL OR source=$4)";
        let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) {filter}"))
            .bind(&search.rule_id)
            .bind(&search.site_id)
            .bind(search.status.map(Status::as_str))
            .bind(&search.source)
            .fetch_one(&mut *tx)
            .await?;
        let items = sqlx::query(&format!(
            "SELECT payload,status {filter} ORDER BY created_at DESC,id LIMIT $5 OFFSET $6"
        ))
        .bind(&search.rule_id)
        .bind(&search.site_id)
        .bind(search.status.map(Status::as_str))
        .bind(&search.source)
        .bind(limit)
        .bind((page - 1) * limit)
        .fetch_all(&mut *tx)
        .await?
        .iter()
        .map(job_from_row)
        .collect::<Result<Vec<_>, _>>()?;
        tx.commit().await?;
        Ok(api_manger_catalog::Page {
            items,
            total,
            page,
            limit,
        })
    }
}

async fn save_version(conn: &mut PgConnection, rule: &Rule) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO intake_rule_versions(rule_id,version,spec,deleted) VALUES($1,$2,$3,$4)",
    )
    .bind(&rule.id)
    .bind(rule.version)
    .bind(encode(&rule.spec)?)
    .bind(rule.deleted)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE intake_rules SET current_version=$2 WHERE id=$1")
        .bind(&rule.id)
        .bind(rule.version)
        .execute(conn)
        .await?;
    Ok(())
}
pub(super) fn job_from_row(row: &sqlx::postgres::PgRow) -> Result<Job, Error> {
    let mut job: Job = decode(row.try_get("payload")?)?;
    job.status = decode(Value::String(row.try_get("status")?))?;
    Ok(job)
}
async fn insert_job(
    conn: &mut PgConnection,
    rule: Option<&Rule>,
    candidate: api_manger_catalog::domain::IntakeCandidate,
    max: Decimal,
    plan: &Plan,
    now: chrono::DateTime<Utc>,
) -> Result<Enqueued, Error> {
    let source = if rule.is_some() { "rule" } else { "manual" };
    let key = json!([
        source,
        rule.map(|r| (&r.id, r.version)),
        candidate.line_id,
        plan,
        max.normalize().to_string()
    ])
    .to_string();
    let existing = sqlx::query("SELECT payload,status FROM intake_jobs WHERE dedupe_key=$1")
        .bind(&key)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(row) = existing {
        return Ok(Enqueued {
            job: job_from_row(&row)?,
            created: false,
        });
    }
    let id: String = sqlx::query_scalar("SELECT gen_random_uuid()::text")
        .fetch_one(&mut *conn)
        .await?;
    let effective_multiplier = candidate
        .eligibility(Some(max), now)?
        .quote
        .effective_multiplier;
    let job = Job {
        id,
        source: source.into(),
        rule_id: rule.map(|r| r.id.clone()),
        rule_version: rule.map(|r| r.version),
        rule_snapshot: rule.cloned(),
        candidate,
        max_multiplier: max,
        effective_multiplier,
        plan: plan.clone(),
        status: Status::Queued,
        reasons: vec![],
        conflicts: vec![],
        completed_rounds: 0,
        evidence: vec![],
        simulated: true,
        label: "模拟测试 · 仅供流程验证，非真实质量证据".into(),
        created_at: now,
    };
    let inserted = sqlx::query("INSERT INTO intake_jobs(id,dedupe_key,source,rule_id,rule_version,site_id,line_id,status,payload) VALUES($1,$2,$3,$4,$5,$6,$7,'queued',$8) ON CONFLICT(dedupe_key) DO NOTHING")
        .bind(&job.id).bind(&key).bind(source).bind(&job.rule_id).bind(job.rule_version).bind(&job.candidate.site_id).bind(&job.candidate.line_id).bind(encode(&job)?).execute(&mut *conn).await?;
    if inserted.rows_affected() == 0 {
        let row = sqlx::query("SELECT payload,status FROM intake_jobs WHERE dedupe_key=$1")
            .bind(key)
            .fetch_one(conn)
            .await?;
        return Ok(Enqueued {
            job: job_from_row(&row)?,
            created: false,
        });
    }
    Ok(Enqueued { job, created: true })
}

/// 所有规则变更使用同一排他锁；复核用共享锁，防止新冲突规则插入。
pub(super) async fn lock_rules(conn: &mut PgConnection, exclusive: bool) -> Result<(), Error> {
    let sql = if exclusive {
        "SELECT pg_advisory_xact_lock(30003)"
    } else {
        "SELECT pg_advisory_xact_lock_shared(30003)"
    };
    sqlx::query(sql).execute(conn).await?;
    Ok(())
}

/// 重用旧任务前必须再核对其快照，旧终态不代表本次复核通过。
pub(super) async fn assess_job_at(
    conn: &mut PgConnection,
    rule: Option<&Rule>,
    candidate: api_manger_catalog::domain::IntakeCandidate,
    max: Decimal,
    plan: &Plan,
    rules: &[Rule],
    now: chrono::DateTime<Utc>,
) -> Result<Result<Enqueued, Excluded>, Error> {
    if let Err(failure) = admission_at(&candidate, rule, rules, max, now)? {
        return Ok(Err(Excluded {
            line_id: candidate.line_id,
            reasons: failure.reasons,
            conflicts: failure.conflicts,
        }));
    }

    // 新任务只会在资格和规则复核全部通过后插入；唯一键处理并发重试。
    let enqueued = insert_job(conn, rule, candidate.clone(), max, plan, now).await?;
    // 重用任务必须对比其原快照与固定判定时刻的当前事实。历史终态保持原样。
    let (reasons, existing_conflicts) = revalidate(&enqueued.job, &candidate, rules, now)?;
    if !reasons.is_empty() {
        return Ok(Err(Excluded {
            line_id: candidate.line_id,
            reasons,
            conflicts: existing_conflicts,
        }));
    }
    Ok(Ok(enqueued))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pagination {
    pub page: Option<u32>,
    pub limit: Option<u32>,
}
impl Pagination {
    pub fn values(&self) -> Result<(i64, i64, i64), Error> {
        let page = i64::from(self.page.unwrap_or(1));
        let limit = i64::from(self.limit.unwrap_or(25));
        if page < 1 || !(1..=100).contains(&limit) {
            return Err(Error::Invalid);
        }
        Ok((page, limit, (page - 1) * limit))
    }
}
