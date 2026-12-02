//! PostgreSQL 工作单元：只负责事务、版本持久化、幂等和租约，不复制领域判断。
use crate::{
    Error,
    application::{self, Claim, Queue},
    domain::*,
    simulation::Simulation,
};
use api_manger_catalog::Catalog;
use chrono::Utc;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};

#[derive(Clone)]
pub struct Intake {
    pool: PgPool,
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
    pub rule_id: String,
    pub rule_version: i64,
    pub matched_groups: usize,
    pub eligible_models: usize,
    pub blocked_models: usize,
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

fn encode(value: &impl Serialize) -> Result<Value, Error> {
    serde_json::to_value(value).map_err(|_| Error::Invalid)
}
fn decode<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|_| Error::Unavailable)
}

async fn rules_on(conn: &mut PgConnection) -> Result<Vec<Rule>, Error> {
    sqlx::query("SELECT r.id,v.version,v.spec,v.deleted FROM intake_rules r JOIN intake_rule_versions v ON v.rule_id=r.id AND v.version=r.current_version ORDER BY r.id")
        .fetch_all(conn).await?.iter().map(|r| Ok(Rule { id:r.try_get("id")?, version:r.try_get("version")?,
            deleted:r.try_get("deleted")?, spec: decode(r.try_get("spec")?)? })).collect()
}
fn find_rule(rules: &[Rule], id: &str) -> Result<Rule, Error> {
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

    async fn transaction(&self, write: bool) -> Result<Transaction<'_, Postgres>, Error> {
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
        if write {
            // 固定锁顺序：规则、目录、任务。与编辑/入队/逐轮提交使用同一顺序。
            sqlx::query("LOCK TABLE intake_rules IN SHARE ROW EXCLUSIVE MODE")
                .execute(&mut *tx)
                .await?;
            Catalog::lock_intake_inputs(&mut tx).await?;
        }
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
    pub async fn preview(&self, id: &str) -> Result<Preview, Error> {
        let mut tx = self.transaction(false).await?;
        let rules = rules_on(&mut tx).await?;
        let rule = find_rule(&rules, id)?;
        let candidates = Catalog::intake_candidates_on(&mut tx, None).await?;
        let now = Utc::now();
        let items = candidates
            .into_iter()
            .map(|c| preview_item(&rule, &rules, c, now))
            .collect::<Result<Vec<_>, _>>()?;
        let matched_groups = items
            .iter()
            .filter(|i| i.matched)
            .map(|i| &i.candidate.group_id)
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let eligible_models = items.iter().filter(|i| i.eligible).count();
        let blocked_models = items.len() - eligible_models;
        tx.commit().await?;
        Ok(Preview {
            rule_id: rule.id,
            rule_version: rule.version,
            matched_groups,
            eligible_models,
            blocked_models,
            items,
            simulated: true,
        })
    }
    pub async fn enqueue(&self, id: &str, expected: i64) -> Result<EnqueueResult, Error> {
        let mut tx = self.transaction(true).await?;
        let rules = rules_on(&mut tx).await?;
        let rule = find_rule(&rules, id)?;
        if rule.version != expected {
            return Err(Error::Conflict);
        }
        let candidates = Catalog::intake_candidates_on(&mut tx, None).await?;
        let mut result = EnqueueResult {
            items: vec![],
            excluded: vec![],
        };
        for candidate in candidates {
            let item = preview_item(&rule, &rules, candidate, Utc::now())?;
            if item.eligible {
                result.items.push(
                    insert_job(
                        &mut tx,
                        Some(&rule),
                        item.candidate,
                        rule.spec.max_multiplier,
                        &rule.spec.plan,
                    )
                    .await?,
                );
            } else {
                result.excluded.push(Excluded {
                    line_id: item.candidate.line_id,
                    reasons: item.reasons,
                    conflicts: item.conflicts,
                });
            }
        }
        tx.commit().await?;
        Ok(result)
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
        let mut result = EnqueueResult {
            items: vec![],
            excluded: vec![],
        };
        let ids: std::collections::BTreeSet<_> = input.line_ids.into_iter().collect();
        for id in ids {
            let candidate = Catalog::intake_candidates_on(&mut tx, Some(&id))
                .await?
                .into_iter()
                .next();
            let Some(candidate) = candidate else {
                result.excluded.push(Excluded {
                    line_id: id,
                    reasons: vec!["line_not_found".into()],
                    conflicts: vec![],
                });
                continue;
            };
            let qualification = candidate.eligibility(Some(input.max_multiplier), Utc::now())?;
            if qualification.eligible {
                result.items.push(
                    insert_job(&mut tx, None, candidate, input.max_multiplier, &input.plan).await?,
                );
            } else {
                result.excluded.push(Excluded {
                    line_id: id,
                    reasons: qualification.reasons.iter().map(|s| (*s).into()).collect(),
                    conflicts: vec![],
                });
            }
        }
        tx.commit().await?;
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
fn job_from_row(row: &sqlx::postgres::PgRow) -> Result<Job, Error> {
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
        .eligibility(Some(max), Utc::now())?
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
        created_at: Utc::now(),
    };
    sqlx::query("INSERT INTO intake_jobs(id,dedupe_key,source,rule_id,rule_version,site_id,line_id,status,payload) VALUES($1,$2,$3,$4,$5,$6,$7,'queued',$8)")
        .bind(&job.id).bind(key).bind(source).bind(&job.rule_id).bind(job.rule_version).bind(&job.candidate.site_id).bind(&job.candidate.line_id).bind(encode(&job)?).execute(conn).await?;
    Ok(Enqueued { job, created: true })
}

impl Queue for Intake {
    async fn claim(&self) -> Result<Option<Claim>, Error> {
        // 单语句原子领取，过期租约可回收；新令牌禁止旧领取者继续提交。
        let row = sqlx::query("WITH next AS (SELECT id FROM intake_jobs WHERE status='queued' OR (status='running' AND lease_until<=now()) ORDER BY created_at,id FOR UPDATE SKIP LOCKED LIMIT 1) UPDATE intake_jobs j SET status='running',claim_token=gen_random_uuid()::text,lease_until=now()+interval '30 seconds',attempts=attempts+1 FROM next WHERE j.id=next.id RETURNING j.id,j.claim_token")
            .fetch_optional(&self.pool).await?;
        row.map(|r| {
            Ok(Claim {
                job_id: r.try_get("id")?,
                token: r.try_get("claim_token")?,
            })
        })
        .transpose()
    }
    async fn step(&self, claim: &Claim) -> Result<bool, Error> {
        let mut tx = self.transaction(true).await?;
        let row = sqlx::query("SELECT payload,status FROM intake_jobs WHERE id=$1 AND claim_token=$2 AND status='running' AND lease_until>now() FOR UPDATE")
            .bind(&claim.job_id).bind(&claim.token).fetch_optional(&mut *tx).await?.ok_or(Error::Conflict)?;
        let mut job = job_from_row(&row)?;
        let rules = rules_on(&mut tx).await?;
        let candidate = Catalog::intake_candidates_on(&mut tx, Some(&job.candidate.line_id))
            .await?
            .into_iter()
            .next();
        if let Some(candidate) = candidate {
            application::advance(&mut job, &candidate, &rules, &Simulation)?;
        } else {
            job.status = Status::Blocked;
            job.reasons = vec!["line_not_found".into()];
        }
        let done = job.status.terminal();
        sqlx::query("UPDATE intake_jobs SET payload=$3,status=$4,claim_token=CASE WHEN $5 THEN NULL ELSE claim_token END,lease_until=CASE WHEN $5 THEN NULL ELSE now()+interval '30 seconds' END WHERE id=$1 AND claim_token=$2")
            .bind(&claim.job_id).bind(&claim.token).bind(encode(&job)?).bind(job.status.as_str()).bind(done).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(done)
    }
    async fn release(&self, claim: &Claim) -> Result<(), Error> {
        sqlx::query("UPDATE intake_jobs SET status='queued',claim_token=NULL,lease_until=NULL WHERE id=$1 AND claim_token=$2 AND status='running'")
            .bind(&claim.job_id).bind(&claim.token).execute(&self.pool).await?;
        Ok(())
    }
}
