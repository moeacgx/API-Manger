//! 短事务领取和发送栅栏；外部 HTTP 工作不占数据库事务。
use crate::{Error, QualityJobs, domain::*, postgres::*};
use api_manger_quality::{
    AuthorizedTarget, AuthorizedTargetPort, EvidenceSource, ModelBinding, QualityExecutor, Reason,
    RoundEvidence, RoundLimits,
};
use chrono::Utc;
use serde_json::Value;
use sqlx::{PgConnection, Row};
use std::{future::Future, sync::Arc, time::Duration};

#[derive(Clone)]
pub struct Claim {
    pub id: String,
    pub key: String,
    pub version: i64,
    pub round: u32,
    pub fence: i64,
    pub actor: i64,
    pub periodic: bool,
    pub spec: PlanSpec,
    pub snapshot: TargetSnapshot,
}

/// 默认正式 Worker 不含生产验证器或密钥加载器，绝不将普通 URL 当成受信目标。
pub struct Unconfigured;
impl AuthorizedTargetPort for Unconfigured {
    async fn authorize(&self, _: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
        Err(Reason::CheckNotConfigured)
    }
}

impl QualityJobs {
    /// 周期任务只使用已保存范围及其原始创建者，不借用浏览器会话。
    pub async fn schedule(&self) -> Result<(), Error> {
        self.purge_expired_artifacts().await?;
        let mut tx = transaction(&self.pool).await?;
        let row=sqlx::query("SELECT p.key,p.current_version,p.owner_id,v.spec FROM quality_plans p JOIN quality_plan_versions v ON v.plan_key=p.key AND v.version=p.current_version WHERE p.next_due_at<=clock_timestamp() AND (v.spec->>'enabled')::boolean AND v.spec->>'periodic_seconds' IS NOT NULL ORDER BY p.next_due_at,p.key LIMIT 1 FOR UPDATE OF p SKIP LOCKED").fetch_optional(&mut *tx).await?;
        if let Some(row) = row {
            let spec: PlanSpec = decode(row.try_get("spec")?)?;
            let key: String = row.try_get("key")?;
            let version: i64 = row.try_get("current_version")?;
            let actor: i64 = row.try_get("owner_id")?;
            let seconds = spec.periodic_seconds.ok_or(Error::Unavailable)?;
            let operation = format!(
                "periodic:{version}:{}",
                Utc::now().timestamp() / i64::from(seconds)
            );
            // 真正调用前仍会再次检查用户、实例授权和登记中的周期许可。
            enqueue_on(&mut tx, &key, version, &spec, &operation, actor, true).await?;
            sqlx::query("UPDATE quality_plans SET next_due_at=clock_timestamp()+make_interval(secs=>$2::bigint::double precision) WHERE key=$1").bind(&key).bind(i64::from(seconds)).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn claim(&self) -> Result<Option<Claim>, Error> {
        // 总扫描也有时限；任何数据库失败均不升级为外部调用。
        tokio::time::timeout(Duration::from_secs(2), self.claim_scan())
            .await
            .map_err(|_| Error::Unavailable)?
    }
    async fn claim_scan(&self) -> Result<Option<Claim>, Error> {
        let mut visited = Vec::<String>::new();
        let mut failure = None;
        for _ in 0..16 {
            let cursor = self
                .claim_cursor
                .lock()
                .map_err(|_| Error::Unavailable)?
                .clone();
            let mut tx = transaction(&self.pool).await?;
            // 全局领取锁只用于短事务，跨进程限制最多八个运行轮次；不阻塞等待。
            let global: bool = sqlx::query_scalar(
                "SELECT pg_try_advisory_xact_lock(hashtext(current_schema()),17017)",
            )
            .fetch_one(&mut *tx)
            .await?;
            if !global {
                return Ok(None);
            }
            // 满额计划和被其它计划同线路占用的任务不参与普通候选；过期领取仍能恢复。
            let row=sqlx::query("SELECT p.key,p.current_version,v.spec FROM quality_plans p JOIN quality_plan_versions v ON v.plan_key=p.key AND v.version=p.current_version WHERE p.key<>ALL($2) AND (EXISTS(SELECT 1 FROM quality_jobs j WHERE j.plan_key=p.key AND j.status='running' AND j.lease_until<=clock_timestamp()) OR ((SELECT count(*) FROM quality_jobs active WHERE active.plan_key=p.key AND active.status='running') < (v.spec->>'maximum_concurrency')::bigint AND EXISTS(SELECT 1 FROM quality_jobs j WHERE j.plan_key=p.key AND j.status='queued' AND j.next_at<=clock_timestamp() AND NOT EXISTS(SELECT 1 FROM quality_jobs other WHERE other.line_id=j.line_id AND other.status='running')))) ORDER BY (p.key<=$1),p.key LIMIT 1 FOR UPDATE OF p SKIP LOCKED")
                .bind(&cursor).bind(&visited).fetch_optional(&mut *tx).await?;
            let Some(row) = row else {
                tx.commit().await?;
                break;
            };
            let key: String = row.try_get("key")?;
            *self.claim_cursor.lock().map_err(|_| Error::Unavailable)? = key.clone();
            visited.push(key.clone());
            match claim_on(
                &mut tx,
                key,
                row.try_get("current_version")?,
                decode(row.try_get("spec")?)?,
            )
            .await
            {
                Ok(claim) => {
                    tx.commit().await?;
                    if claim.is_some() {
                        return Ok(claim);
                    }
                }
                Err(error) => {
                    failure = Some(error);
                    tx.rollback().await?;
                }
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(None),
        }
    }
    pub async fn execute(
        &self,
        claim: &Claim,
        executor: &QualityExecutor,
        port: &impl AuthorizedTargetPort,
    ) -> Result<(), Error> {
        #[cfg(feature = "trusted-model-test")]
        if self.delegation.is_some() {
            return Err(Error::Forbidden);
        }
        self.execute_registered(claim, executor, port).await
    }
    /// 仅本 crate 的受信装配路径可进入；外部委托句柄不能混接任意域端口。
    pub(crate) async fn execute_registered(
        &self,
        claim: &Claim,
        executor: &QualityExecutor,
        port: &impl AuthorizedTargetPort,
    ) -> Result<(), Error> {
        let guard = Guard {
            jobs: self,
            claim,
            port,
        };
        let mut plan = claim.spec.executor_plan(
            &claim.key,
            claim.version,
            &claim.snapshot.binding.line_id,
            claim.round,
        )?;
        executor.configure_registered_fingerprint(&claim.snapshot.binding, &mut plan);
        let store = crate::artifacts::ClaimStore { jobs: self, claim };
        let result = executor
            .run_round_with_artifacts(
                &guard,
                claim.snapshot.binding.clone(),
                plan,
                RoundLimits {
                    maximum_requests: claim.spec.round_requests,
                    maximum_duration: Duration::from_secs(u64::from(
                        claim.spec.round_timeout_seconds,
                    )),
                    request_timeout: Duration::from_secs(u64::from(
                        claim.spec.request_timeout_seconds,
                    )),
                    maximum_response_bytes: if self.artifact_policy.is_some() {
                        8 * 1024 * 1024
                    } else {
                        16384
                    },
                },
                &store,
            )
            .await;
        self.finish(claim, result).await
    }
    pub(crate) async fn gate(&self, claim: &Claim, sample: Option<&str>) -> Result<bool, Error> {
        // 撤回写锁与意图提交串行化；已提交意图保持原计费/未知结果边界。
        #[cfg(feature = "postgres-integration")]
        let _permit = match &self.delegation {
            Some(delegation) => Some(delegation.lease().await?),
            None => None,
        };
        let mut tx = transaction(&self.pool).await?;
        let allowed = self.gate_on(&mut tx, claim, sample).await?;
        tx.commit().await?;
        Ok(allowed)
    }
    pub(crate) async fn gate_on(
        &self,
        conn: &mut PgConnection,
        claim: &Claim,
        sample: Option<&str>,
    ) -> Result<bool, Error> {
        let tx = conn;
        // 顺序与 #29 会话写命令一致：用户 → 实例 → 授权 → 计划 → 任务。
        let trial_current: bool = sqlx::query_scalar(r#"
            SELECT NOT EXISTS (SELECT FROM intake_trials t WHERE t.job_id=$1 AND NOT EXISTS (
                SELECT FROM intake_rules r JOIN intake_rule_versions rv ON rv.rule_id=r.id AND rv.version=r.current_version
                JOIN intake_rule_scopes sc ON sc.rule_id=r.id AND sc.rule_version=r.current_version
                JOIN access_grants gr ON gr.actor_id=t.actor_id AND gr.instance_id=sc.instance_id AND gr.permission='configure'
                JOIN access_instances inst ON inst.id=sc.instance_id AND inst.enabled
                JOIN catalog_lines l ON l.id=t.line_id AND l.group_id=t.facts->>'group'
                JOIN catalog_account_groups ag ON ag.group_id=l.group_id AND ag.account_id=t.account_id
                JOIN catalog_account_directory a ON a.id=ag.account_id AND a.site_id=ag.site_id
                JOIN catalog_site_api_connections c ON c.site_id=a.site_id AND c.account_id=a.id AND c.envelope_scope='account'
                JOIN catalog_site_api_grants p ON p.site_id=c.site_id AND p.account_id=c.account_id
                    AND p.api_base_url=c.api_base_url AND p.method=c.method
                JOIN catalog_group_model_vendors mv ON mv.group_id=l.group_id AND mv.model_key=l.model_key
                JOIN catalog_vendors v ON v.key=mv.vendor_key AND v.active
                WHERE r.id=t.rule_id AND r.current_version=t.rule_version AND NOT rv.deleted
                  AND rv.spec->>'enabled'='true' AND t.stopped_at IS NULL AND t.actor_id=$2
                  AND (a.actor_id IS NULL OR a.actor_id=t.actor_id) AND p.enabled AND p.expires_at>clock_timestamp()
                  AND c.version::text=t.facts#>>'{origin,connection}' AND p.generation::text=t.facts#>>'{origin,grant}'
                  AND mv.state='confirmed' AND mv.version::text=t.facts#>>'{origin,vendor_version}'
                  AND v.key=t.facts#>>'{origin,vendor}' AND l.model_key=t.facts->>'model'
            ))"#).bind(&claim.id).bind(claim.actor).fetch_one(&mut *tx).await?;
        let authority = worker_authority(tx, claim.actor, claim.snapshot.instance_id).await?
            && credential_authority(tx, claim.actor, &claim.snapshot).await?;
        #[cfg(feature = "trusted-model-test")]
        if let Some(delegation) = &self.delegation
            && !delegation.current(tx, claim).await?
        {
            return Ok(false);
        }
        let (version, spec) = lock_plan(tx, &claim.key).await?;
        let row=sqlx::query("SELECT j.*,o.actor_id,o.periodic,lease_until>clock_timestamp() lease_valid FROM quality_jobs j JOIN quality_operations o ON o.id=j.operation_id WHERE j.id=$1 FOR UPDATE OF j FOR SHARE OF o").bind(&claim.id).fetch_one(&mut *tx).await?;
        if encode(&claim.spec)? != encode(&spec)?
            || row.try_get::<&str, _>("line_id")? != claim.snapshot.binding.line_id
            || row.try_get::<i64, _>("actor_id")? != claim.actor
            || row.try_get::<bool, _>("periodic")? != claim.periodic
            || row.try_get::<&str, _>("plan_key")? != claim.key
            || row.try_get::<i64, _>("plan_version")? != claim.version
            || row.try_get::<Option<i64>, _>("target_version")?
                != Some(claim.snapshot.registration_version)
            || row.try_get::<i32, _>("round")? != claim.round as i32
            || row.try_get::<Value, _>("snapshot")? != encode(&claim.snapshot)?
            || row.try_get::<i64, _>("fence")? != claim.fence
            || row.try_get::<&str, _>("status")? != "running"
            || row.try_get::<Option<bool>, _>("lease_valid")? != Some(true)
        {
            return Ok(false);
        }
        #[cfg(feature = "trusted-model-test")]
        if self.delegation.is_some() && delegated_unresolved_on(tx, claim).await? {
            stop(tx, &claim.id, "blocked", "prior_unknown").await?;
            return Ok(false);
        }
        let block =
            if unresolved_on(tx, &claim.key, &claim.snapshot.binding.line_id, &claim.id).await? {
                Some("prior_unknown")
            } else if !snapshot_in_scope(
                tx,
                &claim.key,
                claim.version,
                &claim.snapshot.binding.line_id,
                &claim.snapshot,
            )
            .await?
            {
                Some("scope_changed")
            } else if !trial_current {
                Some("intake_scope_changed")
            } else if !authority {
                Some("scope_revoked")
            } else if version != claim.version || !spec.enabled {
                Some("plan_changed")
            } else {
                current_target(tx, &claim.snapshot, claim.periodic).await?
            };
        if let Some(reason) = block {
            stop(tx, &claim.id, "blocked", reason).await?;
            return Ok(false);
        }
        if let Some(sample) = sample {
            let used: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM quality_requests WHERE job_id=$1 AND round=$2",
            )
            .bind(&claim.id)
            .bind(claim.round as i32)
            .fetch_one(&mut *tx)
            .await?;
            let duplicate:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM quality_requests WHERE job_id=$1 AND round=$2 AND sample_key=$3)").bind(&claim.id).bind(claim.round as i32).bind(sample).fetch_one(&mut *tx).await?;
            if duplicate {
                stop(tx, &claim.id, "unknown", "duplicate_request").await?;
                return Ok(false);
            }
            let plan_row = sqlx::query("SELECT * FROM quality_plans WHERE key=$1")
                .bind(&claim.key)
                .fetch_one(&mut *tx)
                .await?;
            let tokens = claim.snapshot.request_token_ceiling;
            let cost = claim.snapshot.request_cost_micros_cny;
            sqlx::query("INSERT INTO quality_line_budgets(plan_key,line_id) VALUES($1,$2) ON CONFLICT DO NOTHING").bind(&claim.key).bind(&claim.snapshot.binding.line_id).execute(&mut *tx).await?;
            let line_row = sqlx::query(
                "SELECT * FROM quality_line_budgets WHERE plan_key=$1 AND line_id=$2 FOR UPDATE",
            )
            .bind(&claim.key)
            .bind(&claim.snapshot.binding.line_id)
            .fetch_one(&mut *tx)
            .await?;
            if used >= i64::from(spec.round_requests)
                || !spec.plan_budget.fits(reserved(&plan_row)?, tokens, cost)
                || !spec.line_budget.fits(reserved(&line_row)?, tokens, cost)
            {
                stop(tx, &claim.id, "budget_exhausted", "budget_limit").await?;
                return Ok(false);
            }
            if crate::artifacts::artifact_sample(sample).is_some()
                && !crate::artifacts::reserve(tx, self.artifact_policy.as_ref(), claim, sample)
                    .await?
            {
                stop(tx, &claim.id, "budget_exhausted", "artifact_budget_limit").await?;
                return Ok(false);
            }
            // 到这里可能等过预算锁；在实际意图写语句中复验绝对截止时间。
            #[cfg(not(feature = "trusted-model-test"))]
            let expires: Option<chrono::DateTime<Utc>> = None;
            #[cfg(feature = "trusted-model-test")]
            let expires = self.delegation.as_ref().map(|d| d.expires_at());
            let inserted=sqlx::query("INSERT INTO quality_requests(job_id,round,sample_key,fence,reserved_tokens,reserved_cost) SELECT $1,$2,$3,$4,$5,$6 WHERE EXISTS(SELECT 1 FROM quality_jobs WHERE id=$1 AND status='running' AND fence=$4 AND round=$2 AND lease_until>clock_timestamp()) AND ($7::timestamptz IS NULL OR clock_timestamp()<$7)")
                .bind(&claim.id).bind(claim.round as i32).bind(sample).bind(claim.fence).bind(tokens).bind(cost).bind(expires).execute(&mut *tx).await?;
            if inserted.rows_affected() != 1 {
                return Err(Error::Forbidden);
            }
            sqlx::query("UPDATE quality_plans SET requests_reserved=requests_reserved+1,tokens_reserved=tokens_reserved+$2,cost_reserved=cost_reserved+$3 WHERE key=$1").bind(&claim.key).bind(tokens).bind(cost).execute(&mut *tx).await?;
            sqlx::query("UPDATE quality_jobs SET requests_reserved=requests_reserved+1,tokens_reserved=tokens_reserved+$2,cost_reserved=cost_reserved+$3 WHERE id=$1").bind(&claim.id).bind(tokens).bind(cost).execute(&mut *tx).await?;
            sqlx::query("UPDATE quality_line_budgets SET requests_reserved=requests_reserved+1,tokens_reserved=tokens_reserved+$3,cost_reserved=cost_reserved+$4 WHERE plan_key=$1 AND line_id=$2").bind(&claim.key).bind(&claim.snapshot.binding.line_id).bind(tokens).bind(cost).execute(&mut *tx).await?;
        }
        #[cfg(not(feature = "trusted-model-test"))]
        let expires: Option<chrono::DateTime<Utc>> = None;
        #[cfg(feature = "trusted-model-test")]
        let expires = self.delegation.as_ref().map(|d| d.expires_at());
        // 目标锁等待也可能跨过有效期；解密前不能复用早先的 live 布尔快照。
        let live:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM quality_jobs WHERE id=$1 AND status='running' AND fence=$2 AND round=$3 AND lease_until>clock_timestamp()) AND ($4::timestamptz IS NULL OR clock_timestamp()<$4) AND clock_timestamp()<$5")
            .bind(&claim.id).bind(claim.fence).bind(claim.round as i32).bind(expires).bind(claim.snapshot.expires_at).fetch_one(&mut *tx).await?;
        if !live {
            return Err(Error::Forbidden);
        }
        Ok(true)
    }
    pub async fn finish(
        &self,
        claim: &Claim,
        result: Result<RoundEvidence, Reason>,
    ) -> Result<(), Error> {
        let mut tx = transaction(&self.pool).await?;
        let formal_claim = claim.snapshot.source == Source::AuthorizedTrial;
        #[cfg(feature = "trusted-model-test")]
        let formal_delegation = self
            .delegation
            .as_ref()
            .filter(|delegation| delegation.requires_formal_finish_authority());
        if formal_claim && !claim_is_current(&mut tx, claim, false).await? {
            tx.commit().await?;
            return Ok(());
        }
        let mut final_authority_current = !formal_claim;
        #[cfg(feature = "trusted-model-test")]
        if formal_claim {
            final_authority_current = match formal_delegation {
                Some(delegation) => delegation.current(&mut tx, claim).await?,
                None => false,
            };
        }
        let (plan_version, plan_spec) = if formal_claim {
            match try_lock_plan(&mut tx, &claim.key).await? {
                Some(plan) => plan,
                None => {
                    tx.rollback().await?;
                    return Ok(());
                }
            }
        } else {
            lock_plan(&mut tx, &claim.key).await?
        };
        let row_query = if formal_claim {
            "SELECT j.fence,j.status,j.round,j.plan_key,j.plan_version,j.line_id,j.target_version,j.snapshot,j.lease_until,j.lease_until>clock_timestamp() lease_valid,o.actor_id,o.periodic FROM quality_jobs j JOIN quality_operations o ON o.id=j.operation_id WHERE j.id=$1 FOR UPDATE OF j NOWAIT FOR SHARE OF o NOWAIT"
        } else {
            "SELECT j.fence,j.status,j.round,j.plan_key,j.plan_version,j.line_id,j.target_version,j.snapshot,j.lease_until>clock_timestamp() lease_valid,o.actor_id,o.periodic FROM quality_jobs j JOIN quality_operations o ON o.id=j.operation_id WHERE j.id=$1 FOR UPDATE OF j FOR SHARE OF o"
        };
        let row = match sqlx::query(row_query)
            .bind(&claim.id)
            .fetch_optional(&mut *tx)
            .await
        {
            Ok(Some(row)) => row,
            Ok(None) => {
                tx.rollback().await?;
                return Ok(());
            }
            Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("55P03") => {
                tx.rollback().await?;
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        let task_matches = row.try_get::<i64, _>("fence")? == claim.fence
            && row.try_get::<&str, _>("status")? == "running"
            && row.try_get::<Option<bool>, _>("lease_valid")? == Some(true)
            && row.try_get::<i32, _>("round")? == claim.round as i32
            && row.try_get::<&str, _>("plan_key")? == claim.key
            && row.try_get::<i64, _>("plan_version")? == claim.version
            && row.try_get::<&str, _>("line_id")? == claim.snapshot.binding.line_id
            && row.try_get::<Option<i64>, _>("target_version")?
                == Some(claim.snapshot.registration_version)
            && row.try_get::<Value, _>("snapshot")? == encode(&claim.snapshot)?
            && row.try_get::<i64, _>("actor_id")? == claim.actor
            && row.try_get::<bool, _>("periodic")? == claim.periodic;
        if !task_matches {
            tx.commit().await?;
            return Ok(());
        }
        #[cfg(feature = "trusted-model-test")]
        let original_lease_until = if formal_claim {
            row.try_get::<Option<chrono::DateTime<Utc>>, _>("lease_until")?
        } else {
            None
        };
        if !formal_claim
            && (plan_version != claim.version || encode(&plan_spec)? != encode(&claim.spec)?)
        {
            tx.commit().await?;
            return Ok(());
        }
        if formal_claim {
            final_authority_current &= plan_version == claim.version
                && plan_spec.enabled
                && encode(&plan_spec)? == encode(&claim.spec)?;
            if final_authority_current {
                final_authority_current = snapshot_in_scope(
                    &mut tx,
                    &claim.key,
                    claim.version,
                    &claim.snapshot.binding.line_id,
                    &claim.snapshot,
                )
                .await?
                    && current_target(&mut tx, &claim.snapshot, claim.periodic)
                        .await?
                        .is_none()
                    && current_quote_is_live(&mut tx, &claim.snapshot).await?;
            }
        }
        #[cfg(feature = "trusted-model-test")]
        if formal_claim && let Some(delegation) = formal_delegation {
            // 共享权限锁已按顺序取得并保持；目录锁等待后再次用DB时钟检查硬期限。
            let still_live: bool = sqlx::query_scalar(
                "SELECT clock_timestamp()<$1 AND clock_timestamp()<$2 AND EXISTS(
                    SELECT 1 FROM quality_jobs WHERE id=$3 AND status='running'
                    AND fence=$4 AND round=$5 AND lease_until>clock_timestamp()
                )",
            )
            .bind(delegation.expires_at())
            .bind(claim.snapshot.expires_at)
            .bind(&claim.id)
            .bind(claim.fence)
            .bind(claim.round as i32)
            .fetch_one(&mut *tx)
            .await?;
            final_authority_current &= still_live;
        }
        if formal_claim && !final_authority_current {
            let sent: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM quality_requests WHERE job_id=$1 AND round=$2 AND fence=$3)",
            )
            .bind(&claim.id)
            .bind(claim.round as i32)
            .bind(claim.fence)
            .fetch_one(&mut *tx)
            .await?;
            stop(
                &mut tx,
                &claim.id,
                if sent { "unknown" } else { "blocked" },
                if sent {
                    "request_outcome_unknown"
                } else if matches!(&result, Err(Reason::CheckNotConfigured)) {
                    "not_configured"
                } else {
                    "authorization_denied"
                },
            )
            .await?;
            tx.commit().await?;
            return Ok(());
        }
        match result {
            Ok(evidence) => {
                let source = match evidence.source {
                    EvidenceSource::AuthorizedTrial => Source::AuthorizedTrial,
                    EvidenceSource::ProtocolFixture => Source::ProtocolFixture,
                    _ => return Err(Error::Invalid),
                };
                if source != claim.snapshot.source
                    || evidence.binding != claim.snapshot.binding
                    || evidence.round != claim.round
                    || evidence.plan_key != claim.key
                    || evidence.plan_version != claim.version.to_string()
                    || evidence.qualifies_for_intake
                {
                    return Err(Error::Invalid);
                }
                // 逐项对账持久意图；提交回执丢失不能靠另一个已观察样本结清。
                let intents: Vec<(String, i64)> = sqlx::query_as(
                    "SELECT sample_key,fence FROM quality_requests WHERE job_id=$1 AND round=$2",
                )
                .bind(&claim.id)
                .bind(claim.round as i32)
                .fetch_all(&mut *tx)
                .await?;
                let unknown = unaccounted(&evidence, &intents, claim.fence);
                let passed = evidence.outcome == api_manger_quality::Outcome::Passed;
                let outcome = encode(&evidence.outcome)?;
                sqlx::query("INSERT INTO quality_rounds(job_id,round,fence,source,outcome,evidence,snapshot) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING")
                    .bind(&claim.id).bind(claim.round as i32).bind(claim.fence).bind(source.as_str()).bind(outcome.as_str().ok_or(Error::Invalid)?).bind(encode(&evidence)?).bind(encode(&claim.snapshot)?).execute(&mut *tx).await?;
                let (status, reason) = if unknown {
                    ("unknown", "request_outcome_unknown")
                } else if !passed {
                    ("completed", "checks_not_passed")
                } else if claim.round >= claim.spec.rounds {
                    ("completed", "rounds_completed")
                } else {
                    ("queued", "next_round")
                };
                sqlx::query("UPDATE quality_jobs SET status=$2,reason=$3,round=round+1,lease_until=NULL,next_at=clock_timestamp()+make_interval(secs=>$4::bigint::double precision) WHERE id=$1")
                    .bind(&claim.id).bind(status).bind(reason).bind(i64::from(claim.spec.interval_seconds)).execute(&mut *tx).await?;
                #[cfg(feature = "trusted-model-test")]
                if formal_claim && let Some(delegation) = formal_delegation {
                    let quote_live = current_quote_is_live(&mut tx, &claim.snapshot).await?;
                    // 写入及可能等待的复核结束后，用数据库时钟检查锁定原行的严格截止。
                    // 新任务行已清空租约，不能再从它推断原领取仍有效。
                    let (lease_live, authority_live): (bool, bool) = sqlx::query_as(
                        "SELECT coalesce(clock_timestamp()<$1,false),
                         clock_timestamp()<$2 AND clock_timestamp()<$3",
                    )
                    .bind(original_lease_until)
                    .bind(delegation.expires_at())
                    .bind(claim.snapshot.expires_at)
                    .fetch_one(&mut *tx)
                    .await?;
                    if !lease_live {
                        // 过期领取只回滚；由 claim_on 恢复，不能用旧 claim 再改状态。
                        tx.rollback().await?;
                        return Ok(());
                    }
                    if !authority_live || !quote_live {
                        tx.rollback().await?;
                        self.mark_formal_round_unknown(claim).await?;
                        return Ok(());
                    }
                }
            }
            Err(reason) => {
                let sent: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM quality_requests WHERE job_id=$1 AND round=$2)",
                )
                .bind(&claim.id)
                .bind(claim.round as i32)
                .fetch_one(&mut *tx)
                .await?;
                stop(
                    &mut tx,
                    &claim.id,
                    if sent { "unknown" } else { "blocked" },
                    if sent {
                        "request_outcome_unknown"
                    } else if reason == Reason::CheckNotConfigured {
                        "not_configured"
                    } else {
                        "authorization_denied"
                    },
                )
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    #[cfg(feature = "trusted-model-test")]
    async fn mark_formal_round_unknown(&self, claim: &Claim) -> Result<(), Error> {
        let mut tx = transaction(&self.pool).await?;
        if try_lock_plan(&mut tx, &claim.key).await?.is_none() {
            tx.rollback().await?;
            return Ok(());
        }
        if claim_is_current(&mut tx, claim, true).await? {
            let sent: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM quality_requests WHERE job_id=$1 AND round=$2 AND fence=$3)",
            )
            .bind(&claim.id)
            .bind(claim.round as i32)
            .bind(claim.fence)
            .fetch_one(&mut *tx)
            .await?;
            stop(
                &mut tx,
                &claim.id,
                if sent { "unknown" } else { "blocked" },
                if sent {
                    "request_outcome_unknown"
                } else {
                    "authorization_denied"
                },
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
// 每次仅检查最多十六个任务；返回前释放事务，不持锁等待 HTTP。
async fn claim_on(
    conn: &mut PgConnection,
    key: String,
    version: i64,
    spec: PlanSpec,
) -> Result<Option<Claim>, Error> {
    sqlx::query("UPDATE quality_jobs j SET status=CASE WHEN EXISTS(SELECT 1 FROM quality_requests r WHERE r.job_id=j.id AND r.round=j.round) THEN 'unknown' ELSE 'queued' END,reason=CASE WHEN EXISTS(SELECT 1 FROM quality_requests r WHERE r.job_id=j.id AND r.round=j.round) THEN 'restart_unknown' ELSE 'lease_recovered' END,fence=fence+1,lease_until=NULL WHERE plan_key=$1 AND status='running' AND lease_until<=clock_timestamp()")
        .bind(&key).execute(&mut *conn).await?;
    sqlx::query("UPDATE quality_jobs SET status='superseded',reason='plan_changed',fence=fence+1 WHERE plan_key=$1 AND status='queued' AND (plan_version<>$2 OR NOT $3)")
        .bind(&key).bind(version).bind(spec.enabled).execute(&mut *conn).await?;
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quality_jobs WHERE plan_key=$1 AND status='running'",
    )
    .bind(&key)
    .fetch_one(&mut *conn)
    .await?;
    let global: i64 =
        sqlx::query_scalar("SELECT count(*) FROM quality_jobs WHERE status='running'")
            .fetch_one(&mut *conn)
            .await?;
    if active >= i64::from(spec.maximum_concurrency) || global >= 8 {
        return Ok(None);
    }
    let rows=sqlx::query("SELECT j.*,o.actor_id,o.periodic FROM quality_jobs j JOIN quality_operations o ON o.id=j.operation_id WHERE j.plan_key=$1 AND j.status='queued' AND j.next_at<=clock_timestamp() AND NOT EXISTS(SELECT 1 FROM quality_jobs other WHERE other.line_id=j.line_id AND other.status='running') ORDER BY j.next_at,j.id LIMIT 16 FOR UPDATE OF j SKIP LOCKED")
        .bind(&key).fetch_all(&mut *conn).await?;
    for row in rows {
        let id: String = row.try_get("id")?;
        let line: String = row.try_get("line_id")?;
        if unresolved_on(conn, &key, &line, &id).await? {
            stop(conn, &id, "blocked", "prior_unknown").await?;
            continue;
        }
        let snapshot: TargetSnapshot = decode(row.try_get("snapshot")?)?;
        if !snapshot_in_scope(conn, &key, version, &line, &snapshot).await? {
            stop(conn, &id, "blocked", "scope_changed").await?;
            continue;
        }
        let got: bool =
            sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1,17017))")
                .bind(&line)
                .fetch_one(&mut *conn)
                .await?;
        if !got {
            continue;
        }
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM quality_jobs WHERE line_id=$1 AND status='running')",
        )
        .bind(&line)
        .fetch_one(&mut *conn)
        .await?;
        if active {
            continue;
        }
        let fence:i64=sqlx::query_scalar("UPDATE quality_jobs SET status='running',reason='claimed',fence=fence+1,lease_until=clock_timestamp()+interval '65 seconds' WHERE id=$1 RETURNING fence").bind(&id).fetch_one(&mut *conn).await?;
        return Ok(Some(Claim {
            id,
            key,
            version,
            round: row.try_get::<i32, _>("round")? as u32,
            fence,
            actor: row.try_get("actor_id")?,
            periodic: row.try_get("periodic")?,
            spec,
            snapshot,
        }));
    }
    Ok(None)
}

