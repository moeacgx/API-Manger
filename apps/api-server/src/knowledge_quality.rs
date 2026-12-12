//! 目录试测知识的受信登记与只读证据接点。没有登记、授权或上游调用写接口。
use crate::knowledge_http::TrustedKnowledge;
pub mod agent;
mod history;
pub use agent::{CatalogHypothesisCapability, grant_catalog_hypothesis};
use api_manger_access::{Permission, Role, authorization::RequestIdentity};
use api_manger_ops_assistant::{
    Error, Id, Target,
    evidence::{Evidence, EvidenceRef, Snapshot, Source, Summary, Window},
    store::{
        EvidenceAccess, EvidencePurpose, KnowledgeEnrollment, OperationKind, Principal,
        VerifiedEvidence, VerifiedSnapshot,
    },
};
use api_manger_quality::{CheckKind, ModelBinding, Outcome};
use api_manger_quality_jobs::domain::{PlanSpec, TargetSnapshot};
use serde::Deserialize;
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Row};

/// 组合根必须显式调用并安装；普通 router 与环境变量均不会自动启用。
/// 安装不创建登记或许可，空库默认拒绝。
pub fn trusted_catalog_quality(pool: PgPool) -> TrustedKnowledge {
    TrustedKnowledge::new(pool, CatalogQuality, CatalogQuality)
}
#[derive(Clone, Copy)]
pub struct CatalogQuality;

#[derive(Debug, Deserialize)]
struct Registration {
    selector: String,
    instance_id: i64,
    access_target: String,
    site_id: String,
    group_id: String,
    line_id: String,
    site_version: i64,
    group_version: i64,
    line_version: i64,
    request_model: String,
    expected_model: String,
    mapping_version: String,
    target_version: i64,
    plan_key: String,
    plan_version: i64,
    job_id: String,
}
impl Registration {
    fn target(&self) -> Result<Target, Error> {
        Ok(Target {
            instance: Id::new(&self.instance_id.to_string())?,
            // 命名空间键仅标识登记对象，绝不冒充下游 channel_id 或真实模型名。
            channel: Id::new(&format!("catalog-trial:{}", self.selector))?,
            group: Id::new(&format!("catalog-group:{}", self.selector))?,
            model: Id::new(&format!("catalog-model:{}", self.selector))?,
        })
    }
    fn binding(&self) -> ModelBinding {
        ModelBinding {
            line_id: self.line_id.clone(),
            group_id: self.group_id.clone(),
            request_model: self.request_model.clone(),
            expected_model: self.expected_model.clone(),
            mapping_version: self.mapping_version.clone(),
        }
    }
    fn matches(&self, snapshot: &TargetSnapshot) -> bool {
        snapshot.binding == self.binding()
            && snapshot.instance_id == Some(self.instance_id)
            && snapshot.site_id == self.site_id
            && snapshot.site_version == self.site_version
            && snapshot.classification_version == self.group_version
            && snapshot.line_version == self.line_version
            && snapshot.registration_version == self.target_version
    }
}
fn db(_: sqlx::Error) -> Error {
    Error::Unavailable
}
fn auth(e: api_manger_access::Error) -> Error {
    match e {
        api_manger_access::Error::Unauthenticated => Error::Unauthenticated,
        api_manger_access::Error::Unavailable => Error::Unavailable,
        _ => Error::Forbidden,
    }
}
fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|_| Error::Unavailable)
}
fn selector(value: &str) -> Result<&str, Error> {
    if value.len() != 36
        || !value.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
    {
        return Err(Error::Forbidden);
    }
    Ok(value)
}
fn target_selector(target: &Target) -> Result<&str, Error> {
    selector(
        target
            .channel
            .as_str()
            .strip_prefix("catalog-trial:")
            .ok_or(Error::Forbidden)?,
    )
}
async fn registration(conn: &mut PgConnection, key: &str) -> Result<Registration, Error> {
    let value: Value = sqlx::query_scalar("SELECT to_jsonb(t) FROM ops_knowledge_catalog_targets t JOIN ops_knowledge_catalog_activation a USING(selector) WHERE t.selector::text=$1 AND a.enabled AND a.expires_at>clock_timestamp() FOR SHARE OF t,a")
        .bind(selector(key)?).fetch_optional(&mut *conn).await.map_err(db)?.ok_or(Error::Forbidden)?;
    let r: Registration = decode(value)?;
    let actual: Option<i64> = sqlx::query_scalar(
        "SELECT instance_id FROM access_instance_targets WHERE stable_key=$1 FOR SHARE",
    )
    .bind(&r.access_target)
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?;
    if actual != Some(r.instance_id) {
        return Err(Error::Forbidden);
    }
    Ok(r)
}
impl KnowledgeEnrollment for CatalogQuality {
    async fn lock_target(
        &self,
        conn: &mut PgConnection,
        identity: &RequestIdentity,
        key: &Id,
    ) -> Result<Target, Error> {
        let actor = identity.lock(conn).await.map_err(auth)?;
        if actor.role == Role::Agent {
            return Err(Error::Forbidden);
        }
        // 无锁读取只定位实例；完成实例锁后再次读取并锁定不可变登记。
        let instance: i64 = sqlx::query_scalar(
            "SELECT instance_id FROM ops_knowledge_catalog_targets WHERE selector::text=$1",
        )
        .bind(selector(key.as_str())?)
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?
        .ok_or(Error::Forbidden)?;
        identity
            .instance(conn, instance, Permission::Read)
            .await
            .map_err(auth)?;
        let r = registration(conn, key.as_str()).await?;
        if r.instance_id != instance {
            return Err(Error::Forbidden);
        }
        r.target()
    }
}

