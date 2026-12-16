//! 审批只接受任务、预期审批版本和决定；全部写入事实来自服务端。
use crate::{Error, Intake, domain::*, postgres::*};
use api_manger_access::Permission;
use api_manger_catalog::{Catalog, domain::IntakeCandidate};
use api_manger_downstream::domain::{BindingKey, BindingRequest, ExistingOwner};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Approve,
    Reject,
}
impl Decision {
    fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
        }
    }
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalCommand {
    pub expected_version: i64,
    pub decision: Decision,
}

#[derive(Debug, Serialize)]
pub struct ApprovalView {
    pub job_id: String,
    pub version: i64,
    pub decision: Option<String>,
    pub simulated: bool,
    pub task: Option<Value>,
    pub audit: Vec<Value>,
    pub binding_audit: Vec<Value>,
}

/// 包括所有轮次与检查，不允许只改任务终态跳过失败证据。
pub fn passed_rule_job(job: &Job) -> bool {
    job.source == "rule"
        && job.simulated
        && job.status == Status::PassedPendingConfirmation
        && job.rule_snapshot.is_some()
        && job.plan.validate().is_ok()
        && job.completed_rounds == job.plan.rounds
        && job.reasons.is_empty()
        && job.conflicts.is_empty()
        && job.evidence.len() == usize::from(job.plan.rounds) * job.plan.checks.len()
        && (1..=job.plan.rounds).all(|round| {
            job.plan.checks.iter().all(|check| {
                job.evidence
                    .iter()
                    .filter(|e| {
                        e.round == round
                            && e.check == *check
                            && e.simulated
                            && e.status == Status::PassedPendingConfirmation
                            && e.executor == job.plan.executor
                            && e.plan_version == job.plan.version
                    })
                    .count()
                    == 1
            })
        })
}

pub(crate) async fn load_job(conn: &mut PgConnection, id: &str) -> Result<Job, Error> {
    let row = sqlx::query("SELECT payload,status FROM intake_jobs WHERE id=$1 FOR SHARE")
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or(Error::Forbidden)?;
    job_from_row(&row)
}

pub(crate) async fn scope(conn: &mut PgConnection, job: &Job) -> Result<i64, Error> {
    if job.source != "rule" {
        return Err(Error::Conflict);
    }
    sqlx::query_scalar(
        "SELECT instance_id FROM intake_rule_scopes WHERE rule_id=$1 AND rule_version=$2 FOR SHARE",
    )
    .bind(&job.rule_id)
    .bind(job.rule_version)
    .fetch_optional(conn)
    .await?
    .ok_or(Error::Forbidden)
}

pub(crate) async fn target_version(
    conn: &mut PgConnection,
    instance: i64,
    rule: &Rule,
) -> Result<i64, Error> {
    sqlx::query_scalar("SELECT t.version FROM downstream_simulation_targets t JOIN access_instance_targets m ON m.stable_key=t.stable_key AND m.instance_id=t.instance_id JOIN access_instances i ON i.id=t.instance_id WHERE t.instance_id=$1 AND t.stable_key=$2 AND t.group_id=$3 AND t.enabled AND t.allow_bind AND i.enabled FOR SHARE OF t,m,i")
        .bind(instance).bind(&rule.spec.target.instance_id).bind(&rule.spec.target.group_id)
        .fetch_optional(conn).await?.ok_or(Error::Conflict)
}