struct Guard<'a, P> {
    jobs: &'a QualityJobs,
    claim: &'a Claim,
    port: &'a P,
}
impl<P: AuthorizedTargetPort> AuthorizedTargetPort for Guard<'_, P> {
    fn fingerprint_budget(
        &self,
        binding: &ModelBinding,
    ) -> Option<api_manger_quality::FingerprintRequestBudget> {
        let s = &self.claim.snapshot;
        if binding != &s.binding || s.request_token_ceiling <= 0 || s.request_cost_micros_cny <= 0 {
            return None;
        }
        let tokens = s.request_token_ceiling.checked_mul(3)?;
        let cost = s.request_cost_micros_cny.checked_mul(3)?;
        // 不扩大计划已批准的上限；三题总上界无法覆盖则不提供指纹预算证明。
        if self.claim.spec.round_requests < 3
            || [self.claim.spec.line_budget, self.claim.spec.plan_budget]
                .iter()
                .any(|b| b.requests < 3 || b.tokens < tokens || b.cost_micros_cny < cost)
        {
            return None;
        }
        Some(api_manger_quality::FingerprintRequestBudget {
            token_ceiling: s.request_token_ceiling as u64,
            cost_micros_cny: s.request_cost_micros_cny as u64,
            billing_version: s.billing_version.clone(),
        })
    }
    async fn authorize(&self, binding: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
        if binding != &self.claim.snapshot.binding
            || !self
                .jobs
                .gate(self.claim, None)
                .await
                .map_err(|_| Reason::AuthorizationDenied)?
        {
            return Err(Reason::AuthorizationDenied);
        }
        let target = self.port.authorize(binding).await?;
        let expected = match self.claim.snapshot.source {
            Source::AuthorizedTrial => EvidenceSource::AuthorizedTrial,
            Source::ProtocolFixture => EvidenceSource::ProtocolFixture,
            Source::Simulation => return Err(Reason::AuthorizationDenied),
        };
        if target.source() != expected {
            return Err(Reason::AuthorizationDenied);
        }
        Ok(target)
    }
    async fn before_request(&self, binding: &ModelBinding, sample: &str) -> Result<(), Reason> {
        if binding != &self.claim.snapshot.binding
            || !self
                .jobs
                .gate(self.claim, Some(sample))
                .await
                .map_err(|_| Reason::AuthorizationDenied)?
        {
            return Err(Reason::AuthorizationDenied);
        }
        Ok(())
    }
}
pub(crate) async fn worker_authority(
    conn: &mut PgConnection,
    actor: i64,
    instance: Option<i64>,
) -> Result<bool, Error> {
    let role: Option<String> =
        sqlx::query_scalar("SELECT role FROM access_users WHERE id=$1 AND enabled FOR SHARE")
            .bind(actor)
            .fetch_optional(&mut *conn)
            .await?;
    if role.as_deref() != Some("administrator") {
        return Ok(false);
    }
    if let Some(instance) = instance {
        let enabled: Option<bool> =
            sqlx::query_scalar("SELECT enabled FROM access_instances WHERE id=$1 FOR SHARE")
                .bind(instance)
                .fetch_optional(&mut *conn)
                .await?;
        if enabled != Some(true) {
            return Ok(false);
        }
        let grant:Option<i64>=sqlx::query_scalar("SELECT actor_id FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='configure' FOR SHARE").bind(actor).bind(instance).fetch_optional(conn).await?;
        if grant.is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// 密钥正文仍只在凭据端口内部读取；发送栅栏及候选复验只锁权威元数据。
pub(crate) async fn credential_authority(
    conn: &mut PgConnection,
    actor: i64,
    snapshot: &TargetSnapshot,
) -> Result<bool, Error> {
    if snapshot.source == Source::ProtocolFixture {
        return Ok(true);
    }
    let (Some(instance), Some(target), Some(id), Some(version)) = (
        snapshot.instance_id,
        snapshot.upstream_target_id,
        snapshot.credential_id,
        snapshot.credential_version,
    ) else {
        return Ok(false);
    };
    let enabled: Option<bool> = sqlx::query_scalar(
        "SELECT enabled FROM access_credential_targets WHERE id=$1 AND instance_id=$2 FOR SHARE",
    )
    .bind(target)
    .bind(instance)
    .fetch_optional(&mut *conn)
    .await?;
    if enabled != Some(true) {
        return Ok(false);
    }
    let grant:Option<i64>=sqlx::query_scalar("SELECT actor_id FROM access_credential_grants WHERE actor_id=$1 AND instance_id=$2 AND target_id=$3 AND purpose='model_test' FOR SHARE").bind(actor).bind(instance).bind(target).fetch_optional(&mut *conn).await?;
    if grant.is_none() {
        return Ok(false);
    }
    let current:Option<i64>=sqlx::query_scalar("SELECT version FROM access_credentials WHERE id=$1 AND instance_id=$2 AND target_id=$3 AND purpose='model_test' AND NOT revoked FOR SHARE").bind(id).bind(instance).bind(target).fetch_optional(conn).await?;
    Ok(current == Some(version))
}
async fn stop(conn: &mut PgConnection, id: &str, status: &str, reason: &str) -> Result<(), Error> {
    sqlx::query(
        "UPDATE quality_jobs SET status=$2,reason=$3,fence=fence+1,lease_until=NULL WHERE id=$1",
    )
    .bind(id)
    .bind(status)
    .bind(reason)
    .execute(conn)
    .await?;
    Ok(())
}

async fn claim_is_current(
    conn: &mut PgConnection,
    claim: &Claim,
    lock: bool,
) -> Result<bool, Error> {
    let query = if lock {
        "SELECT j.fence,j.status,j.round,j.plan_key,j.plan_version,j.line_id,j.target_version,j.snapshot,j.lease_until>clock_timestamp() lease_valid,o.actor_id,o.periodic FROM quality_jobs j JOIN quality_operations o ON o.id=j.operation_id WHERE j.id=$1 FOR UPDATE OF j NOWAIT FOR SHARE OF o NOWAIT"
    } else {
        "SELECT j.fence,j.status,j.round,j.plan_key,j.plan_version,j.line_id,j.target_version,j.snapshot,j.lease_until>clock_timestamp() lease_valid,o.actor_id,o.periodic FROM quality_jobs j JOIN quality_operations o ON o.id=j.operation_id WHERE j.id=$1"
    };
    let row = match sqlx::query(query)
        .bind(&claim.id)
        .fetch_optional(&mut *conn)
        .await
    {
        Ok(row) => row,
        Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("55P03") => {
            return Ok(false);
        }
        Err(error) => return Err(error.into()),
    };
    let Some(row) = row else {
        return Ok(false);
    };
    Ok(row.try_get::<i64, _>("fence")? == claim.fence
        && row.try_get::<&str, _>("status")? == "running"
        && row.try_get::<i32, _>("round")? == claim.round as i32
        && row.try_get::<&str, _>("plan_key")? == claim.key
        && row.try_get::<i64, _>("plan_version")? == claim.version
        && row.try_get::<&str, _>("line_id")? == claim.snapshot.binding.line_id
        && row.try_get::<Option<i64>, _>("target_version")?
            == Some(claim.snapshot.registration_version)
        && row.try_get::<Value, _>("snapshot")? == encode(&claim.snapshot)?
        && row.try_get::<i64, _>("actor_id")? == claim.actor
        && row.try_get::<bool, _>("periodic")? == claim.periodic
        && row.try_get::<Option<bool>, _>("lease_valid")? == Some(true))
}

async fn try_lock_plan(
    conn: &mut PgConnection,
    key: &str,
) -> Result<Option<(i64, PlanSpec)>, Error> {
    let row = match sqlx::query("SELECT p.current_version,v.spec FROM quality_plans p JOIN quality_plan_versions v ON v.plan_key=p.key AND v.version=p.current_version WHERE p.key=$1 FOR UPDATE OF p NOWAIT")
        .bind(key)
        .fetch_optional(&mut *conn)
        .await
    {
        Ok(row) => row,
        Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("55P03") => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    let Some(row) = row else {
        return Err(Error::NotFound);
    };
    Ok(Some((
        row.try_get("current_version")?,
        decode(row.try_get("spec")?)?,
    )))
}

async fn current_quote_is_live(
    conn: &mut PgConnection,
    snapshot: &TargetSnapshot,
) -> Result<bool, Error> {
    let row = sqlx::query(
        "SELECT q.rank_ready AND q.rank_multiplier IS NOT NULL
             AND q.currency='CNY' AND q.billing_unit='token_reference'
             AND q.checked_at<=clock_timestamp() AND q.valid_until>clock_timestamp() AS live
         FROM catalog_lines l JOIN catalog_quotes q ON q.id=l.current_quote_id
         WHERE l.id=$1 AND l.current_quote_id=$2 FOR SHARE OF q",
    )
    .bind(&snapshot.binding.line_id)
    .bind(&snapshot.quote_id)
    .fetch_optional(&mut *conn)
    .await?;
    match row {
        Some(row) => Ok(row.try_get("live")?),
        None => Ok(false),
    }
}

pub async fn run(jobs: QualityJobs, shutdown: impl Future<Output = ()>) {
    let Ok(executor) = QualityExecutor::new(8) else {
        return;
    };
    let executor = Arc::new(executor);
    let execution_jobs = jobs.clone();
    run_queue(
        jobs,
        move |claim| {
            let jobs = execution_jobs.clone();
            let executor = executor.clone();
            async move {
                let _ = jobs.execute(&claim, &executor, &Unconfigured).await;
            }
        },
        shutdown,
    )
    .await;
}

/// 只有宿主显式注入受保护登记、凭据服务和执行器才启用；标准 Worker main 不调用它。
#[cfg(feature = "trusted-model-test")]
pub async fn run_trusted<S, V>(
    scheduler: crate::credentials::background::TrustedScheduler<S, V>,
    shutdown: impl Future<Output = ()>,
) where
    S: api_manger_access::credentials::CredentialStore + 'static,
    V: api_manger_access::credentials::Validator + 'static,
{
    let jobs = scheduler.jobs.clone();
    let scheduler = Arc::new(scheduler);
    run_queue(
        jobs,
        move |claim| {
            let scheduler = scheduler.clone();
            async move {
                let _ = scheduler.execute_claim(&claim).await;
            }
        },
        shutdown,
    )
    .await;
}

async fn run_queue<F, Work>(jobs: QualityJobs, execute: F, shutdown: impl Future<Output = ()>)
where
    F: Fn(Claim) -> Work,
    Work: Future<Output = ()> + Send + 'static,
{
    drive(
        move |capacity| {
            let jobs = jobs.clone();
            async move {
                // 周期调度失败不吞掉本轮手动任务领取；公平游标与数据库并发限制仍在原 claim。
                let _ = jobs.schedule().await;
                if capacity {
                    jobs.claim().await.ok().flatten()
                } else {
                    None
                }
            }
        },
        execute,
        shutdown,
    )
    .await;
}

// 默认与受信路径共享任务计数、时钟、并发上限和退出回收，纯测试替换的只有队列 I/O。
async fn drive<T, P, Poll, F, Work>(poll: P, execute: F, shutdown: impl Future<Output = ()>)
where
    P: Fn(bool) -> Poll,
    Poll: Future<Output = Option<T>>,
    F: Fn(T) -> Work,
    Work: Future<Output = ()> + Send + 'static,
{
    let mut tasks = tokio::task::JoinSet::new();
    tokio::pin!(shutdown);
    let mut interval = tokio::time::interval(Duration::from_millis(250));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _=&mut shutdown=>break,
            _=tasks.join_next(),if !tasks.is_empty()=>{},
            _=interval.tick()=>{
                if let Some(claim) = poll(tasks.len() < 8).await {
                    tasks.spawn(execute(claim));
                }
            }
        }
    }
    // 中止未完成 HTTP；已提交意图仍保留，重启只恢复无发送意图的领取。
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}

/// 只把已实际发送且有终止 HTTP 观察的样本用于结清意图；不依赖汇总 passed。
fn proved_outcome(sample: &api_manger_quality::SampleEvidence) -> bool {
    sample.request_attempted
        && sample.http_status.is_some()
        && sample
            .request_started_at_ms
            .zip(sample.request_ended_at_ms)
            .is_some_and(|(start, end)| end >= start)
        && !matches!(
            sample.reason,
            Reason::Timeout
                | Reason::RequestError
                | Reason::UpstreamError
                | Reason::IncompleteResponse
                | Reason::ResponseTooLarge
        )
}

fn unaccounted(evidence: &RoundEvidence, intents: &[(String, i64)], fence: i64) -> bool {
    let samples: Vec<_> = evidence.checks.iter().flat_map(|c| &c.samples).collect();
    samples
        .iter()
        .any(|s| s.request_attempted && !proved_outcome(s))
        || intents.iter().any(|(key, intent_fence)| {
            let mut matching = samples.iter().filter(|s| s.sample_id == *key);
            *intent_fence != fence
                || matching.next().is_none_or(|s| !proved_outcome(s))
                || matching.next().is_some()
        })
}
#[cfg(test)]
mod reconciliation_tests {
    use super::*;
    use api_manger_quality::{Outcome, SampleEvidence};
    #[test]
    fn attempted_flag_alone_cannot_prove_a_durable_intent_outcome() {
        let mut s = SampleEvidence {
            sample_id: "Availability-1".into(),
            concurrency_wait_ms: 0,
            started_at_ms: 1,
            ended_at_ms: 2,
            latency_ms: None,
            request_attempted: false,
            request_started_at_ms: None,
            request_ended_at_ms: None,
            outcome: Outcome::Failed,
            reason: Reason::AuthorizationDenied,
            http_status: None,
            response_sha256: None,
            cached_tokens: None,
            prompt_tokens: None,
            score: None,
            output_performance: None,
            artifact: None,
        };
        assert!(!proved_outcome(&s));
        s.request_attempted = true;
        assert!(!proved_outcome(&s));
        s.request_started_at_ms = Some(1);
        s.request_ended_at_ms = Some(2);
        s.http_status = Some(401);
        s.reason = Reason::TokenRejected;
        assert!(proved_outcome(&s));
        let mut evidence = RoundEvidence {
            binding: ModelBinding {
                line_id: "line".into(),
                group_id: "group".into(),
                request_model: "alias".into(),
                expected_model: "model".into(),
                mapping_version: "v1".into(),
            },
            source: EvidenceSource::ProtocolFixture,
            executor_version: "fixture".into(),
            plan_key: "plan".into(),
            plan_version: "1".into(),
            round: 1,
            started_at_ms: 1,
            ended_at_ms: 2,
            duration_ms: 1,
            maximum_duration_ms: 5000,
            outcome: Outcome::Failed,
            requests_used: 1,
            qualifies_for_intake: false,
            checks: vec![api_manger_quality::CheckEvidence {
                kind: api_manger_quality::CheckKind::Availability,
                check_version: "1".into(),
                sample_bank_version: "fixed-v1".into(),
                required: true,
                outcome: Outcome::Failed,
                reason: Reason::TokenRejected,
                samples: vec![s.clone()],
                statistics: Default::default(),
            }],
        };
        let first = vec![("Availability-1".into(), 7)];
        assert!(!unaccounted(&evidence, &first, 7));
        assert!(unaccounted(&evidence, &first, 8));
        let both = vec![("Availability-1".into(), 7), ("Availability-2".into(), 7)];
        assert!(unaccounted(&evidence, &both, 7));
        let mut unconfirmed = s.clone();
        unconfirmed.sample_id = "Availability-2".into();
        unconfirmed.request_attempted = false;
        evidence.checks[0].samples.push(unconfirmed);
        assert!(unaccounted(&evidence, &both, 7));
        evidence.checks[0].samples[1].request_attempted = true;
        assert!(!unaccounted(&evidence, &both, 7));
        evidence.checks[0].samples.clear();
        assert!(!unaccounted(&evidence, &[], 7));
        for reason in [
            Reason::Timeout,
            Reason::RequestError,
            Reason::UpstreamError,
            Reason::IncompleteResponse,
            Reason::ResponseTooLarge,
        ] {
            s.reason = reason;
            assert!(!proved_outcome(&s));
        }
    }
}

#[cfg(test)]
mod scheduler_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn default_unconfigured_and_ready_shutdown_have_no_external_io() {
        let binding = ModelBinding {
            line_id: "line".into(),
            group_id: "group".into(),
            request_model: "alias".into(),
            expected_model: "canonical".into(),
            mapping_version: "1".into(),
        };
        assert!(matches!(
            Unconfigured.authorize(&binding).await,
            Err(Reason::CheckNotConfigured)
        ));
        drive(
            |_| std::future::poll_fn(|_| panic!("退出后不得读取队列")),
            |_: ()| async { panic!("退出后不得执行任务") },
            std::future::ready(()),
        )
        .await;
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .unwrap();
        pool.close().await;
        run(QualityJobs::worker(pool), std::future::ready(())).await;
    }

    struct OnDrop(Arc<AtomicUsize>);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn shared_loop_limits_active_work_and_drains_every_cancelled_task() {
        let started = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(tokio::sync::Notify::new());
        tokio::time::timeout(
            Duration::from_secs(5),
            drive(
                |capacity| {
                    if !capacity {
                        stop.notify_one();
                    }
                    std::future::ready(capacity.then_some(()))
                },
                |_| {
                    let started = started.clone();
                    let dropped = dropped.clone();
                    async move {
                        let _guard = OnDrop(dropped);
                        started.fetch_add(1, Ordering::SeqCst);
                        std::future::pending::<()>().await;
                    }
                },
                stop.notified(),
            ),
        )
        .await
        .unwrap();
        assert_eq!(started.load(Ordering::SeqCst), 8);
        assert_eq!(dropped.load(Ordering::SeqCst), 8);
    }

    #[tokio::test]
    async fn completed_work_releases_capacity_in_the_shared_loop() {
        let completed = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(tokio::sync::Notify::new());
        tokio::time::timeout(
            Duration::from_secs(5),
            drive(
                |capacity| {
                    assert!(capacity);
                    std::future::ready(Some(()))
                },
                |_| {
                    let completed = completed.clone();
                    let stop = stop.clone();
                    async move {
                        if completed.fetch_add(1, Ordering::SeqCst) == 8 {
                            stop.notify_one();
                        }
                    }
                },
                stop.notified(),
            ),
        )
        .await
        .unwrap();
        assert_eq!(completed.load(Ordering::SeqCst), 9);
    }
}