async fn source_access(
    conn: &mut PgConnection,
    target: &Target,
    access: &EvidenceAccess,
    purpose: &str,
) -> Result<Registration, Error> {
    let Principal::Human(actor) = access.principal() else {
        return Err(Error::Forbidden);
    };
    let actor: i64 = actor.as_str().parse().map_err(|_| Error::Forbidden)?;
    // 用户和会话已由 KnowledgeStore 锁定；此处只接收服务构造的身份，不接收 Cookie。
    let r = registration(conn, target_selector(target)?).await?;
    if r.target()? != *target {
        return Err(Error::Forbidden);
    }
    let allowed: Option<bool> = sqlx::query_scalar("SELECT enabled AND expires_at>clock_timestamp() FROM ops_knowledge_quality_grants WHERE selector::text=$1 AND actor_id=$2 AND purpose=$3 FOR SHARE")
        .bind(&r.selector).bind(actor).bind(purpose).fetch_optional(conn).await.map_err(db)?;
    if allowed != Some(true) {
        return Err(Error::Forbidden);
    }
    Ok(r)
}

/// 只读取固定白名单字段；不接收正文、摘要 hash、端点或凭据。
#[derive(Debug, Deserialize)]
struct RoundFacts {
    binding: ModelBinding,
    source: String,
    plan_key: String,
    plan_version: String,
    round: i32,
    started_at_ms: u64,
    ended_at_ms: u64,
    outcome: Outcome,
    checks: Vec<CheckFacts>,
}
#[derive(Debug, Deserialize)]
struct CheckFacts {
    kind: CheckKind,
    outcome: Outcome,
    required: bool,
    samples: Vec<SampleFact>,
}
#[derive(Debug, Deserialize)]
struct SampleFact {
    sample_id: String,
    request_attempted: bool,
    request_started_at_ms: Option<u64>,
    request_ended_at_ms: Option<u64>,
    http_status: Option<u16>,
    outcome: Outcome,
}
// JSON 数组先限量，超量取第 8/33 项并拒绝，不将截断误作完整证据。
const ROUND_SELECT: &str = r#"
SELECT r.id,r.round,r.source,r.outcome,r.snapshot=rj.snapshot AS same_snapshot,
       floor(extract(epoch FROM r.recorded_at))::bigint AS observed,
       jsonb_build_object('binding',r.evidence->'binding','source',r.evidence->'source',
       'plan_key',r.evidence->'plan_key','plan_version',r.evidence->'plan_version',
       'round',r.evidence->'round','started_at_ms',r.evidence->'started_at_ms',
       'ended_at_ms',r.evidence->'ended_at_ms','outcome',r.evidence->'outcome',
       'checks',(SELECT jsonb_agg(jsonb_build_object('kind',c->'kind','outcome',c->'outcome','required',c->'required',
       'samples',(SELECT jsonb_agg(jsonb_build_object('sample_id',s->'sample_id','request_attempted',s->'request_attempted',
       'request_started_at_ms',s->'request_started_at_ms','request_ended_at_ms',s->'request_ended_at_ms',
       'http_status',s->'http_status','outcome',s->'outcome')) FROM (SELECT value s FROM jsonb_array_elements(c->'samples') LIMIT 33) ss)))
       FROM (SELECT value c FROM jsonb_array_elements(r.evidence->'checks') LIMIT 8) cc)) facts,
       (SELECT count(*) FROM quality_requests q WHERE q.job_id=r.job_id AND q.round=r.round AND q.fence=r.fence) intents,
       ARRAY(SELECT q.sample_key FROM quality_requests q WHERE q.job_id=r.job_id AND q.round=r.round AND q.fence=r.fence ORDER BY q.sample_key LIMIT 225) intent_keys
