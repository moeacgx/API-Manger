//! 原生逐记录完整账单封窗。仅内部可信适配器可写，无默认来源、HTTP 写入口或网络操作。
pub mod signed;

use crate::{Side, ledger::FinanceEvent};
use api_manger_access::{Permission, Role, authorization::RequestIdentity};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, Row};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[cfg(feature = "isolated-loss-fixture")]
pub mod isolated_loss;

// 策略不可由调用方构造或更改；所有原生公开入口固定使用 Native。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Policy {
    Native,
    #[cfg(feature = "isolated-loss-fixture")]
    IsolatedLoss,
}
impl Policy {
    fn accepts_provenance(self, value: &str) -> bool {
        value
            == match self {
                Self::Native => "observed",
                #[cfg(feature = "isolated-loss-fixture")]
                Self::IsolatedLoss => "synthetic",
            }
    }
    fn format(self) -> &'static str {
        match self {
            Self::Native => "finance.native.window.v1",
            #[cfg(feature = "isolated-loss-fixture")]
            Self::IsolatedLoss => "finance.isolated.loss.window.v1",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Disabled,
    Denied,
    Invalid,
    Conflict,
    Limit,
    Unavailable,
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSet {
    pub namespace: String,
    pub side: Side,
    pub records_digest: String,
    pub record_count: usize,
}
/// 仅从数据库生成，包含确切登记及版本/规则/来源世代；不是浏览器 DTO。
#[derive(Clone, Debug, Serialize)]
pub struct Material {
    pub target_key: String,
    pub registration: Value,
    pub snapshot_digest: String,
    pub sources: Vec<SourceSet>,
    pub records: Vec<Value>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeExtent {
    CompleteRecords,
    ExplicitlyEmpty,
}
/// 原生签署声明的稳定摘要，正文不得进入数据库；完整性由安装的 verifier 核实。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeStatement {
    pub source: SourceSet,
    pub statement_identity_digest: String,
    pub statement_evidence_digest: String,
    pub extent: NativeExtent,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealProof {
    pub seal_key: String,
    pub snapshot_digest: String,
    pub expires_at: i64,
    pub statements: Vec<NativeStatement>,
}
/// 必须校验每个原生声明的签署者、许可、确切登记/窗口、完整逐记录集合及合法空侧。
/// 返回成功不得只依赖数量、刷新水位、聚合金额或调用方 complete。仅同步离线核验。
pub trait NativeStatementVerifier: Send + Sync {
    fn verifier_id(&self) -> &str;
    fn verify(&self, material: &Material, proof: &SealProof) -> Result<(), Error>;
}
#[derive(Clone)]
pub struct ClosureWriter {
    pool: PgPool,
    verifier: Option<Arc<dyn NativeStatementVerifier>>,
    policy: Policy,
}
impl ClosureWriter {
    pub fn new(pool: PgPool, verifier: Option<Arc<dyn NativeStatementVerifier>>) -> Self {
        Self {
            pool,
            verifier,
            policy: Policy::Native,
        }
    }
    pub async fn seal(
        &self,
        identity: &RequestIdentity,
        target: &str,
        proof: &SealProof,
    ) -> Result<(), Error> {
        let verifier = self.verifier.as_ref().ok_or(Error::Disabled)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout='4s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        let instance = authorize(&mut tx, identity, target).await?;
        // instances 只冻结当前许可；instance(Configure) 会刷新活动，不用于拒绝路径。
        if !identity
            .instances(&mut tx, Permission::Configure)
            .await
            .map_err(|_| Error::Denied)?
            .contains(&instance)
        {
            return Err(Error::Denied);
        }
        if !valid_verifier(verifier.verifier_id()) {
            return Err(Error::Invalid);
        }
        let material = material_on(&mut tx, target, self.policy).await?;
        let now: i64 =
            sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
                .fetch_one(&mut *tx)
                .await?;
        validate_proof(&material, proof, now)?;
        let actor_id = verify_at_persistence_boundary(&material, proof, verifier.as_ref(), async {
            let actor = identity.lock(&mut tx).await.map_err(|_| Error::Denied)?;
            let now =
                sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
                    .fetch_one(&mut *tx)
                    .await?;
            Ok((actor.id, now))
        })
        .await?;
        let value = serde_json::to_value(proof).map_err(|_| Error::Invalid)?;
        let inserted=sqlx::query("INSERT INTO finance_window_seals(target_key,seal_key,snapshot_digest,verifier_id,proof,expires_at,actor_id) SELECT $1,$2,$3,$4,$5,$6,$7 WHERE $6 > floor(extract(epoch FROM clock_timestamp()))::bigint ON CONFLICT DO NOTHING")
            .bind(target).bind(&proof.seal_key).bind(&material.snapshot_digest).bind(verifier.verifier_id()).bind(&value).bind(proof.expires_at).bind(actor_id).execute(&mut *tx).await?;
        if inserted.rows_affected() == 0 {
            let now =
                sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
                    .fetch_one(&mut *tx)
                    .await?;
            validate_proof(&material, proof, now)?;
            let same:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM finance_window_seals WHERE target_key=$1 AND seal_key=$2 AND snapshot_digest=$3 AND verifier_id=$4 AND proof=$5 AND expires_at=$6 AND expires_at>floor(extract(epoch FROM clock_timestamp()))::bigint)")
                .bind(target).bind(&proof.seal_key).bind(&material.snapshot_digest).bind(verifier.verifier_id()).bind(value).bind(proof.expires_at).fetch_one(&mut *tx).await?;
            if !same {
                return Err(Error::Conflict);
            }
        }
        // INSERT/重放查询可能等待；两条成功路径汇合后复核已持锁的同一会话，不刷新活动。
        let actor = identity.lock(&mut tx).await.map_err(|_| Error::Denied)?;
        let now = sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
            .fetch_one(&mut *tx)
            .await?;
        validate_commit_boundary(&material, proof, actor_id, actor.id, actor.role, now)?;
        // 此处是最后数据库判定点；不保证后续COMMIT/OS调度/返包期间时间不会再流逝。
        tx.commit().await?;
        Ok(())
    }
}
fn validate_commit_boundary(
    material: &Material,
    proof: &SealProof,
    expected_actor: i64,
    current_actor: i64,
    role: Role,
    now: i64,
) -> Result<(), Error> {
    if current_actor != expected_actor || role != Role::Administrator {
        return Err(Error::Denied);
    }
    validate_proof(material, proof, now)
}
// 私有执行顺序：验真结束后才读取持久化时钟；测试可用局部 future 推进时间，不安装全局时钟。
async fn verify_at_persistence_boundary(
    material: &Material,
    proof: &SealProof,
    verifier: &dyn NativeStatementVerifier,
    current: impl std::future::Future<Output = Result<(i64, i64), Error>>,
) -> Result<i64, Error> {
    verifier.verify(material, proof)?;
    let (actor, now) = current.await?;
    validate_proof(material, proof, now)?;
    Ok(actor)
}

async fn authorize(
    conn: &mut PgConnection,
    identity: &RequestIdentity,
    target: &str,
) -> Result<i64, Error> {
    let actor = identity.lock(conn).await.map_err(|_| Error::Denied)?;
    if actor.role != Role::Administrator {
        return Err(Error::Denied);
    }
    let instance: Option<i64> =
        sqlx::query_scalar("SELECT instance_id FROM access_instance_targets WHERE stable_key=$1")
            .bind(target)
            .fetch_optional(&mut *conn)
            .await?;
    let instance = instance.ok_or(Error::Denied)?;
    identity
        .instance(conn, instance, Permission::Read)
        .await
        .map_err(|_| Error::Denied)?;
    Ok(instance)
}
/// 管理端内部预备材料不产生封窗，也不接受自报身份。调用方不能由此自行推导完整性。
pub async fn prepare(
    pool: &PgPool,
    identity: &RequestIdentity,
    target: &str,
) -> Result<Material, Error> {
    prepare_with_policy(pool, identity, target, Policy::Native).await
}
async fn prepare_with_policy(
    pool: &PgPool,
    identity: &RequestIdentity,
    target: &str,
    policy: Policy,
) -> Result<Material, Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout='4s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(&mut *tx)
        .await?;
    authorize(&mut tx, identity, target).await?;
    let material = material_on(&mut tx, target, policy).await?;
    tx.commit().await?;
    Ok(material)
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str, Error> {
    v[k].as_str().ok_or(Error::Invalid)
}
fn number(v: &Value, k: &str) -> Result<i64, Error> {
    v[k].as_i64().ok_or(Error::Invalid)
}
fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_verifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
/// 显式递归规范化对象键；数组保留领域顺序，禁止任何浮点数字。
fn canonical(value: &Value) -> Result<Value, Error> {
    Ok(match value {
        Value::Object(map) => {
            let sorted: BTreeMap<_, _> = map
                .iter()
                .map(|(k, v)| Ok((k.clone(), canonical(v)?)))
                .collect::<Result<_, Error>>()?;
            serde_json::to_value(sorted).map_err(|_| Error::Invalid)?
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect::<Result<_, _>>()?),
        Value::Number(n) if !n.is_i64() && !n.is_u64() => return Err(Error::Invalid),
        other => other.clone(),
    })
}
pub fn digest(value: &Value) -> Result<String, Error> {
    let bytes = serde_json::to_vec(&canonical(value)?).map_err(|_| Error::Invalid)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn validate_proof(material: &Material, proof: &SealProof, now: i64) -> Result<(), Error> {
    let max_age = number(&material.registration, "max_age_seconds")?;
    if proof.seal_key.is_empty()
        || proof.seal_key.len() > 160
        || proof.seal_key.chars().any(char::is_control)
        || proof.snapshot_digest != material.snapshot_digest
        || !valid_digest(&proof.snapshot_digest)
        || proof.expires_at <= now
        || proof.expires_at > now.checked_add(max_age).ok_or(Error::Invalid)?
        || number(&material.registration, "period_end")? > now
        || material.sources.len() != proof.statements.len()
        || proof.statements.len() > 8
    {
        return Err(Error::Invalid);
    }
    let mut seen = BTreeSet::new();
    let mut identities = BTreeSet::new();
    for statement in &proof.statements {
        if !identities.insert(&statement.statement_identity_digest)
            || !seen.insert((&statement.source.namespace, &statement.source.side))
            || !material.sources.contains(&statement.source)
            || !valid_digest(&statement.statement_identity_digest)
            || !valid_digest(&statement.statement_evidence_digest)
            || matches!(
                (&statement.extent, statement.source.record_count),
                (NativeExtent::ExplicitlyEmpty, 1..) | (NativeExtent::CompleteRecords, 0)
            )
        {
            return Err(Error::Invalid);
        }
    }
    if serde_json::to_vec(proof).map_err(|_| Error::Invalid)?.len() > 8192 {
        return Err(Error::Limit);
    }
    Ok(())
}
async fn material_on(
    conn: &mut PgConnection,
    target: &str,
    policy: Policy,
) -> Result<Material, Error> {
    if target.is_empty() || target.len() > 160 {
        return Err(Error::Invalid);
    }
    #[cfg(feature = "isolated-loss-fixture")]
    let fixture_instance = if policy == Policy::IsolatedLoss {
        Some(isolated_loss::context_on(conn, target).await?)
    } else {
        None
    };
    // 与正式读取相同：身份/实例/许可先于目标，再按来源字典序持有摄取使用的 fence。
    let registration:Value=sqlx::query_scalar("SELECT CASE WHEN octet_length(to_jsonb(t)::text)<=131072 THEN (to_jsonb(t)-'low_margin'-'cache_deviation') || jsonb_build_object('low_margin',t.low_margin::text,'cache_deviation',t.cache_deviation::text) END FROM finance_read_targets t JOIN access_instance_targets a ON a.stable_key=t.target_key AND a.instance_id=t.instance_id WHERE t.target_key=$1 FOR SHARE OF t,a")
        .bind(target).fetch_optional(&mut *conn).await?.ok_or(Error::Denied)?;
    if !policy.accepts_provenance(field(&registration, "provenance")?) {
        return Err(Error::Denied);
    }
    let rows=sqlx::query("SELECT source_namespace,evidence_side FROM finance_read_sources WHERE target_key=$1 ORDER BY source_namespace COLLATE \"C\",evidence_side COLLATE \"C\" LIMIT 9 FOR SHARE")
        .bind(target).fetch_all(&mut *conn).await?;
    if rows.len() > 8 || rows.is_empty() {
        return Err(Error::Limit);
    }
    let mut sets: BTreeMap<(String, Side), Vec<Value>> = BTreeMap::new();
    for row in rows {
        let side = match row.get::<&str, _>("evidence_side") {
            "downstream" => Side::Downstream,
            "upstream" => Side::Upstream,
            _ => return Err(Error::Invalid),
        };
        sets.insert((row.try_get("source_namespace")?, side), vec![]);
    }
    if !sets.keys().any(|(_, s)| *s == Side::Downstream)
        || !sets.keys().any(|(_, s)| *s == Side::Upstream)
    {
        return Err(Error::Denied);
    }
    let namespaces: Vec<String> = sets
        .keys()
        .map(|(n, _)| n.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let instance = field(&registration, "ledger_instance_id")?;
    let generation = number(&registration, "binding_generation")?;
    let fences=sqlx::query("SELECT source_namespace,closure_epoch FROM finance_ledger_source_fences WHERE instance_id=$1 AND binding_generation=$2 AND source_namespace=ANY($3) AND authorized ORDER BY source_namespace COLLATE \"C\" FOR SHARE")
        .bind(instance).bind(generation).bind(&namespaces).fetch_all(&mut *conn).await?;
    if fences.len() != namespaces.len() {
        return Err(Error::Denied);
    }
    let fence_values:Vec<Value>=fences.into_iter().map(|r|Ok(json!({"source":r.try_get::<String,_>("source_namespace")?,"epoch":r.try_get::<i64,_>("closure_epoch")?}))).collect::<Result<_,sqlx::Error>>()?;
    let rows=sqlx::query("SELECT e.source_namespace,e.record_kind,e.stable_record_key,e.occurred_at,e.provenance,b.content->>'provenance' AS batch_provenance,b.authorization_state,b.source_verification,CASE WHEN octet_length(e.payload::text)<=32768 AND sum(octet_length(e.payload::text)::bigint) OVER ()<=2097152 THEN e.payload END payload FROM finance_ledger_events e JOIN finance_ledger_batches b ON b.id=e.batch_id WHERE e.instance_id=$1 AND e.channel_id=$2 AND e.group_id=$3 AND e.requested_model=$4 AND e.upstream_model=$5 AND e.binding_generation=$6 AND e.currency=$7 AND e.billing_unit=$8 AND e.period_start=$9 AND e.period_end=$10 AND e.payload->'data'->'scope'->>'purpose'=$11 AND e.source_namespace=ANY($12) ORDER BY e.source_namespace COLLATE \"C\",e.stable_record_key COLLATE \"C\" LIMIT 5001")
        .bind(instance).bind(field(&registration,"channel_id")?).bind(field(&registration,"group_id")?).bind(field(&registration,"requested_model")?).bind(field(&registration,"upstream_model")?).bind(generation).bind(field(&registration,"currency")?).bind(field(&registration,"billing_unit")?).bind(number(&registration,"period_start")?).bind(number(&registration,"period_end")?).bind(field(&registration,"purpose")?).bind(&namespaces).fetch_all(&mut *conn).await?;
    if rows.len() > 5000 {
        return Err(Error::Limit);
    }
    let mut records = vec![];
    let mut bytes = 0;
    for row in rows {
        #[cfg(feature = "isolated-loss-fixture")]
        if policy == Policy::IsolatedLoss
            && !policy.accepts_provenance(row.try_get("batch_provenance")?)
        {
            return Err(Error::Denied);
        }
        if !policy.accepts_provenance(row.get::<&str, _>("provenance"))
            || row.get::<&str, _>("authorization_state") != "authorized"
            || row.get::<&str, _>("source_verification") != "verified"
        {
            return Err(Error::Denied);
        }
        let payload: Value = row.try_get("payload")?;
        bytes += serde_json::to_vec(&payload)
            .map_err(|_| Error::Invalid)?
            .len();
        if bytes > 2 * 1024 * 1024 {
            return Err(Error::Limit);
        }
        let event: FinanceEvent =
            serde_json::from_value(payload.clone()).map_err(|_| Error::Invalid)?;
        let (evidence, kind, event_scope) = match &event {
            FinanceEvent::Request(v) => (&v.evidence, "request", &v.scope),
            FinanceEvent::Attempt(v) => (&v.evidence, "attempt", &v.scope),
            FinanceEvent::Coverage(v) => (&v.evidence, "coverage", &v.scope),
            FinanceEvent::Bill(v) => (&v.evidence, "bill", &v.scope),
        };
        if event_scope.instance_id != instance
            || event_scope.binding_generation != generation as u64
            || event_scope.channel_id != field(&registration, "channel_id")?
            || event_scope.group_id != field(&registration, "group_id")?
            || event_scope.model != field(&registration, "requested_model")?
            || event_scope.purpose != field(&registration, "purpose")?
            || event_scope.window.start != number(&registration, "period_start")?
            || event_scope.window.end != number(&registration, "period_end")?
            || serde_json::to_value(&event_scope.unit).map_err(|_| Error::Invalid)?
                != registration["billing_unit"]
        {
            return Err(Error::Invalid);
        }
        let namespace: String = row.try_get("source_namespace")?;
        let stable_key: String = row.try_get("stable_record_key")?;
        if evidence.source != namespace
            || format!("{:?}:{}", evidence.side, evidence.record_id) != stable_key
            || evidence.instance_id != instance
            || evidence.binding_generation != generation as u64
            || kind != row.get::<&str, _>("record_kind")
        {
            return Err(Error::Invalid);
        }
        let record = json!({"source":namespace,"key":stable_key,"kind":kind,"occurred_at":row.try_get::<i64,_>("occurred_at")?,"payload":payload});
        sets.get_mut(&(evidence.source.clone(), evidence.side.clone()))
            .ok_or(Error::Denied)?
            .push(record.clone());
        records.push(record);
    }
    let sources: Vec<SourceSet> = sets
        .into_iter()
        .map(|((namespace, side), records)| {
            Ok(SourceSet {
                namespace,
                side,
                records_digest: digest(&json!(records))?,
                record_count: records.len(),
            })
        })
        .collect::<Result<_, Error>>()?;
    let snapshot_digest = digest(
        &json!({"format":policy.format(),"registration":registration,"sources":sources,"fences":fence_values,"records":records}),
    )?;
    let material = Material {
        target_key: target.into(),
        registration,
        snapshot_digest,
        sources,
        records,
    };
    #[cfg(feature = "isolated-loss-fixture")]
    if let Some(instance) = fixture_instance {
        isolated_loss::check_material(&material, instance)?;
    }
    Ok(material)
}
/// 只能在现有当前身份/读许可 resolve 之后、同一个事务里调用；不提供浏览器直接入口。
/// 不存在或失效的证明只降低完整性，保留原有已知小计。
pub async fn current_seal_on(conn: &mut PgConnection, target: &str) -> Result<bool, Error> {
    current_seal_with_policy(conn, target, Policy::Native).await
}
async fn current_seal_with_policy(
    conn: &mut PgConnection,
    target: &str,
    policy: Policy,
) -> Result<bool, Error> {
    let material = match material_on(conn, target, policy).await {
        Ok(m) => m,
        Err(Error::Denied | Error::Invalid | Error::Limit) if policy == Policy::Native => {
            return Ok(false);
        }
        Err(e) => return Err(e),
    };
    let now: i64 =
        sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
            .fetch_one(&mut *conn)
            .await?;
    let proof:Option<Value>=sqlx::query_scalar("SELECT proof FROM finance_window_seals WHERE target_key=$1 AND snapshot_digest=$2 AND expires_at>$3 ORDER BY expires_at DESC,seal_key COLLATE \"C\" LIMIT 1")
        .bind(target).bind(&material.snapshot_digest).bind(now).fetch_optional(conn).await?;
    let Some(proof) = proof else { return Ok(false) };
    let proof: SealProof = serde_json::from_value(proof).map_err(|_| Error::Invalid)?;
    #[cfg(feature = "isolated-loss-fixture")]
    if policy == Policy::IsolatedLoss {
        isolated_loss::check_proof(&material, &proof)?;
    }
    Ok(validate_proof(&material, &proof, now).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_provenance_policy_remains_observed_only() {
        assert!(Policy::Native.accepts_provenance("observed"));
        for value in ["synthetic", "Observed", "", "unknown"] {
            assert!(!Policy::Native.accepts_provenance(value));
        }
        assert_eq!(Policy::Native.format(), "finance.native.window.v1");
    }
    fn fixture() -> (Material, SealProof) {
        let sources = vec![
            SourceSet {
                namespace: "native_down".into(),
                side: Side::Downstream,
                records_digest: "a".repeat(64),
                record_count: 1,
            },
            SourceSet {
                namespace: "native_up".into(),
                side: Side::Upstream,
                records_digest: digest(&json!([])).unwrap(),
                record_count: 0,
            },
        ];
        let material = Material {
            target_key: "target".into(),
            registration: json!({"period_end":100,"max_age_seconds":1000}),
            snapshot_digest: "c".repeat(64),
            records: vec![],
            sources: sources.clone(),
        };
        let statements = sources
            .into_iter()
            .enumerate()
            .map(|(i, source)| NativeStatement {
                extent: if source.record_count == 0 {
                    NativeExtent::ExplicitlyEmpty
                } else {
                    NativeExtent::CompleteRecords
                },
                source,
                statement_identity_digest: format!("{:064x}", i + 1),
                statement_evidence_digest: "b".repeat(64),
            })
            .collect();
        let proof = SealProof {
            seal_key: "seal".into(),
            snapshot_digest: material.snapshot_digest.clone(),
            expires_at: 500,
            statements,
        };
        (material, proof)
    }
    #[test]
    fn canonical_digest_preserves_values_and_ignores_object_order() {
        let a: Value = serde_json::from_str(r#"{"b":2,"a":{"z":"0","c":1}}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"a":{"c":1,"z":"0"},"b":2}"#).unwrap();
        assert_eq!(digest(&a), digest(&b));
        assert_ne!(
            digest(&json!({"amount":"0"})),
            digest(&json!({"amount":null}))
        );
        assert!(digest(&json!({"amount":0.1})).is_err());
        assert_ne!(digest(&json!([1, 2])), digest(&json!([2, 1])));
    }
    #[test]
    fn exact_sources_explicit_empty_and_expiry_are_required() {
        let (m, p) = fixture();
        assert_eq!(validate_proof(&m, &p, 200), Ok(()));
        for mutate in 0..9 {
            let mut bad = p.clone();
            match mutate {
                0 => {
                    bad.statements.pop();
                }
                1 => bad.statements[1].extent = NativeExtent::CompleteRecords,
                2 => bad.statements[0].extent = NativeExtent::ExplicitlyEmpty,
                3 => bad.statements[0].source.namespace = "aggregate".into(),
                4 => bad.statements[0].source.records_digest = "0".repeat(64),
                5 => bad.snapshot_digest = "0".repeat(64),
                6 => bad.expires_at = 200,
                7 => {
                    bad.statements[1].statement_identity_digest =
                        bad.statements[0].statement_identity_digest.clone()
                }
                _ => bad.statements[0].statement_evidence_digest = "timestamp-complete".into(),
            }
            assert!(validate_proof(&m, &bad, 200).is_err(), "{mutate}");
        }
        assert!(validate_proof(&m, &p, 50).is_err());
    }
    #[test]
    fn final_commit_boundary_rejects_exact_expiry_actor_change_and_non_admin() {
        let (material, proof) = fixture();
        // 前置判定通过不代替INSERT/重放返回后的数据库时间判定。
        assert_eq!(validate_proof(&material, &proof, 200), Ok(()));
        for now in [proof.expires_at - 1, proof.expires_at, proof.expires_at + 1] {
            assert_eq!(
                validate_commit_boundary(&material, &proof, 7, 7, Role::Administrator, now),
                if now < proof.expires_at {
                    Ok(())
                } else {
                    Err(Error::Invalid)
                }
            );
        }
        assert_eq!(
            validate_commit_boundary(&material, &proof, 7, 8, Role::Administrator, 200),
            Err(Error::Denied)
        );
        assert_eq!(
            validate_commit_boundary(&material, &proof, 7, 7, Role::Reader, 200),
            Err(Error::Denied)
        );
    }
    #[tokio::test]
    async fn verifier_completion_must_precede_fresh_persistence_clock() {
        use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
        struct AdvancingVerifier<'a> {
            clock: &'a AtomicI64,
            finish: i64,
            calls: &'a AtomicUsize,
        }
        impl NativeStatementVerifier for AdvancingVerifier<'_> {
            fn verifier_id(&self) -> &str {
                "local_clock_fixture"
            }
            fn verify(&self, _: &Material, _: &SealProof) -> Result<(), Error> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.clock.store(self.finish, Ordering::SeqCst);
                Ok(())
            }
        }
        let (m, p) = fixture();
        for finish in [p.expires_at - 1, p.expires_at, p.expires_at + 1] {
            let clock = AtomicI64::new(200);
            let calls = AtomicUsize::new(0);
            let writes = AtomicUsize::new(0);
            let verifier = AdvancingVerifier {
                clock: &clock,
                finish,
                calls: &calls,
            };
            assert_eq!(validate_proof(&m, &p, clock.load(Ordering::SeqCst)), Ok(()));
            let result = async {
                let actor = verify_at_persistence_boundary(&m, &p, &verifier, async {
                    Ok((7, clock.load(Ordering::SeqCst)))
                })
                .await?;
                // 与实际写路径相同：门禁返回之前不能触达持久化步骤。
                writes.fetch_add(1, Ordering::SeqCst);
                Ok::<_, Error>(actor)
            }
            .await;
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            if finish < p.expires_at {
                assert_eq!(result, Ok(7));
                assert_eq!(writes.load(Ordering::SeqCst), 1);
            } else {
                assert_eq!(result, Err(Error::Invalid));
                assert_eq!(writes.load(Ordering::SeqCst), 0);
            }
        }
    }
}