pub(crate) async fn facts(
    conn: &mut PgConnection,
    job: &Job,
    instance: i64,
) -> Result<(BindingRequest, i64), Error> {
    if !passed_rule_job(job) {
        return Err(Error::Conflict);
    }
    let rule = job.rule_snapshot.as_ref().ok_or(Error::Conflict)?;
    if job.rule_id.as_deref() != Some(&rule.id)
        || job.rule_version != Some(rule.version)
        || job.plan != rule.spec.plan
        || job.max_multiplier != rule.spec.job_cap()
    {
        return Err(Error::Conflict);
    }
    let target = target_version(conn, instance, rule).await?;
    Catalog::lock_intake_line(conn, &job.candidate.line_id).await?;
    let candidate = Catalog::intake_candidate_on(conn, &job.candidate.line_id)
        .await?
        .ok_or(Error::Conflict)?;
    let rules = rules_on(conn).await?;
    let now = Utc::now();
    let (reasons, conflicts) = revalidate(job, &candidate, &rules, now)?;
    if !reasons.is_empty()
        || !conflicts.is_empty()
        || candidate.model_key != job.candidate.model_key
        || candidate.group_id != job.candidate.group_id
        || candidate.site_id != job.candidate.site_id
        || !matches_tags(
            &rule.spec.tag_keys,
            rule.spec.match_mode,
            false,
            &candidate.confirmed_tags,
            &[],
        )
    {
        return Err(Error::Conflict);
    }
    let request = request_from_facts(job, rule, &candidate, now)?;
    Ok((request, target))
}

fn request_from_facts(
    job: &Job,
    rule: &Rule,
    c: &IntakeCandidate,
    now: chrono::DateTime<Utc>,
) -> Result<BindingRequest, Error> {
    let multiplier = c
        .eligibility(Some(job.max_multiplier), now)?
        .quote
        .effective_multiplier
        .ok_or(Error::Conflict)?;
    if job.effective_multiplier.as_ref() != Some(&multiplier) {
        return Err(Error::Conflict);
    }
    Ok(BindingRequest {
        request_id: format!("approval-{}", job.id),
        approval_ref: job.id.clone(),
        approval_version: 1,
        rule_version: rule.version,
        plan_version: job.plan.version,
        quote_id: c.quote_id.clone().ok_or(Error::Conflict)?,
        key: BindingKey {
            downstream_instance: rule.spec.target.instance_id.clone(),
            target_group: rule.spec.target.group_id.clone(),
            upstream_line_id: c.line_id.clone(),
            model_id: c.model_key.clone(),
        },
        channel_name: format!("simulated-{}", c.line_id),
        model: c.model_key.clone(),
        group: rule.spec.target.group_id.clone(),
        multiplier,
        confirmed_tags: c.confirmed_tags.clone(),
        authorized: true,
        passed: true,
        listed: true,
        target_permission: true,
        single_model_single_group: true,
        existing_owner: ExistingOwner::None,
    })
}