FROM quality_rounds r JOIN quality_jobs rj ON rj.id=r.job_id WHERE r.job_id=$1 AND octet_length(r.evidence::text)<=65536 ORDER BY r.round LIMIT 21
"#;
fn project(
    r: &Registration,
    facts: &RoundFacts,
    row_source: &str,
    number: i32,
    observed: u64,
    intent_keys: &[String],
) -> Result<(Source, Summary, u64, Window), Error> {
    if facts.binding != r.binding()
        || facts.plan_key != r.plan_key
        || facts.plan_version != r.plan_version.to_string()
        || facts.round != number
        || !(1..=20).contains(&number)
        || facts.started_at_ms > facts.ended_at_ms
        || facts.ended_at_ms / 1000 > observed
        || facts.checks.is_empty()
        || facts.checks.len() > 7
    {
        return Err(Error::Conflict);
    }
    let source = match (row_source, facts.source.as_str()) {
        ("authorized_trial", "authorized_trial") => Source::CatalogTrial,
        ("protocol_fixture", "protocol_fixture")
        | ("simulation", "protocol_fixture")
        | ("simulation", "simulation") => Source::Simulation,
        _ => return Err(Error::Conflict),
    };
    let mut attempted = Vec::new();
    for (i, check) in facts.checks.iter().enumerate() {
        if check.samples.len() > 32 || facts.checks[..i].iter().any(|c| c.kind == check.kind) {
            return Err(Error::Conflict);
        }
        for sample in &check.samples {
            if sample.sample_id.len() > 128 {
                return Err(Error::Invalid);
            }
            if sample.request_attempted {
                if sample
                    .request_started_at_ms
                    .zip(sample.request_ended_at_ms)
                    .is_none_or(|(a, b)| a > b || a < facts.started_at_ms || b > facts.ended_at_ms)
                {
                    return Err(Error::EvidenceInsufficient);
                }
                attempted.push(sample.sample_id.clone());
            }
        }
    }
    attempted.sort();
    if attempted.windows(2).any(|v| v[0] == v[1]) || attempted != intent_keys {
        return Err(Error::EvidenceInsufficient);
    }
    let availability = facts
        .checks
        .iter()
        .find(|c| c.kind == CheckKind::Availability && c.required);
    let (summary, count) = match availability {
        Some(c) => {
            let measured: Vec<_> = c
                .samples
                .iter()
                .filter(|s| s.request_attempted && s.http_status.is_some())
                .collect();
            let passed = !measured.is_empty()
                && measured.len() == c.samples.len()
                && measured.iter().all(|s| {
                    s.outcome == Outcome::Passed
                        && s.http_status
                            .is_some_and(|status| (200..300).contains(&status))
                });
            let summary = if c.outcome == Outcome::Passed
                && facts.outcome == Outcome::Passed
                && passed
                && facts
                    .checks
                    .iter()
                    .filter(|c| c.required)
                    .all(|c| c.outcome == Outcome::Passed)
            {
                Summary::Available
            } else if c.outcome == Outcome::Failed
                && measured.iter().any(|s| s.outcome == Outcome::Failed)
            {
                Summary::Unavailable
            } else {
                Summary::Unknown
            };
            (summary, measured.len() as u64)
        }
        None => (Summary::Unknown, 0),
    };
    Ok((
        source,
        summary,
        count,
        Window {
            start: facts.started_at_ms / 1000,
            end: facts.ended_at_ms / 1000,
        },
    ))
}

