//! 可恢复规则执行：固定目录创建快照，每条线路独立提交游标与任务，单次 Worker 步进最多25条。
use crate::{
    Error, Intake,
    application::{self, Claim, ClaimKind, Queue},
    domain::*,
    postgres::{
        Pagination, assess_job_at, decode, encode, find_rule, job_from_row, lock_rules, rules_on,
    },
    simulation::Simulation,
};
use api_manger_access::Permission;
use api_manger_catalog::{Catalog, Page};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{Row, postgres::PgRow};
use std::time::Duration;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnqueueRequest {
    pub expected_version: i64,
    pub request_key: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct ExecutionReceipt {
    pub execution: Execution,
    pub replayed: bool,
}
#[derive(Debug, Serialize)]
pub struct Execution {
    pub id: String,
    pub rule_id: String,
    pub rule_version: i64,
    pub status: String,
    pub total: i64,
    pub processed: i64,
    pub created: i64,
    pub reused: i64,
    pub excluded: i64,
    pub reasons: Vec<String>,
    pub attempts: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct ExecutionItem {
    pub line_id: String,
    pub outcome: String,
    pub job_id: Option<String>,
    pub created: bool,
    pub reasons: Vec<String>,
    pub conflicts: Vec<String>,
}
fn execution(row: &PgRow) -> Result<Execution, Error> {
    Ok(Execution {
        id: row.try_get("id")?,
        rule_id: row.try_get("rule_id")?,
        rule_version: row.try_get("rule_version")?,
        status: row.try_get("status")?,
        total: row.try_get("total")?,
        processed: row.try_get("processed")?,
        created: row.try_get("created")?,
        reused: row.try_get("reused")?,
        excluded: row.try_get("excluded")?,
        reasons: decode(row.try_get("reasons")?)?,
        attempts: row.try_get("attempts")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}
impl Intake {
    pub async fn enqueue(
        &self,
        id: &str,
        input: EnqueueRequest,
    ) -> Result<ExecutionReceipt, Error> {
        if input.expected_version < 1
            || input
                .request_key
                .as_ref()
                .is_some_and(|k| k.trim().is_empty() || k.len() > 128)
        {
            return Err(Error::Invalid);
        }
        let mut tx = self.transaction(true).await?;
        lock_rules(&mut tx, false).await?;
        let rule = find_rule(
            &self.visible_rules(&mut tx, Permission::Configure).await?,
            id,
        )
        .map_err(|e| {
            if self.identity.is_some() {
                Error::Forbidden
            } else {
                e
            }
        })?;
        let scope = self
            .rule_scope(&mut tx, &rule.id, rule.version, Permission::Configure)
            .await?;
        if rule.version != input.expected_version {
            return Err(Error::Conflict);
        }
        let request_key = match input.request_key {
            Some(k) => k,
            None => {
                sqlx::query_scalar("SELECT gen_random_uuid()::text")
                    .fetch_one(&mut *tx)
                    .await?
            }
        };
        // 相同请求键串行仲裁；响应丢失后的重试不得创建另一份执行。
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,30004))")
            .bind(&request_key)
            .execute(&mut *tx)
            .await?;
        if let Some(row) = sqlx::query("SELECT * FROM intake_executions WHERE request_key=$1")
            .bind(&request_key)
            .fetch_optional(&mut *tx)
            .await?
        {
            let execution = execution(&row)?;
            if execution.rule_id != id || execution.rule_version != input.expected_version {
                return Err(Error::Conflict);
            }
            if let Some(identity) = &self.identity {
                identity
                    .audit_resource(
                        &mut tx,
                        scope,
                        "rule_enqueue",
                        &execution.id,
                        execution.rule_version,
                        "committed",
                    )
                    .await?;
            }
            tx.commit().await?;
            return Ok(ExecutionReceipt {
                execution,
                replayed: true,
            });
        }
        lock_rules(&mut tx, false).await?;
        let rule = find_rule(&rules_on(&mut tx).await?, id)?;
        if rule.version != input.expected_version {
            return Err(Error::Conflict);
        }
        let (snapshot, total) = Catalog::intake_scope_on(&mut tx).await?;
        let row=sqlx::query("INSERT INTO intake_executions(request_key,rule_id,rule_version,catalog_snapshot,total) VALUES($1,$2,$3,$4,$5) RETURNING *")
            .bind(request_key).bind(id).bind(input.expected_version).bind(snapshot).bind(total).fetch_one(&mut *tx).await?;
        let execution = execution(&row)?;
        if let Some(identity) = &self.identity {
            identity
                .audit_resource(
                    &mut tx,
                    scope,
                    "rule_enqueue",
                    &execution.id,
                    execution.rule_version,
                    "committed",
                )
                .await?;
        }
        tx.commit().await?;
        Ok(ExecutionReceipt {
            execution,
            replayed: false,
        })
    }
    pub async fn execution(&self, id: &str) -> Result<Execution, Error> {
        let mut tx = self.transaction(false).await?;
        let row = sqlx::query("SELECT * FROM intake_executions WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(if self.identity.is_some() {
                Error::Forbidden
            } else {
                Error::NotFound
            })?;
        let result = execution(&row)?;
        self.rule_scope(
            &mut tx,
            &result.rule_id,
            result.rule_version,
            Permission::Read,
        )
        .await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn execution_items(
        &self,
        id: &str,
        query: &Pagination,
    ) -> Result<Page<ExecutionItem>, Error> {
        let (page, limit, offset) = query.values()?;
        let mut tx = self.transaction(false).await?;
        let scope_row: (String, i64) =
            sqlx::query_as("SELECT rule_id,rule_version FROM intake_executions WHERE id=$1")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(if self.identity.is_some() {
                    Error::Forbidden
                } else {
                    Error::NotFound
                })?;
        self.rule_scope(&mut tx, &scope_row.0, scope_row.1, Permission::Read)
            .await?;
        let total: i64 = sqlx::query_scalar("SELECT processed FROM intake_executions WHERE id=$1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        let mut items:Vec<ExecutionItem>=sqlx::query_scalar("SELECT payload FROM intake_execution_items WHERE execution_id=$1 ORDER BY ordinal LIMIT $2 OFFSET $3")
            .bind(id).bind(limit).bind(offset).fetch_all(&mut *tx).await?.into_iter().map(decode).collect::<Result<Vec<_>,_>>()?;
        if self.identity.is_some() {
            for item in &mut items {
                item.conflicts.clear();
            }
        }
        tx.commit().await?;
        Ok(Page {
            items,
            total,
            page,
            limit,
        })
    }
    async fn execution_line(&self, claim: &Claim) -> Result<bool, Error> {
        let mut tx = self.transaction(true).await?;
        lock_rules(&mut tx, false).await?;
        let row=sqlx::query("SELECT * FROM intake_executions WHERE id=$1 AND claim_token=$2 AND status='running' AND lease_until>clock_timestamp() FOR UPDATE")
            .bind(&claim.job_id).bind(&claim.token).fetch_optional(&mut *tx).await?.ok_or(Error::Conflict)?;
        let progress = execution(&row)?;
        let rules = rules_on(&mut tx).await?;
        let current = rules.iter().find(|r| r.id == progress.rule_id);
        let reason = match current {
            None => Some("rule_deleted"),
            Some(r) if r.version != progress.rule_version => Some("rule_version_changed"),
            Some(r) if r.deleted || !r.spec.enabled => Some("rule_disabled"),
            _ => None,
        };
        if let Some(reason) = reason {
            sqlx::query("UPDATE intake_executions SET status='blocked',reasons=$2,claim_token=NULL,lease_until=NULL,updated_at=now() WHERE id=$1")
                .bind(&progress.id).bind(encode(&vec![reason])?).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(true);
        }
        let rule = current.ok_or(Error::NotFound)?;
        let cursor_group: Option<String> = row.try_get("cursor_group")?;
        let cursor_line: Option<String> = row.try_get("cursor_line")?;
        let snapshot: String = row.try_get("catalog_snapshot")?;
        let candidate = Catalog::intake_page_on(
            &mut tx,
            cursor_group.as_deref().zip(cursor_line.as_deref()),
            1,
            Some(&snapshot),
        )
        .await?
        .pop();
        let Some(candidate) = candidate else {
            let complete = progress.total == progress.processed;
            sqlx::query("UPDATE intake_executions SET status=$2,reasons=$3,claim_token=NULL,lease_until=NULL,updated_at=now() WHERE id=$1")
                .bind(&progress.id).bind(if complete {"completed"} else {"blocked"}).bind(encode(&if complete {vec![]} else {vec!["catalog_scope_changed"]})?).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(true);
        };
        Catalog::lock_intake_line(&mut tx, &candidate.line_id).await?;
        // 获取锁后重读，不能沿用等待锁前观察到的报价或授权。
        let current_candidate = Catalog::intake_candidate_on(&mut tx, &candidate.line_id).await?;
        let assessment = if let Some(current_candidate) = current_candidate {
            let decision_time = Utc::now();
            let preview = preview_item(rule, &rules, current_candidate, decision_time)?;
            if !preview.eligible {
                ExecutionItem {
                    line_id: candidate.line_id.clone(),
                    outcome: "excluded".into(),
                    job_id: None,
                    created: false,
                    reasons: preview.reasons,
                    conflicts: preview.conflicts,
                }
            } else {
                match assess_job_at(
                    &mut tx,
                    Some(rule),
                    preview.candidate,
                    rule.spec.max_multiplier,
                    &rule.spec.plan,
                    &rules,
                    decision_time,
                )
                .await?
                {
                    Ok(item) => ExecutionItem {
                        line_id: candidate.line_id.clone(),
                        outcome: if item.created { "created" } else { "reused" }.into(),
                        job_id: Some(item.job.id),
                        created: item.created,
                        reasons: vec![],
                        conflicts: vec![],
                    },
                    Err(item) => ExecutionItem {
                        line_id: item.line_id,
                        outcome: "excluded".into(),
                        job_id: None,
                        created: false,
                        reasons: item.reasons,
                        conflicts: item.conflicts,
                    },
                }
            }
        } else {
            ExecutionItem {
                line_id: candidate.line_id.clone(),
                outcome: "excluded".into(),
                job_id: None,
                created: false,
                reasons: vec!["line_not_found".into()],
                conflicts: vec![],
            }
        };
        let complete = progress.processed + 1 == progress.total;
        sqlx::query("INSERT INTO intake_execution_items(execution_id,ordinal,line_id,payload) VALUES($1,$2,$3,$4)")
            .bind(&progress.id).bind(progress.processed+1).bind(&candidate.line_id).bind(encode(&assessment)?).execute(&mut *tx).await?;
        sqlx::query("UPDATE intake_executions SET processed=processed+1,created=created+$2,reused=reused+$3,excluded=excluded+$4,cursor_group=$5,cursor_line=$6,status=$7,claim_token=CASE WHEN $8 THEN NULL ELSE claim_token END,lease_until=CASE WHEN $8 THEN NULL ELSE clock_timestamp()+interval '30 seconds' END,updated_at=now() WHERE id=$1")
            .bind(&progress.id).bind(i64::from(assessment.outcome=="created")).bind(i64::from(assessment.outcome=="reused")).bind(i64::from(assessment.outcome=="excluded"))
            .bind(&candidate.group_id).bind(&candidate.line_id).bind(if complete {"completed"} else {"running"}).bind(complete).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(complete)
    }
    async fn job_step(&self, claim: &Claim) -> Result<bool, Error> {
        let mut tx = self.transaction(true).await?;
        lock_rules(&mut tx, false).await?;
        let line_id: String = sqlx::query_scalar("SELECT line_id FROM intake_jobs WHERE id=$1")
            .bind(&claim.job_id)
            .fetch_one(&mut *tx)
            .await?;
        Catalog::lock_intake_line(&mut tx, &line_id).await?;
        let row=sqlx::query("SELECT payload,status FROM intake_jobs WHERE id=$1 AND claim_token=$2 AND status='running' AND lease_until>clock_timestamp() FOR UPDATE")
            .bind(&claim.job_id).bind(&claim.token).fetch_optional(&mut *tx).await?.ok_or(Error::Conflict)?;
        let mut job = job_from_row(&row)?;
        let rules = rules_on(&mut tx).await?;
        if let Some(candidate) = Catalog::intake_candidate_on(&mut tx, &line_id).await? {
            application::advance(&mut job, &candidate, &rules, &Simulation)?;
        } else {
            job.status = Status::Blocked;
            job.reasons = vec!["line_not_found".into()];
        }
        let done = job.status.terminal();
        sqlx::query("UPDATE intake_jobs SET payload=$3,status=$4,claim_token=CASE WHEN $5 THEN NULL ELSE claim_token END,lease_until=CASE WHEN $5 THEN NULL ELSE clock_timestamp()+interval '30 seconds' END WHERE id=$1 AND claim_token=$2")
            .bind(&claim.job_id).bind(&claim.token).bind(encode(&job)?).bind(job.status.as_str()).bind(done).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(done)
    }
}

impl Queue for Intake {
    async fn claim(&self, prefer: ClaimKind) -> Result<Option<Claim>, Error> {
        // 内部固定表名；两个队列均以行锁跳过并发领取，重领必须产生新令牌。
        let order = match prefer {
            ClaimKind::Execution => [
                ("intake_executions", ClaimKind::Execution),
                ("intake_jobs", ClaimKind::Job),
            ],
            ClaimKind::Job => [
                ("intake_jobs", ClaimKind::Job),
                ("intake_executions", ClaimKind::Execution),
            ],
        };
        for (table, kind) in order {
            let sql = format!(
                "WITH next AS (SELECT id FROM {table} WHERE status='queued' OR (status='running' AND lease_until<=clock_timestamp()) ORDER BY created_at,id FOR UPDATE SKIP LOCKED LIMIT 1) UPDATE {table} j SET status='running',claim_token=gen_random_uuid()::text,lease_until=clock_timestamp()+interval '30 seconds',attempts=attempts+1 FROM next WHERE j.id=next.id RETURNING j.id,j.claim_token"
            );
            if let Some(row) = sqlx::query(&sql).fetch_optional(&self.pool).await? {
                return Ok(Some(Claim {
                    job_id: row.try_get("id")?,
                    token: row.try_get("claim_token")?,
                    kind,
                }));
            }
        }
        Ok(None)
    }
    async fn step(&self, claim: &Claim) -> Result<bool, Error> {
        // 有界步进；超时只回滚当前线路，前序游标和证据已提交，不重做整批。
        tokio::time::timeout(Duration::from_secs(5), async {
            match claim.kind {
                ClaimKind::Job => self.job_step(claim).await,
                ClaimKind::Execution => {
                    for _ in 0..25 {
                        if self.execution_line(claim).await? {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                }
            }
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }
    async fn release(&self, claim: &Claim) -> Result<(), Error> {
        let table = match claim.kind {
            ClaimKind::Job => "intake_jobs",
            ClaimKind::Execution => "intake_executions",
        };
        let result = sqlx::query(&format!("UPDATE {table} SET status='queued',claim_token=NULL,lease_until=NULL WHERE id=$1 AND claim_token=$2 AND status='running'"))
            .bind(&claim.job_id).bind(&claim.token).execute(&self.pool).await?;
        if result.rows_affected() != 1 {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}