impl Intake {
    pub async fn decide(&self, id: &str, input: ApprovalCommand) -> Result<ApprovalView, Error> {
        if input.expected_version < 0 {
            return Err(Error::Invalid);
        }
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        let mut tx = self.transaction(true).await?;
        let actor = identity.lock(&mut tx).await?;
        if !actor.role.allows(Permission::ApproveBind) {
            return Err(Error::Forbidden);
        }
        lock_rules(&mut tx, false).await?;
        let job = load_job(&mut tx, id).await?;
        let instance = scope(&mut tx, &job).await?;
        identity
            .instance(&mut tx, instance, Permission::ApproveBind)
            .await?;
        sqlx::query("INSERT INTO intake_approval_heads(job_id) VALUES($1) ON CONFLICT DO NOTHING")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let version: i64 = sqlx::query_scalar(
            "SELECT current_version FROM intake_approval_heads WHERE job_id=$1 FOR UPDATE",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let previous: Option<(String, i64)> = sqlx::query_as(
            "SELECT decision,actor_id FROM intake_approval_versions WHERE job_id=$1 AND version=$2",
        )
        .bind(id)
        .bind(version)
        .fetch_optional(&mut *tx)
        .await?;
        let replay = previous
            .as_ref()
            .is_some_and(|(decision, who)| decision == input.decision.as_str() && *who == actor.id)
            && (input.expected_version == version
                || input.expected_version.checked_add(1) == Some(version));
        if !replay {
            if version != input.expected_version {
                return Err(Error::Conflict);
            }
            let next = version.checked_add(1).ok_or(Error::Conflict)?;
            let (request, target) = if input.decision == Decision::Approve {
                let (mut request, target) = facts(&mut tx, &job, instance).await?;
                request.approval_version = next;
                request.validate().map_err(|_| Error::Conflict)?;
                (Some(encode(&request)?), Some(target))
            } else {
                (None, None)
            };
            persist_decision(
                &mut tx,
                &job,
                next,
                instance,
                &actor,
                input.decision,
                request.zip(target),
            )
            .await?;
        }
        let view = view_on(&mut tx, id, instance).await?;
        tx.commit().await?;
        Ok(view)
    }

    pub async fn approval(&self, id: &str) -> Result<ApprovalView, Error> {
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        let mut tx = self.transaction(false).await?;
        let job = load_job(&mut tx, id).await?;
        let instance = scope(&mut tx, &job).await?;
        identity
            .instance(&mut tx, instance, Permission::Read)
            .await?;
        let result = view_on(&mut tx, id, instance).await?;
        tx.commit().await?;
        Ok(result)
    }
}

/// 调用者须已锁审批头并验证版本和权威事实；只在传入的原事务中写入。
pub(crate) async fn persist_decision(
    conn: &mut PgConnection,
    job: &Job,
    version: i64,
    instance: i64,
    actor: &api_manger_access::Actor,
    decision: Decision,
    binding: Option<(Value, i64)>,
) -> Result<(), Error> {
    let actor_version: i64 =
        sqlx::query_scalar("SELECT session_version FROM access_users WHERE id=$1")
            .bind(actor.id)
            .fetch_one(&mut *conn)
            .await?;
    let (request, target) = match binding {
        Some((request, target)) => (Some(request), Some(target)),
        None => (None, None),
    };
    sqlx::query("INSERT INTO intake_approval_versions(job_id,version,decision,actor_id,actor_version,instance_id,target_version,request_snapshot) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
        .bind(&job.id).bind(version).bind(decision.as_str()).bind(actor.id).bind(actor_version).bind(instance).bind(target).bind(request).execute(&mut *conn).await?;
    sqlx::query("UPDATE intake_approval_heads SET current_version=$2 WHERE job_id=$1")
        .bind(&job.id)
        .bind(version)
        .execute(&mut *conn)
        .await?;
    if decision == Decision::Approve {
        sqlx::query("INSERT INTO intake_binding_tasks(job_id,approval_version) VALUES($1,$2)")
            .bind(&job.id)
            .bind(version)
            .execute(&mut *conn)
            .await?;
    }
    audit(conn, &job.id, version, instance, decision.as_str(), json!({"actor_id":actor.id,"rule_version":job.rule_version,"plan_version":job.plan.version,"model":job.candidate.model_key,"simulated":true})).await
}

pub(crate) async fn audit(
    conn: &mut PgConnection,
    job: &str,
    version: i64,
    instance: i64,
    event: &str,
    details: Value,
) -> Result<(), Error> {
    sqlx::query("INSERT INTO intake_approval_audit(job_id,approval_version,instance_id,event,safe_details) VALUES($1,$2,$3,$4,$5)")
        .bind(job).bind(version).bind(instance).bind(event).bind(details).execute(conn).await?;
    Ok(())
}

async fn view_on(conn: &mut PgConnection, id: &str, instance: i64) -> Result<ApprovalView, Error> {
    let head: Option<(i64, String)> = sqlx::query_as("SELECT v.version,v.decision FROM intake_approval_heads h JOIN intake_approval_versions v ON v.job_id=h.job_id AND v.version=h.current_version WHERE h.job_id=$1 AND v.instance_id=$2")
        .bind(id).bind(instance).fetch_optional(&mut *conn).await?;
    let task: Option<Value> = sqlx::query_scalar("SELECT jsonb_build_object('approval_version',approval_version,'status',status,'attempts',attempts,'reason',reason,'result',result,'simulated',true) FROM intake_binding_tasks WHERE job_id=$1 ORDER BY approval_version DESC LIMIT 1")
        .bind(id).fetch_optional(&mut *conn).await?;
    let audit = sqlx::query_scalar("SELECT jsonb_build_object('approval_version',approval_version,'instance_id',instance_id,'event',event,'details',safe_details) FROM intake_approval_audit WHERE job_id=$1 AND instance_id=$2 ORDER BY id DESC LIMIT 100")
        .bind(id).bind(instance).fetch_all(&mut *conn).await?;
    let binding_audit = sqlx::query_scalar("SELECT jsonb_build_object('binding_id',a.binding_id,'operation_id',a.operation_id,'state',a.state,'details',a.safe_details,'instance',i.key_snapshot->'downstream_instance','group',i.key_snapshot->'target_group','model',i.key_snapshot->'model_id','approval_version',i.approval_version,'rule_version',i.rule_version,'plan_version',i.plan_version,'simulated',true) FROM downstream_binding_audit a JOIN downstream_binding_intents i ON i.id=a.binding_id JOIN intake_approval_versions v ON v.job_id=i.approval_ref AND v.version=i.approval_version JOIN intake_jobs j ON j.id=v.job_id JOIN intake_rule_versions r ON r.rule_id=j.rule_id AND r.version=j.rule_version WHERE i.approval_ref=$1 AND v.instance_id=$2 AND i.key_snapshot->>'downstream_instance'=r.spec->'target'->>'instance_id' AND i.key_snapshot->>'target_group'=r.spec->'target'->>'group_id' ORDER BY a.id DESC LIMIT 100")
        .bind(id).bind(instance).fetch_all(conn).await?;
    let (version, decision) = head.map(|(v, d)| (v, Some(d))).unwrap_or((0, None));
    Ok(ApprovalView {
        job_id: id.into(),
        version,
        decision,
        simulated: true,
        task,
        audit,
        binding_audit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_simulated_rule_evidence_can_be_approved() {
        let plan = Plan {
            key: "plan".into(),
            version: 1,
            executor: "deterministic_simulation".into(),
            rounds: 1,
            checks: vec![Check::Availability],
        };
        let rule = Rule {
            id: "rule".into(),
            version: 2,
            deleted: false,
            spec: RuleSpec {
                name: "rule".into(),
                enabled: true,
                tag_keys: vec!["tag".into()],
                match_mode: MatchMode::Any,
                allow_suggested_tags: false,
                min_multiplier: None,
                max_multiplier: Some(rust_decimal::Decimal::new(25, 2)),
                plan: plan.clone(),
                target: Target {
                    instance_id: "instance".into(),
                    group_id: "group".into(),
                },
            },
        };
        let mut job = Job {
            id: "job".into(),
            source: "rule".into(),
            rule_id: Some(rule.id.clone()),
            rule_version: Some(rule.version),
            rule_snapshot: Some(rule),
            candidate: IntakeCandidate {
                line_id: "line".into(),
                site_id: "site".into(),
                site_name: "site".into(),
                group_id: "source".into(),
                group_name: "source".into(),
                model_key: "simulation/pass".into(),
                collected: true,
                review_required: false,
                authorization_state: "authorized".into(),
                group_listed: true,
                listed: true,
                site_version: 1,
                group_version: 1,
                line_version: 1,
                quote_id: Some("quote".into()),
                quote: Default::default(),
                confirmed_tags: vec!["tag".into()],
                suggested_tags: vec![],
                suggestion_evidence_ids: vec![],
            },
            max_multiplier: rust_decimal::Decimal::new(25, 2),
            effective_multiplier: Some("0.2".into()),
            plan: plan.clone(),
            status: Status::PassedPendingConfirmation,
            reasons: vec![],
            conflicts: vec![],
            completed_rounds: 1,
            evidence: vec![Evidence {
                round: 1,
                check: Check::Availability,
                status: Status::PassedPendingConfirmation,
                reason: "simulation_check_passed".into(),
                simulated: true,
                executor: plan.executor.clone(),
                plan_version: 1,
                recorded_at: Utc::now(),
            }],
            simulated: true,
            label: "simulated".into(),
            created_at: Utc::now(),
        };
        assert!(passed_rule_job(&job));
        job.source = "manual".into();
        assert!(!passed_rule_job(&job));
        job.source = "rule".into();
        job.evidence[0].simulated = false;
        assert!(!passed_rule_job(&job));
        job.evidence[0].simulated = true;
        job.evidence[0].status = Status::Failed;
        assert!(!passed_rule_job(&job));
    }
}
