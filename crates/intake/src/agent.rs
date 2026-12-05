//! 人工运营命令：仅消费已通过的本地规则任务，所有副作用留在一个原事务内。
use crate::{Error, Intake, approvals, domain::Job, home_read, postgres::*};
use api_manger_access::{Actor, Permission, Role, authorization::RequestIdentity};
use api_manger_catalog::Catalog;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};

const MAX_REVISION: i64 = 9_007_199_254_740_991;

#[derive(Debug, PartialEq, Eq)]
pub enum AgentError {
    Unauthenticated,
    Forbidden,
    Invalid,
    Changed,
    Expired,
    Unavailable,
}
impl From<Error> for AgentError {
    fn from(value: Error) -> Self {
        match value {
            Error::Unauthenticated => Self::Unauthenticated,
            Error::Forbidden | Error::NotFound => Self::Forbidden,
            Error::Invalid => Self::Invalid,
            Error::Conflict => Self::Changed,
            Error::Unavailable => Self::Unavailable,
        }
    }
}
impl From<api_manger_access::Error> for AgentError {
    fn from(value: api_manger_access::Error) -> Self {
        Error::from(value).into()
    }
}
impl From<sqlx::Error> for AgentError {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}
impl From<api_manger_catalog::Error> for AgentError {
    fn from(value: api_manger_catalog::Error) -> Self {
        Error::from(value).into()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobRef {
    pub job_id: String,
    pub rule_id: String,
    pub rule_version: i64,
    pub plan_version: i64,
    pub instance_id: i64,
    pub line_id: String,
    pub model_key: String,
    pub target_instance: String,
    pub target_group: String,
    pub confirmed_tags: Vec<String>,
    pub simulated: bool,
}
#[derive(Debug, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub truncated: bool,
}
#[derive(Debug, Serialize)]
pub struct RunEvent {
    pub kind: String,
    pub at: DateTime<Utc>,
}
#[derive(Debug, Serialize)]
pub struct Run {
    pub id: String,
    pub revision: i64,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub job: JobRef,
    pub events: Vec<RunEvent>,
    pub approval_version: Option<i64>,
    pub binding_status: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct AgentSetting {
    pub instance_id: i64,
    pub instance_label: String,
    pub enabled: bool,
    pub preview_ttl_minutes: i32,
    pub revision: i64,
    pub can_manage: bool,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewCommand {
    pub job_id: String,
}
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Submit,
    Approve,
    Reject,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    pub action: Action,
    pub expected_revision: i64,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingCommand {
    pub enabled: bool,
    pub preview_ttl_minutes: i32,
    pub expected_revision: i64,
}
impl SettingCommand {
    pub fn validate(&self) -> Result<(), AgentError> {
        if matches!(self.preview_ttl_minutes, 15 | 30 | 60)
            && (0..MAX_REVISION).contains(&self.expected_revision)
        {
            Ok(())
        } else {
            Err(AgentError::Invalid)
        }
    }
}
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:/".contains(&c))
}
fn valid_target_name(value: &str) -> bool {
    api_manger_catalog::domain::valid_name(value)
        && value.len() <= 256
        && !value.chars().any(char::is_control)
}
fn administrator(actor: &Actor) -> Result<(), AgentError> {
    if actor.role == Role::Administrator {
        Ok(())
    } else {
        Err(AgentError::Forbidden)
    }
}
fn next_status(
    status: &str,
    action: Action,
    revision: i64,
    expected: i64,
    expires: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<&'static str, AgentError> {
    if !(1..MAX_REVISION).contains(&expected) {
        return Err(AgentError::Invalid);
    }
    if revision != expected {
        return Err(AgentError::Changed);
    }
    if action != Action::Reject && now >= expires {
        return Err(AgentError::Expired);
    }
    match (status, action) {
        ("previewed", Action::Submit) => Ok("awaiting_approval"),
        ("awaiting_approval", Action::Approve) => Ok("queued"),
        ("awaiting_approval", Action::Reject) => Ok("rejected"),
        _ => Err(AgentError::Changed),
    }
}
async fn clock(conn: &mut PgConnection) -> Result<DateTime<Utc>, AgentError> {
    Ok(sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(conn)
        .await?)
}
async fn permitted(
    identity: &RequestIdentity,
    conn: &mut PgConnection,
    instance: i64,
    permission: Permission,
) -> Result<(), AgentError> {
    // instances 不刷新活动；拒绝及只读路径始终没有会话写入。
    if identity
        .instances(conn, permission)
        .await?
        .contains(&instance)
    {
        Ok(())
    } else {
        Err(AgentError::Forbidden)
    }
}
async fn bounded_rules(conn: &mut PgConnection) -> Result<(), AgentError> {
    let rows: Vec<i32> = sqlx::query_scalar("SELECT octet_length(v.spec::text) FROM intake_rules r JOIN intake_rule_versions v ON v.rule_id=r.id AND v.version=r.current_version ORDER BY r.id LIMIT 129").fetch_all(conn).await?;
    if rows.len() > 128 || rows.iter().map(|n| i64::from(*n)).sum::<i64>() > 1_048_576 {
        Err(AgentError::Unavailable)
    } else {
        Ok(())
    }
}
async fn head(conn: &mut PgConnection, job: &str, create: bool) -> Result<(), AgentError> {
    if create {
        sqlx::query("INSERT INTO intake_approval_heads(job_id) VALUES($1) ON CONFLICT DO NOTHING")
            .bind(job)
            .execute(&mut *conn)
            .await?;
    }
    let version: Option<i64> = sqlx::query_scalar(
        "SELECT current_version FROM intake_approval_heads WHERE job_id=$1 FOR UPDATE",
    )
    .bind(job)
    .fetch_optional(conn)
    .await?;
    if version.is_some_and(|v| v != 0) {
        Err(AgentError::Changed)
    } else {
        Ok(())
    }
}
/// 校对物理行、原版本定义和完整审批事实，不能只信 payload 的任务 ID。
async fn snapshot(
    conn: &mut PgConnection,
    job: &Job,
    instance: i64,
) -> Result<(Value, JobRef), AgentError> {
    let row = sqlx::query("SELECT j.id,j.rule_id,j.rule_version,j.line_id,j.site_id,j.status,v.spec FROM intake_jobs j JOIN intake_rule_versions v ON v.rule_id=j.rule_id AND v.version=j.rule_version WHERE j.id=$1 FOR SHARE OF j,v").bind(&job.id).fetch_optional(&mut *conn).await?.ok_or(AgentError::Changed)?;
    let rule = job.rule_snapshot.as_ref().ok_or(AgentError::Changed)?;
    if row.get::<String, _>("id") != job.id
        || row.get::<String, _>("rule_id") != rule.id
        || row.get::<i64, _>("rule_version") != rule.version
        || job.rule_id.as_deref() != Some(&rule.id)
        || job.rule_version != Some(rule.version)
        || row.get::<String, _>("line_id") != job.candidate.line_id
        || row.get::<String, _>("site_id") != job.candidate.site_id
        || row.get::<String, _>("status") != "passed_pending_confirmation"
        || row.get::<Value, _>("spec") != encode(&rule.spec)?
    {
        return Err(AgentError::Changed);
    }
    bounded_rules(conn).await?;
    let (request, target) = approvals::facts(conn, job, instance).await?;
    request.validate().map_err(|_| AgentError::Changed)?;
    let candidate = Catalog::intake_candidate_on(conn, &job.candidate.line_id)
        .await?
        .ok_or(AgentError::Changed)?;
    candidate
        .quote
        .validate(clock(conn).await?)
        .map_err(|_| AgentError::Changed)?;
    // 包含完整试测证据、价格、目录业务版本、目标版本和冲突规则全集版本。
    // 此结构仅来自内部目录与原审批事实，不包括任何密钥或会话。
    let rules = rules_on(conn).await?;
    let qualification = json!({
        "job_id":job.id,"source":job.source,"rule_id":job.rule_id,"rule_version":job.rule_version,
        "rule_snapshot":job.rule_snapshot,"plan":job.plan,"status":job.status,"simulated":job.simulated,
        "max_multiplier":job.max_multiplier,"effective_multiplier":job.effective_multiplier,
        "completed_rounds":job.completed_rounds,"reasons":job.reasons,"conflicts":job.conflicts,
        "evidence":job.evidence.iter().map(|e|json!({"round":e.round,"check":e.check,"status":e.status,"simulated":e.simulated,"executor":e.executor,"plan_version":e.plan_version,"recorded_at":e.recorded_at})).collect::<Vec<_>>()
    });
    let candidate_facts = json!({
        "line_id":candidate.line_id,"site_id":candidate.site_id,"group_id":candidate.group_id,
        "model_key":candidate.model_key,"collected":candidate.collected,"review_required":candidate.review_required,
        "authorization_state":candidate.authorization_state,"group_listed":candidate.group_listed,"listed":candidate.listed,
        "site_version":candidate.site_version,"group_version":candidate.group_version,"line_version":candidate.line_version,
        "quote_id":candidate.quote_id,"quote":candidate.quote,"confirmed_tags":candidate.confirmed_tags,
        "suggested_tags":candidate.suggested_tags,"suggestion_evidence_ids":candidate.suggestion_evidence_ids
    });
    let facts = json!({"qualification":qualification,"candidate":candidate_facts,"request":request,"target_version":target,"rules":rules,"approval_version":0});
    let reference = JobRef {
        job_id: job.id.clone(),
        rule_id: rule.id.clone(),
        rule_version: rule.version,
        plan_version: job.plan.version,
        instance_id: instance,
        line_id: job.candidate.line_id.clone(),
        model_key: job.candidate.model_key.clone(),
        target_instance: request.key.downstream_instance.clone(),
        target_group: request.key.target_group.clone(),
        confirmed_tags: request.confirmed_tags.clone(),
        simulated: true,
    };
    if reference.rule_version < 1
        || reference.rule_version > MAX_REVISION
        || !(1..=MAX_REVISION).contains(&reference.plan_version)
        || !(1..=MAX_REVISION).contains(&instance)
        || reference.confirmed_tags.len() > 64
        || reference.confirmed_tags.iter().any(|t| !valid_id(t))
        || !valid_target_name(&reference.target_instance)
        || !valid_target_name(&reference.target_group)
        || [
            &reference.job_id,
            &reference.rule_id,
            &reference.line_id,
            &reference.model_key,
        ]
        .iter()
        .any(|id| !valid_id(id))
    {
        return Err(AgentError::Changed);
    }
    if encode(&facts)?.to_string().len() > 262144 || encode(&reference)?.to_string().len() > 32768 {
        return Err(AgentError::Unavailable);
    }
    Ok((facts, reference))
}
async fn setting_on(
    conn: &mut PgConnection,
    instance: i64,
    manage: bool,
) -> Result<AgentSetting, AgentError> {
    // 默认值缺少设置行；共享锁也要与修改默认值对应的独占锁串行化。
    sqlx::query("SELECT pg_advisory_xact_lock_shared(30004,hashint8($1))")
        .bind(instance)
        .execute(&mut *conn)
        .await?;
    let row = sqlx::query("SELECT i.display_name,s.enabled,s.preview_ttl_minutes,s.revision FROM access_instances i LEFT JOIN ops_agent_settings s ON s.instance_id=i.id WHERE i.id=$1 AND i.enabled").bind(instance).fetch_optional(&mut *conn).await?.ok_or(AgentError::Forbidden)?;
    let label: String = row.try_get("display_name")?;
    if label.len() > 256 {
        return Err(AgentError::Unavailable);
    }
    Ok(AgentSetting {
        instance_id: instance,
        instance_label: label,
        enabled: row.try_get::<Option<bool>, _>("enabled")?.unwrap_or(false),
        preview_ttl_minutes: row
            .try_get::<Option<i32>, _>("preview_ttl_minutes")?
            .unwrap_or(15),
        revision: row.try_get::<Option<i64>, _>("revision")?.unwrap_or(0),
        can_manage: manage,
    })
}
async fn event(
    conn: &mut PgConnection,
    id: &str,
    kind: &str,
    at: DateTime<Utc>,
) -> Result<(), AgentError> {
    sqlx::query("INSERT INTO ops_agent_run_events(run_id,kind,at) VALUES($1,$2,$3)")
        .bind(id)
        .bind(kind)
        .bind(at)
        .execute(conn)
        .await?;
    Ok(())
}
async fn view(conn: &mut PgConnection, id: &str, instances: &[i64]) -> Result<Run, AgentError> {
    let row = sqlx::query("SELECT r.*,t.status AS binding_status FROM ops_agent_runs r LEFT JOIN intake_binding_tasks t ON t.job_id=r.job_id AND t.approval_version=r.approval_version WHERE r.id=$1 AND r.instance_id=ANY($2)").bind(id).bind(instances).fetch_optional(&mut *conn).await?.ok_or(AgentError::Forbidden)?;
    let events = sqlx::query("SELECT kind,at FROM ops_agent_run_events WHERE run_id=$1 ORDER BY at,CASE kind WHEN 'matched' THEN 0 WHEN 'tags_checked' THEN 1 WHEN 'group_proposed' THEN 2 WHEN 'submitted' THEN 3 ELSE 4 END LIMIT 6").bind(id).fetch_all(&mut *conn).await?.into_iter().map(|r| Ok(RunEvent {kind:r.try_get("kind")?,at:r.try_get("at")?})).collect::<Result<Vec<_>,sqlx::Error>>()?;
    let mut status: String = row.try_get("status")?;
    let expires: DateTime<Utc> = row.try_get("expires_at")?;
    if matches!(status.as_str(), "previewed" | "awaiting_approval") && clock(conn).await? >= expires
    {
        status = "expired".into();
    }
    Ok(Run {
        id: id.into(),
        revision: row.try_get("revision")?,
        status,
        created_at: row.try_get("created_at")?,
        expires_at: expires,
        job: decode(row.try_get("job_ref")?)?,
        events,
        approval_version: row.try_get("approval_version")?,
        binding_status: row.try_get("binding_status")?,
    })
}

impl Intake {
    pub async fn agent_candidates(&self) -> Result<Page<JobRef>, AgentError> {
        let identity = self.identity.as_ref().ok_or(AgentError::Unauthenticated)?;
        let mut tx = self.transaction(true).await?;
        administrator(&identity.lock(&mut tx).await?)?;
        let readable = identity.instances(&mut tx, Permission::Read).await?;
        let now = clock(&mut tx).await?;
        let mut pending = home_read::pending_on(&mut tx, identity, now).await?;
        if pending.state == "unavailable" {
            return Err(AgentError::Unavailable);
        }
        if pending.state == "forbidden" {
            return Err(AgentError::Forbidden);
        }
        let mut items = vec![];
        let mut truncated = pending.truncated;
        // 先按首页资格读取；设置锁排在全部旧业务锁之后。
        let mut candidates = vec![];
        pending.recheck_decisions_on(&mut tx).await?;
        for item in pending.items {
            if !readable.contains(&item.instance_id) {
                continue;
            }
            let job = approvals::load_job(&mut tx, &item.job_id).await?;
            let (_, reference) = snapshot(&mut tx, &job, item.instance_id).await?;
            candidates.push(reference);
        }
        let mut ordered_instances = readable;
        ordered_instances.sort_unstable();
        ordered_instances.dedup();
        for instance in ordered_instances {
            let enabled = setting_on(&mut tx, instance, false).await?.enabled;
            if enabled {
                let mut selected = vec![];
                for reference in &candidates {
                    if reference.instance_id == instance {
                        selected.push(reference.clone());
                    }
                }
                for reference in selected {
                    if items.len() == 20 {
                        truncated = true;
                        break;
                    }
                    items.push(reference);
                }
            }
            if truncated {
                break;
            }
        }
        identity.lock(&mut tx).await?;
        tx.commit().await?;
        Ok(Page { items, truncated })
    }
    pub async fn agent_preview(&self, input: PreviewCommand) -> Result<Run, AgentError> {
        if !valid_id(&input.job_id) {
            return Err(AgentError::Invalid);
        }
        let identity = self.identity.as_ref().ok_or(AgentError::Unauthenticated)?;
        let mut tx = self.transaction(true).await?;
        let actor = identity.lock(&mut tx).await?;
        administrator(&actor)?;
        let readable = identity.instances(&mut tx, Permission::Read).await?;
        let approvable = identity.instances(&mut tx, Permission::ApproveBind).await?;
        lock_rules(&mut tx, false).await?;
        let job = approvals::load_job(&mut tx, &input.job_id).await?;
        let instance = approvals::scope(&mut tx, &job).await?;
        if !readable.contains(&instance) || !approvable.contains(&instance) {
            return Err(AgentError::Forbidden);
        }
        head(&mut tx, &job.id, false).await?;
        let (facts, reference) = snapshot(&mut tx, &job, instance).await?;
        let setting = setting_on(&mut tx, instance, false).await?;
        if !setting.enabled {
            return Err(AgentError::Forbidden);
        }
        let now = clock(&mut tx).await?;
        let expires = now + chrono::Duration::minutes(i64::from(setting.preview_ttl_minutes));
        let id:String=sqlx::query_scalar("INSERT INTO ops_agent_runs(job_id,instance_id,created_at,expires_at,setting_revision,requester_id,job_ref,facts_snapshot) VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id").bind(&job.id).bind(instance).bind(now).bind(expires).bind(setting.revision).bind(actor.id).bind(encode(&reference)?).bind(facts).fetch_one(&mut *tx).await?;
        for kind in ["matched", "tags_checked", "group_proposed"] {
            event(&mut tx, &id, kind, now).await?;
        }
        let result = view(&mut tx, &id, &[instance]).await?;
        identity.lock(&mut tx).await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn agent_runs(&self) -> Result<Page<Run>, AgentError> {
        let identity = self.identity.as_ref().ok_or(AgentError::Unauthenticated)?;
        let mut tx = self.transaction(true).await?;
        let instances = identity.instances(&mut tx, Permission::Read).await?;
        let ids:Vec<String>=sqlx::query_scalar("SELECT id FROM ops_agent_runs WHERE instance_id=ANY($1) ORDER BY created_at DESC,id DESC LIMIT 31").bind(&instances).fetch_all(&mut *tx).await?;
        let truncated = ids.len() > 30;
        let mut items = vec![];
        for id in ids.into_iter().take(30) {
            items.push(view(&mut tx, &id, &instances).await?);
        }
        identity.lock(&mut tx).await?;
        tx.commit().await?;
        Ok(Page { items, truncated })
    }
    pub async fn agent_transition(&self, id: &str, input: Transition) -> Result<Run, AgentError> {
        if !valid_id(id) || !(1..MAX_REVISION).contains(&input.expected_revision) {
            return Err(AgentError::Invalid);
        }
        let identity = self.identity.as_ref().ok_or(AgentError::Unauthenticated)?;
        let mut tx = self.transaction(true).await?;
        let actor = identity.lock(&mut tx).await?;
        administrator(&actor)?;
        let readable = identity.instances(&mut tx, Permission::Read).await?;
        let approvable = identity.instances(&mut tx, Permission::ApproveBind).await?;
        // 只以当前授权范围解析 run，不先锁新表再回头锁旧业务对象。
        let (job_id,instance):(String,i64)=sqlx::query_as("SELECT job_id,instance_id FROM ops_agent_runs WHERE id=$1 AND instance_id=ANY($2) AND instance_id=ANY($3)").bind(id).bind(&readable).bind(&approvable).fetch_optional(&mut *tx).await?.ok_or(AgentError::Forbidden)?;
        lock_rules(&mut tx, false).await?;
        let job = approvals::load_job(&mut tx, &job_id).await?;
        if approvals::scope(&mut tx, &job).await? != instance {
            return Err(AgentError::Changed);
        }
        head(&mut tx, &job_id, input.action == Action::Approve).await?;
        let (facts, _) = snapshot(&mut tx, &job, instance).await?;
        let setting = setting_on(&mut tx, instance, false).await?;
        let row=sqlx::query("SELECT revision,status,expires_at,setting_revision,facts_snapshot FROM ops_agent_runs WHERE id=$1 AND job_id=$2 AND instance_id=$3 FOR UPDATE").bind(id).bind(&job_id).bind(instance).fetch_optional(&mut *tx).await?.ok_or(AgentError::Forbidden)?;
        let expires: DateTime<Utc> = row.try_get("expires_at")?;
        let now = clock(&mut tx).await?;
        let status = next_status(
            row.get("status"),
            input.action,
            row.try_get("revision")?,
            input.expected_revision,
            expires,
            now,
        )?;
        if !setting.enabled
            || row.get::<i64, _>("setting_revision") != setting.revision
            || row.get::<Value, _>("facts_snapshot") != facts
        {
            return Err(AgentError::Changed);
        }
        let approval = if input.action == Action::Approve {
            let request = facts.get("request").cloned().ok_or(AgentError::Changed)?;
            let target = facts
                .get("target_version")
                .and_then(Value::as_i64)
                .ok_or(AgentError::Changed)?;
            approvals::persist_decision(
                &mut tx,
                &job,
                1,
                instance,
                &actor,
                approvals::Decision::Approve,
                Some((request, target)),
            )
            .await?;
            Some(1_i64)
        } else {
            None
        };
        sqlx::query("UPDATE ops_agent_runs SET status=$2,revision=revision+1,approval_version=$3,submitted_by=CASE WHEN $4='submitted' THEN $5 ELSE submitted_by END,decided_by=CASE WHEN $4 IN ('approved','rejected') THEN $5 ELSE decided_by END WHERE id=$1").bind(id).bind(status).bind(approval).bind(match input.action {Action::Submit=>"submitted",Action::Approve=>"approved",Action::Reject=>"rejected"}).bind(actor.id).execute(&mut *tx).await?;
        event(
            &mut tx,
            id,
            match input.action {
                Action::Submit => "submitted",
                Action::Approve => "approved",
                Action::Reject => "rejected",
            },
            now,
        )
        .await?;
        let result = view(&mut tx, id, &[instance]).await?;
        // 所有领域与 run 审计已写入后才复核；失败由事务析构整笔回滚。
        // 首次批准时审批头已变为 1，快照比较仍以原始预览的 0 版本为基准。
        let final_actor = identity.lock(&mut tx).await?;
        administrator(&final_actor)?;
        if final_actor.id != actor.id {
            return Err(AgentError::Forbidden);
        }
        permitted(identity, &mut tx, instance, Permission::Read).await?;
        permitted(identity, &mut tx, instance, Permission::ApproveBind).await?;
        if snapshot(&mut tx, &job, instance).await?.0 != facts {
            return Err(AgentError::Changed);
        }
        let final_setting = setting_on(&mut tx, instance, false).await?;
        if !final_setting.enabled || final_setting.revision != setting.revision {
            return Err(AgentError::Changed);
        }
        if input.action != Action::Reject && clock(&mut tx).await? >= expires {
            return Err(AgentError::Expired);
        }
        if input.action == Action::Approve {
            identity.activity(&mut tx).await?;
        }
        tx.commit().await?;
        Ok(result)
    }
    pub async fn agent_settings(&self) -> Result<Page<AgentSetting>, AgentError> {
        let identity = self.identity.as_ref().ok_or(AgentError::Unauthenticated)?;
        let mut tx = self.transaction(true).await?;
        let actor = identity.lock(&mut tx).await?;
        let instances = identity.instances(&mut tx, Permission::Read).await?;
        let configured = if actor.role == Role::Administrator {
            identity.instances(&mut tx, Permission::Configure).await?
        } else {
            vec![]
        };
        let approved = if actor.role == Role::Administrator {
            identity.instances(&mut tx, Permission::ApproveBind).await?
        } else {
            vec![]
        };
        let truncated = instances.len() > 30;
        let mut items = vec![];
        for instance in instances.into_iter().take(30) {
            items.push(
                setting_on(
                    &mut tx,
                    instance,
                    configured.contains(&instance) && approved.contains(&instance),
                )
                .await?,
            );
        }
        identity.lock(&mut tx).await?;
        tx.commit().await?;
        Ok(Page { items, truncated })
    }
    pub async fn agent_update_setting(
        &self,
        instance: i64,
        input: SettingCommand,
    ) -> Result<AgentSetting, AgentError> {
        input.validate()?;
        if !(1..=MAX_REVISION).contains(&instance) {
            return Err(AgentError::Invalid);
        }
        let identity = self.identity.as_ref().ok_or(AgentError::Unauthenticated)?;
        let mut tx = self.transaction(true).await?;
        let actor = identity.lock(&mut tx).await?;
        administrator(&actor)?;
        // 对默认缺行也串行化；仅设置命令使用此锁，命令依赖持有到提交的设置行锁。
        sqlx::query("SELECT pg_advisory_xact_lock(30004,hashint8($1))")
            .bind(instance)
            .execute(&mut *tx)
            .await?;
        for permission in [
            Permission::Read,
            Permission::Configure,
            Permission::ApproveBind,
        ] {
            permitted(identity, &mut tx, instance, permission).await?;
        }
        let old = setting_on(&mut tx, instance, true).await?;
        if old.revision != input.expected_revision {
            return Err(AgentError::Changed);
        }
        sqlx::query("INSERT INTO ops_agent_settings(instance_id,enabled,preview_ttl_minutes,revision,updated_by) VALUES($1,$2,$3,$4,$5) ON CONFLICT(instance_id) DO UPDATE SET enabled=EXCLUDED.enabled,preview_ttl_minutes=EXCLUDED.preview_ttl_minutes,revision=EXCLUDED.revision,updated_by=EXCLUDED.updated_by,updated_at=clock_timestamp()").bind(instance).bind(input.enabled).bind(input.preview_ttl_minutes).bind(old.revision+1).bind(actor.id).execute(&mut *tx).await?;
        let result = setting_on(&mut tx, instance, true).await?;
        let final_actor = identity.lock(&mut tx).await?;
        administrator(&final_actor)?;
        for permission in [
            Permission::Read,
            Permission::Configure,
            Permission::ApproveBind,
        ] {
            permitted(identity, &mut tx, instance, permission).await?;
        }
        identity.activity(&mut tx).await?;
        tx.commit().await?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transition_is_one_shot_versioned_and_original_deadline_is_strict() {
        let now = Utc::now();
        let expires = now + chrono::Duration::minutes(15);
        assert_eq!(
            next_status("previewed", Action::Approve, 1, 1, expires, now),
            Err(AgentError::Changed)
        );
        assert_eq!(
            next_status("previewed", Action::Submit, 1, 1, expires, now),
            Ok("awaiting_approval")
        );
        assert_eq!(
            next_status("awaiting_approval", Action::Approve, 2, 2, expires, now),
            Ok("queued")
        );
        for state in ["queued", "rejected"] {
            assert_eq!(
                next_status(state, Action::Approve, 3, 3, expires, now),
                Err(AgentError::Changed)
            );
        }
        for action in [Action::Submit, Action::Approve] {
            assert_eq!(
                next_status("awaiting_approval", action, 2, 2, now, now),
                Err(AgentError::Expired)
            );
        }
        assert_eq!(
            next_status("awaiting_approval", Action::Approve, 2, 1, expires, now),
            Err(AgentError::Changed)
        );
        assert_eq!(
            next_status("awaiting_approval", Action::Reject, 2, 2, expires, now),
            Ok("rejected")
        );
    }
    #[test]
    fn settings_are_strict_and_agents_cannot_approve() {
        for role in [
            Role::Reader,
            Role::Configurator,
            Role::Approver,
            Role::Agent,
        ] {
            assert_eq!(
                administrator(&Actor {
                    id: 1,
                    login: "fixture".into(),
                    role
                }),
                Err(AgentError::Forbidden)
            );
        }
        for ttl in [0, 14, 16, 31, 61] {
            assert_eq!(
                SettingCommand {
                    enabled: true,
                    preview_ttl_minutes: ttl,
                    expected_revision: 0
                }
                .validate(),
                Err(AgentError::Invalid)
            );
        }
        for ttl in [15, 30, 60] {
            assert!(
                SettingCommand {
                    enabled: false,
                    preview_ttl_minutes: ttl,
                    expected_revision: 0
                }
                .validate()
                .is_ok()
            );
        }
        assert!(
            serde_json::from_str::<SettingCommand>(
                r#"{"enabled":true,"preview_ttl_minutes":15,"expected_revision":0,"scope":"all"}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<PreviewCommand>(r#"{"job_id":"job","selector":"consultation"}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<Transition>(r#"{"action":"execute","expected_revision":1}"#)
                .is_err()
        );
        assert!(!valid_id(""));
        assert!(!valid_id(&"x".repeat(201)));
        assert!(valid_id("simulation/pass"));
        assert!(valid_target_name("优享 Pro"));
        assert!(!valid_target_name(" "));
        assert!(!valid_target_name("优享\nPro"));
        assert!(!valid_target_name(&"线".repeat(86)));
    }
}