async fn snapshot(
    conn: &mut PgConnection,
    r: &Registration,
    target: &Target,
    current: bool,
) -> Result<VerifiedSnapshot, Error> {
    // 计划 → 目标版本 → 目录 → 作业/轮次，与质量读/写端口的资源顺序一致。
    let plan = sqlx::query("SELECT p.current_version,v.spec FROM quality_plans p JOIN quality_plan_versions v ON v.plan_key=p.key AND v.version=$2 WHERE p.key=$1 AND octet_length(v.spec::text)<=65536 FOR SHARE OF p,v")
        .bind(&r.plan_key).bind(r.plan_version).fetch_optional(&mut *conn).await.map_err(db)?.ok_or(Error::Forbidden)?;
    let spec: PlanSpec = decode(plan.try_get("spec").map_err(db)?)?;
    spec.validate().map_err(|_| Error::Unavailable)?;
    // 首个来源只支持单目标计划；多实例计划必须经专门完整范围授权后另行接入。
    if spec.selections.len() != 1
        || spec.selections[0].line_id != r.line_id
        || spec.selections[0].group_id != r.group_id
    {
        return Err(Error::Forbidden);
    }
    let scopes: Vec<(String,Option<i64>)> = sqlx::query_as("SELECT line_id,instance_id FROM quality_plan_scopes WHERE plan_key=$1 AND version=$2 ORDER BY line_id LIMIT 2")
        .bind(&r.plan_key).bind(r.plan_version).fetch_all(&mut *conn).await.map_err(db)?;
    if scopes != vec![(r.line_id.clone(), Some(r.instance_id))] {
        return Err(Error::Forbidden);
    }
    let row = sqlx::query("SELECT t.current_version,v.snapshot,v.instance_id,v.expires_at FROM quality_targets t JOIN quality_target_versions v ON v.line_id=t.line_id AND v.version=$2 WHERE t.line_id=$1 AND octet_length(v.snapshot::text)<=16384 FOR SHARE OF t,v")
        .bind(&r.line_id).bind(r.target_version).fetch_optional(&mut *conn).await.map_err(db)?.ok_or(Error::Forbidden)?;
    let target_snapshot: TargetSnapshot = decode(row.try_get("snapshot").map_err(db)?)?;
    if !r.matches(&target_snapshot)
        || row.try_get::<Option<i64>, _>("instance_id").map_err(db)? != Some(r.instance_id)
        || row
            .try_get::<chrono::DateTime<chrono::Utc>, _>("expires_at")
            .map_err(db)?
            != target_snapshot.expires_at
    {
        return Err(Error::Conflict);
    }
    // 在质量资源锁顺序中核验目录归属和模型，版本变化使旧绑定失效。
    let catalog: Option<bool> = sqlx::query_scalar("SELECT l.group_id=$2 AND g.site_id=$3 AND l.model_key=$4 AND l.version=$5 AND g.version=$6 AND s.version=$7 FROM catalog_lines l JOIN catalog_groups g ON g.id=l.group_id JOIN catalog_sites s ON s.id=g.site_id WHERE l.id=$1 FOR SHARE OF l,g,s")
        .bind(&r.line_id).bind(&r.group_id).bind(&r.site_id).bind(&r.request_model)
        .bind(r.line_version).bind(r.group_version).bind(r.site_version).fetch_optional(&mut *conn).await.map_err(db)?;
    if catalog != Some(true) {
        return Err(Error::Conflict);
    }
    if current {
        let now: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *conn)
            .await
            .map_err(db)?;
        if target_snapshot.expires_at <= now {
            return Err(Error::Expired);
        }
        if plan.try_get::<i64, _>("current_version").map_err(db)? != r.plan_version
            || !spec.enabled
            || row.try_get::<i64, _>("current_version").map_err(db)? != r.target_version
        {
            return Err(Error::Conflict);
        }
        api_manger_quality_jobs::knowledge_read::check_current(conn, &target_snapshot, &r.job_id)
            .await
            .map_err(|_| Error::Forbidden)?;
    }
    let job = sqlx::query("SELECT plan_key,plan_version,line_id,target_version,status,snapshot FROM quality_jobs WHERE id=$1 AND octet_length(snapshot::text)<=16384 FOR SHARE")
        .bind(&r.job_id).fetch_optional(&mut *conn).await.map_err(db)?.ok_or(Error::Forbidden)?;
    if job.try_get::<String, _>("plan_key").map_err(db)? != r.plan_key
        || job.try_get::<i64, _>("plan_version").map_err(db)? != r.plan_version
        || job.try_get::<String, _>("line_id").map_err(db)? != r.line_id
        || job.try_get::<i64, _>("target_version").map_err(db)? != r.target_version
        || decode::<TargetSnapshot>(job.try_get("snapshot").map_err(db)?)? != target_snapshot
    {
        return Err(Error::Conflict);
    }
    let rows = sqlx::query(ROUND_SELECT)
        .bind(&r.job_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(db)?;
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM quality_rounds WHERE job_id=$1")
        .bind(&r.job_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    if total != rows.len() as i64 || rows.len() > 20 {
        return Err(Error::Unavailable);
    }
    let complete = job.try_get::<String, _>("status").map_err(db)? == "completed"
        && rows.len() == spec.rounds as usize;
    let mut evidence = Vec::new();
    let mut version = 1;
    for (index, row) in rows.iter().enumerate() {
        let n = row.try_get::<i32, _>("round").map_err(db)?;
        let source: String = row.try_get("source").map_err(db)?;
        if n != index as i32 + 1
            || !row.try_get::<bool, _>("same_snapshot").map_err(db)?
            || source != target_snapshot.source.as_str()
        {
            return Err(Error::Conflict);
        }
        let facts: RoundFacts = decode(row.try_get("facts").map_err(db)?)?;
        if serde_json::to_value(facts.outcome)
            .map_err(|_| Error::Invalid)?
            .as_str()
            != Some(row.try_get::<&str, _>("outcome").map_err(db)?)
        {
            return Err(Error::Conflict);
        }
        if facts.ended_at_ms.saturating_sub(facts.started_at_ms)
            > u64::from(spec.round_timeout_seconds) * 1000
            || facts.checks.len() != spec.selections[0].checks.len()
            || facts.checks.iter().any(|c| {
                spec.selections[0]
                    .checks
                    .iter()
                    .find(|expected| expected.kind == c.kind)
                    .is_none_or(|expected| {
                        expected.required != c.required
                            || c.samples.len() > expected.samples as usize
                    })
            })
        {
            return Err(Error::Conflict);
        }
        let observed = u64::try_from(row.try_get::<i64, _>("observed").map_err(db)?)
            .map_err(|_| Error::Invalid)?;
        let keys: Vec<String> = row.try_get("intent_keys").map_err(db)?;
        if row.try_get::<i64, _>("intents").map_err(db)? != keys.len() as i64 {
            return Err(Error::EvidenceInsufficient);
        }
        let (source, summary, coverage, window) = project(r, &facts, &source, n, observed, &keys)?;
        let id: i64 = row.try_get("id").map_err(db)?;
        version = version.max(u64::try_from(id).map_err(|_| Error::Invalid)?);
        evidence.push(Evidence {
            reference: EvidenceRef {
                id: Id::new(&format!("quality-round:{id}"))?,
                version: r.target_version as u64,
            },
            source,
            resource: Id::new(&format!("catalog-trial:{}", r.selector))?,
            scope: target.clone(),
            window: Some(window),
            observed_at: Some(observed),
            coverage: Some(coverage),
            summary: if complete
                && facts.checks.iter().all(|c| {
                    !c.required
                        || spec.selections[0]
                            .checks
                            .iter()
                            .find(|expected| expected.kind == c.kind)
                            .is_some_and(|expected| {
                                c.samples.len() >= expected.minimum_samples as usize
                            })
                })
                && facts.ended_at_ms.saturating_sub(facts.started_at_ms)
                    >= spec.sample_observation_ms
            {
                summary
            } else {
                Summary::Unknown
            },
        });
    }
    let span = evidence
        .first()
        .and_then(|e| e.window)
        .zip(evidence.last().and_then(|e| e.window));
    if span.is_none_or(|(a, b)| {
        b.end.saturating_sub(a.start) < u64::from(spec.minimum_observation_seconds)
    }) {
        for item in &mut evidence {
            item.summary = Summary::Unknown;
        }
    }
    Ok(VerifiedSnapshot {
        snapshot: Snapshot {
            target: target.clone(),
            business_version: r.target_version as u64,
            evidence,
        },
        evidence_version: version,
    })
}
impl VerifiedEvidence for CatalogQuality {
    async fn recheck_consultation(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, Error> {
        if access.purpose() != EvidencePurpose::Consultation {
            return Ok(false);
        }
        let Principal::Human(actor) = access.principal() else {
            return Ok(false);
        };
        let actor: i64 = actor.as_str().parse().map_err(|_| Error::Forbidden)?;
        // 复用基础读取已锁定的登记、映射、激活及质量版本，核对原完整目标。
        let r = registration(conn, target_selector(target)?).await?;
        if r.target()? != *target {
            return Err(Error::Forbidden);
        }
        // 同一数据库时钟点核验基础 disclose、登记 activation 与固定质量版本期限。
        // 不要求可选操作历史许可，也不读取最新快照替换已经评估的证据。
        let allowed: bool = sqlx::query_scalar("WITH moment AS MATERIALIZED (SELECT clock_timestamp() AS now) SELECT EXISTS(SELECT 1 FROM ops_knowledge_catalog_targets t JOIN ops_knowledge_catalog_activation a USING(selector) JOIN ops_knowledge_quality_grants g USING(selector) JOIN quality_targets qt ON qt.line_id=t.line_id JOIN quality_target_versions v ON v.line_id=t.line_id AND v.version=t.target_version AND v.instance_id=t.instance_id CROSS JOIN moment WHERE t.selector::text=$1 AND t.instance_id=$2 AND t.plan_key=$3 AND t.plan_version=$4 AND t.job_id=$5 AND a.enabled AND a.expires_at>moment.now AND g.actor_id=$6 AND g.purpose='disclose' AND g.enabled AND g.expires_at>moment.now AND qt.current_version=v.version AND v.expires_at>moment.now)")
            .bind(&r.selector).bind(r.instance_id).bind(&r.plan_key).bind(r.plan_version)
            .bind(&r.job_id).bind(actor).fetch_one(conn).await.map_err(db)?;
        Ok(allowed)
    }
    async fn recheck_human_use(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, Error> {
        let Principal::Human(actor) = access.principal() else {
            return Ok(false);
        };
        let EvidencePurpose::UseKnowledge(kind) = access.purpose() else {
            return Ok(false);
        };
        if kind == OperationKind::Hypothesis {
            return Ok(false);
        }
        let actor: i64 = actor.as_str().parse().map_err(|_| Error::Forbidden)?;
        let r = registration(conn, target_selector(target)?).await?;
        if r.target()? != *target {
            return Err(Error::Forbidden);
        }
        // use 与 rollback 的行已由快照和旧引用核验持锁；同一数据库时点判定两种用途。
        // 不查询新快照，不用 disclose 许可替代任一写入用途。
        let allowed: bool = sqlx::query_scalar("WITH moment AS MATERIALIZED (SELECT clock_timestamp() AS now) SELECT EXISTS(SELECT 1 FROM ops_knowledge_quality_grants, moment WHERE selector::text=$1 AND actor_id=$2 AND purpose='use' AND enabled AND expires_at>moment.now) AND (NOT $3 OR EXISTS(SELECT 1 FROM ops_knowledge_quality_grants, moment WHERE selector::text=$1 AND actor_id=$2 AND purpose='rollback' AND enabled AND expires_at>moment.now))")
            .bind(&r.selector).bind(actor).bind(kind == OperationKind::Rollback)
            .fetch_one(conn).await.map_err(db)?;
        Ok(allowed)
    }
    async fn lock_consultation_operations(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        window: Option<api_manger_ops_assistant::store::OperationWindow>,
    ) -> Result<api_manger_ops_assistant::store::OperationHistory, Error> {
        history::read(conn, target, access, window).await
    }
    async fn lock_consultation(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, Error> {
        if access.purpose() != EvidencePurpose::Consultation {
            return Err(Error::Forbidden);
        }
        let r = source_access(conn, target, access, "disclose").await?;
        let verified = snapshot(conn, &r, target, true).await?;
        // 有界证据读取之后再次核对披露许可和激活时限，不把早先许可带到事务末尾。
        source_access(conn, target, access, "disclose").await?;
        Ok(verified)
    }

    async fn lock_snapshot(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, Error> {
        if !matches!(access.purpose(),EvidencePurpose::UseKnowledge(k) if k!=OperationKind::Hypothesis)
        {
            return Err(Error::Forbidden);
        }
        let r = source_access(conn, target, access, "use").await?;
        snapshot(conn, &r, target, true).await
    }
    async fn lock_disclosure(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        refs: &[EvidenceRef],
    ) -> Result<bool, Error> {
        if access.purpose() != EvidencePurpose::DiscloseHistory {
            return Ok(false);
        }
        historical(conn, target, access, refs, "disclose").await
    }
    async fn lock_historical_use(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        refs: &[EvidenceRef],
    ) -> Result<bool, Error> {
        if access.purpose() != EvidencePurpose::UseKnowledge(OperationKind::Rollback) {
            return Ok(false);
        }
        historical(conn, target, access, refs, "rollback").await
    }
    async fn recheck_history_disclosure(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, Error> {
        if access.purpose() != EvidencePurpose::DiscloseHistory {
            return Ok(false);
        }
        let Principal::Human(actor) = access.principal() else {
            return Ok(false);
        };
        let actor: i64 = actor.as_str().parse().map_err(|_| Error::Forbidden)?;
        // 只重核本事务已锁定的登记和许可；不读取最新事实或重新验证旧引用。
        // 登记失效仍拒绝整页，不能与独立披露许可失效混为隐藏材料。
        let r = registration(conn, target_selector(target)?).await?;
        if r.target()? != *target {
            return Err(Error::Forbidden);
        }
        // 本页所有候选详情共用 selector、目标、actor 和 disclose，统一以此刻判定。
        let allowed: Option<bool> = sqlx::query_scalar("SELECT enabled AND expires_at>clock_timestamp() FROM ops_knowledge_quality_grants WHERE selector::text=$1 AND actor_id=$2 AND purpose='disclose' FOR SHARE")
            .bind(&r.selector).bind(actor).fetch_optional(conn).await.map_err(db)?;
        Ok(allowed == Some(true))
    }
}
async fn historical(
    conn: &mut PgConnection,
    target: &Target,
    access: &EvidenceAccess,
    refs: &[EvidenceRef],
    purpose: &str,
) -> Result<bool, Error> {
    if refs.len() > 640 {
        return Ok(false);
    }
    let result = async {
        let r = source_access(conn, target, access, purpose).await?;
        // 登记绑定唯一作业，逐个精确核对不可变轮次；不拿其它作业的新条目冒认旧引用。
        let archived = snapshot(conn, &r, target, false).await?;
        Ok(refs.iter().all(|old| {
            archived
                .snapshot
                .evidence
                .iter()
                .any(|e| e.reference == *old)
        }))
    }
    .await;
    match result {
        Ok(v) => Ok(v),
        Err(Error::Unavailable) => Err(Error::Unavailable),
        Err(_) => Ok(false),
    }
}

/// 只返回当前可见选择键；游标本身也必须仍然可见，不回显隐藏行或扫描锚点。
pub(crate) async fn consultation_targets(
    pool: &PgPool,
    identity: &RequestIdentity,
    after: Option<&str>,
    limit: u16,
) -> Result<Vec<(String, u64)>, Error> {
    if !(1..=10).contains(&limit) {
        return Err(Error::Invalid);
    }
    if let Some(after) = after {
        selector(after)?;
    }
    let mut tx = pool.begin().await.map_err(db)?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    sqlx::query("SET LOCAL lock_timeout='3s'")
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    let actor = identity.lock(&mut tx).await.map_err(auth)?;
    if actor.role == Role::Agent {
        return Err(Error::Forbidden);
    }
    let instances = identity
        .instances(&mut tx, Permission::Read)
        .await
        .map_err(auth)?;
    // Read 与来源 disclose 必须同时存在，不以管理员名字或 edit 推断可见范围。
    const VISIBLE: &str = r#"SELECT t.selector::text,t.target_version
        FROM ops_knowledge_catalog_targets t
        JOIN ops_knowledge_catalog_activation a USING(selector)
        JOIN ops_knowledge_quality_grants q ON q.selector=t.selector AND q.actor_id=$1 AND q.purpose='disclose'
        JOIN ops_knowledge_grants k ON k.actor_id=$1 AND k.instance_id=t.instance_id
            AND k.channel_id='catalog-trial:'||t.selector::text AND k.group_id='catalog-group:'||t.selector::text
            AND k.model_id='catalog-model:'||t.selector::text AND k.action='read'
        JOIN access_instance_targets at ON at.stable_key=t.access_target AND at.instance_id=t.instance_id
        JOIN catalog_lines l ON l.id=t.line_id AND l.group_id=t.group_id AND l.model_key=t.request_model AND l.version=t.line_version
        JOIN catalog_groups g ON g.id=t.group_id AND g.site_id=t.site_id AND g.version=t.group_version
        JOIN catalog_sites s ON s.id=t.site_id AND s.version=t.site_version
        JOIN quality_targets qt ON qt.line_id=t.line_id AND qt.current_version=t.target_version
        JOIN quality_target_versions qv ON qv.line_id=t.line_id AND qv.version=t.target_version AND qv.instance_id=t.instance_id
        JOIN quality_plans p ON p.key=t.plan_key AND p.current_version=t.plan_version
        JOIN quality_plan_scopes ps ON ps.plan_key=t.plan_key AND ps.version=t.plan_version AND ps.line_id=t.line_id AND ps.instance_id=t.instance_id
        WHERE t.instance_id=ANY($2) AND qv.expires_at>clock_timestamp() AND a.enabled AND a.expires_at>clock_timestamp()
          AND q.enabled AND q.expires_at>clock_timestamp() AND k.enabled AND k.expires_at>clock_timestamp()"#;
    if let Some(after) = after {
        let query =
            format!("{VISIBLE} AND t.selector::text=$3 FOR SHARE OF t,a,q,k,at,qt,qv,p,l,g,s");
        let row: Option<(String, i64)> = sqlx::query_as(&query)
            .bind(actor.id)
            .bind(&instances)
            .bind(after)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?;
        if row.is_none() {
            return Err(Error::Forbidden);
        }
    }
    let query = format!(
        "{VISIBLE} AND t.selector::text>$3 ORDER BY t.selector LIMIT $4 FOR SHARE OF t,a,q,k,at,qt,qv,p,l,g,s"
    );
    let rows: Vec<(String, i64)> = sqlx::query_as(&query)
        .bind(actor.id)
        .bind(&instances)
        .bind(after.unwrap_or(""))
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
    // 等锁后重新核定时效，撤权不能留下可见游标。
    let rows: Vec<(String, i64)> = if rows.is_empty() {
        rows
    } else {
        let keys: Vec<_> = rows.iter().map(|r| r.0.clone()).collect();
        sqlx::query_as(&format!(
            "{VISIBLE} AND t.selector::text=ANY($3) ORDER BY t.selector"
        ))
        .bind(actor.id)
        .bind(&instances)
        .bind(keys)
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?
    };
    if let Some(after) = after {
        let query = format!("{VISIBLE} AND t.selector::text=$3");
        let row: Option<(String, i64)> = sqlx::query_as(&query)
            .bind(actor.id)
            .bind(&instances)
            .bind(after)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?;
        if row.is_none() {
            return Err(Error::Forbidden);
        }
    }
    identity.lock(&mut tx).await.map_err(auth)?;
    tx.commit().await.map_err(db)?;
    rows.into_iter()
        .map(|(key, v)| Ok((key, u64::try_from(v).map_err(|_| Error::Invalid)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn registration_fixture() -> Registration {
        decode(json!({"selector":"11111111-1111-4111-8111-111111111111","instance_id":1,
          "access_target":"registered-access", "site_id":"site", "group_id":"group", "line_id":"line",
          "site_version":1,"group_version":2,"line_version":3,"request_model":"vendor/model.v1",
          "expected_model":"canonical/model.v1","mapping_version":"exact-v1","target_version":4,
          "plan_key":"plan","plan_version":5,"job_id":"job"})).unwrap()
    }
    fn facts(r: &Registration, count: usize) -> RoundFacts {
        decode(json!({"binding":r.binding(),"source":"authorized_trial","plan_key":"plan","plan_version":"5",
          "round":1,"started_at_ms":1000,"ended_at_ms":2000,"outcome":"passed","checks":[{
          "kind":"availability","outcome":"passed","required":true,"samples":(0..count).map(|i|json!({
          "sample_id":format!("sample-{i:02}"),"request_attempted":true,"request_started_at_ms":1100,
          "request_ended_at_ms":1900,"http_status":200,"outcome":"passed"})).collect::<Vec<_>>() }]})).unwrap()
    }
    fn keys(count: usize) -> Vec<String> {
        (0..count).map(|i| format!("sample-{i:02}")).collect()
    }
    #[test]
    fn catalog_registration_never_aliases_line_or_normalizes_models() {
        let r = registration_fixture();
        let target = r.target().unwrap();
        assert_ne!(target.channel.as_str(), r.line_id);
        assert_ne!(target.model.as_str(), r.request_model);
        assert_eq!(target_selector(&target).unwrap(), r.selector);
        assert_eq!(r.binding().request_model, "vendor/model.v1");
        for key in [
            "line",
            "11111111-1111-4111-8111-11111111111G",
            "11111111-1111-4111-8111-111111111111-extra",
        ] {
            assert_eq!(selector(key), Err(Error::Forbidden));
        }
    }
    #[test]
    fn quality_projection_checks_exact_identity_source_and_request_intents() {
        let r = registration_fixture();
        let mut f = facts(&r, 20);
        assert_eq!(
            project(&r, &f, "authorized_trial", 1, 2, &keys(20))
                .unwrap()
                .0,
            Source::CatalogTrial
        );
        assert_eq!(
            project(&r, &f, "authorized_trial", 1, 2, &keys(20))
                .unwrap()
                .1,
            Summary::Available
        );
        assert_eq!(
            project(&r, &f, "authorized_trial", 1, 2, &keys(19)),
            Err(Error::EvidenceInsufficient)
        );
        f.binding.expected_model = "wrong-model".into();
        assert_eq!(
            project(&r, &f, "authorized_trial", 1, 2, &keys(20)),
            Err(Error::Conflict)
        );
        f = facts(&r, 20);
        f.source = "protocol_fixture".into();
        assert_eq!(
            project(&r, &f, "authorized_trial", 1, 2, &keys(20)),
            Err(Error::Conflict)
        );
        assert_eq!(
            project(&r, &f, "protocol_fixture", 1, 2, &keys(20))
                .unwrap()
                .0,
            Source::Simulation
        );
        f = facts(&r, 1);
        assert_eq!(
            project(&r, &f, "authorized_trial", 1, 2, &keys(1))
                .unwrap()
                .2,
            1
        );
        f.checks[0].samples[0].http_status = None;
        assert_eq!(
            project(&r, &f, "authorized_trial", 1, 2, &keys(1))
                .unwrap()
                .1,
            Summary::Unknown
        );
    }
    #[test]
    fn projection_keeps_adverse_and_unknown_outcomes_and_rejects_bad_time() {
        let r = registration_fixture();
        let mut f = facts(&r, 20);
        f.outcome = Outcome::Failed;
        f.checks[0].outcome = Outcome::Failed;
        f.checks[0].samples[0].outcome = Outcome::Failed;
        assert_eq!(
            project(&r, &f, "authorized_trial", 1, 2, &keys(20))
                .unwrap()
                .1,
            Summary::Unavailable
        );
        f.outcome = Outcome::InsufficientEvidence;
        f.checks[0].outcome = Outcome::InsufficientEvidence;
        assert_eq!(
            project(&r, &f, "authorized_trial", 1, 2, &keys(20))
                .unwrap()
                .1,
            Summary::Unknown
        );
        f.ended_at_ms = 3000;
        assert_eq!(
            project(&r, &f, "authorized_trial", 1, 2, &keys(20)),
            Err(Error::Conflict)
        );
    }
}
