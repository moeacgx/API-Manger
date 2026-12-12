//! 运营首页待复核读取；复用审批事实校验，不建立审批头、不写审计或会话活动。
use crate::{Error, approvals, domain::Job, postgres::lock_rules};
use api_manger_access::{Permission, authorization::RequestIdentity};
use api_manger_catalog::Catalog;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgConnection, Row};

#[derive(Serialize)]
pub struct ReadyJob {
    pub job_id: String,
    pub rule_id: String,
    pub rule_version: i64,
    pub instance_id: i64,
    pub line_id: String,
    pub state: &'static str,
    pub provenance: &'static str,
}
#[derive(Serialize)]
pub struct Pending {
    pub state: &'static str,
    pub items: Vec<ReadyJob>,
    pub scanned: usize,
    pub truncated: bool,
    pub omitted: usize,
    pub reason: Option<&'static str>,
}

pub async fn pending_on(
    conn: &mut PgConnection,
    identity: &RequestIdentity,
    as_of: DateTime<Utc>,
) -> Result<Pending, Error> {
    let mut result = Pending {
        state: "ready_to_review",
        items: vec![],
        scanned: 0,
        truncated: false,
        omitted: 0,
        reason: None,
    };
    let actor = identity.lock(conn).await?;
    if !actor.role.allows(Permission::ApproveBind) {
        result.state = "forbidden";
        return Ok(result);
    }
    // instances 只加锁；instance(ApproveBind) 会刷新活动时间，因此此处不能调用它。
    let instances = identity.instances(conn, Permission::ApproveBind).await?;
    if instances.is_empty() {
        result.state = "forbidden";
        return Ok(result);
    }
    lock_rules(conn, false).await?;
    // 现有 facts 会读取冲突规则全集；先在相同规则栅栏下限定行数和字节。
    let rules = sqlx::query("SELECT octet_length(v.spec::text) AS bytes FROM intake_rules r JOIN intake_rule_versions v ON v.rule_id=r.id AND v.version=r.current_version ORDER BY r.id LIMIT 129")
        .fetch_all(&mut *conn).await?;
    let bytes: i64 = rules.iter().map(|r| r.get::<i32, _>("bytes") as i64).sum();
    if rules.len() > 128 || bytes > 1_048_576 {
        result.state = "unavailable";
        result.reason = Some("preflight_rule_scope_exceeds_bound");
        return Ok(result);
    }
    let rows = sqlx::query("SELECT j.id,j.rule_id,j.rule_version,j.line_id,j.site_id,j.status,CASE WHEN octet_length(j.payload::text)<=65536 THEN j.payload END AS payload,s.instance_id,CASE WHEN octet_length(v.spec::text)<=65536 THEN v.spec END AS spec FROM intake_jobs j JOIN intake_rule_scopes s ON s.rule_id=j.rule_id AND s.rule_version=j.rule_version JOIN intake_rule_versions v ON v.rule_id=j.rule_id AND v.version=j.rule_version WHERE j.source='rule' AND j.status='passed_pending_confirmation' AND s.instance_id=ANY($1) AND NOT EXISTS(SELECT 1 FROM intake_approval_heads h WHERE h.job_id=j.id AND h.current_version>0) ORDER BY j.id COLLATE \"C\" LIMIT 51 FOR SHARE OF j,s,v")
        .bind(&instances).fetch_all(&mut *conn).await?;
    result.truncated = rows.len() > 50;
    for row in rows.into_iter().take(50) {
        result.scanned += 1;
        let payload: Option<serde_json::Value> = row.try_get("payload")?;
        let job = payload.and_then(|v| serde_json::from_value::<Job>(v).ok());
        let Some(job) = job else {
            result.omitted += 1;
            continue;
        };
        let rule_id: String = row.try_get("rule_id")?;
        let rule_version: i64 = row.try_get("rule_version")?;
        let instance: i64 = row.try_get("instance_id")?;
        let snapshot_matches = job.rule_snapshot.as_ref().is_some_and(|r| {
            serde_json::to_value(&r.spec).ok().as_ref()
                == row.get::<Option<serde_json::Value>, _>("spec").as_ref()
        });
        if job.id != row.get::<String, _>("id")
            || job.rule_id.as_deref() != Some(&rule_id)
            || job.rule_version != Some(rule_version)
            || job.candidate.line_id != row.get::<String, _>("line_id")
            || job.candidate.site_id != row.get::<String, _>("site_id")
            || !snapshot_matches
            || !approvals::passed_rule_job(&job)
        {
            result.omitted += 1;
            continue;
        }
        // 沿用审批的目标→目录锁序，不能先锁目录再读取目标。
        let request = match approvals::facts(conn, &job, instance).await {
            Ok((request, _)) => request,
            Err(Error::Conflict | Error::Forbidden | Error::Invalid | Error::NotFound) => {
                result.omitted += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        // facts 仅构造请求；待复核列表还须执行审批的绑定契约校验。
        let candidate = Catalog::intake_candidate_on(conn, &job.candidate.line_id).await?;
        if request.validate().is_err()
            || candidate
                .as_ref()
                .is_none_or(|c| c.quote.validate(as_of).is_err())
        {
            result.omitted += 1;
            continue;
        }
        result.items.push(ReadyJob {
            job_id: job.id,
            rule_id,
            rule_version,
            instance_id: instance,
            line_id: job.candidate.line_id,
            state: "ready_to_review",
            provenance: "simulated_rule_preflight",
        });
    }
    if result.omitted > 0 {
        result.reason = Some("stale_ineligible_or_unresolved_omitted");
    }
    Ok(result)
}

impl Pending {
    /// 组合读取结束时复核已授权的有界候选，不锁或补建审批头。
    /// 此条 READ COMMITTED 语句开始前已提交的决定被剔除；不承诺之后没有决定。
    pub async fn recheck_decisions_on(&mut self, conn: &mut PgConnection) -> Result<(), Error> {
        if self.items.len() > 50 {
            return Err(Error::Invalid);
        }
        if self.items.is_empty() {
            return Ok(());
        }
        let ids: Vec<&str> = self.items.iter().map(|item| item.job_id.as_str()).collect();
        let decided: Vec<String> = sqlx::query_scalar(
            "SELECT job_id FROM intake_approval_heads WHERE job_id=ANY($1) AND current_version>0",
        )
        .bind(&ids)
        .fetch_all(conn)
        .await?;
        let before = self.items.len();
        self.items.retain(|item| !decided.contains(&item.job_id));
        self.omitted += before - self.items.len();
        if self.omitted > 0 {
            self.reason = Some("stale_ineligible_or_unresolved_omitted");
        }
        Ok(())
    }
}
