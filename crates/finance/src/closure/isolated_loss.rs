//! 固定 M2 合成亏损夹具：仅非默认隔离特性可编译，无任意来源安装入口。
use super::{
    self as closure, ClosureWriter, Material, NativeExtent, NativeStatement,
    NativeStatementVerifier, SealProof, SourceSet,
};
use crate::{
    Attempt, AttemptCoverage, Bill, BillState, BillingRule, Charge, Component, CoverageState,
    Evidence, InputBasis, Meter, Money, Outcome, Provenance, Rate, Request, Scope, Side, Unit,
    Usage, Version, Window,
    home::{Basis, Namespace, Registration},
    ledger::{self, AuthorizationState, Batch, FinanceEvent, TrustedBillSource},
};
use api_manger_access::{Permission, Secret, authorization::RequestIdentity};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sqlx::{
    ConnectOptions, PgConnection, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use std::{str::FromStr, sync::Arc, time::Duration};

pub const TARGET: &str = "m2-reconciled-loss";
pub const SOURCE: &str = "m2-loss-fixture";
pub const LEDGER: &str = "m2-loss-ledger";
const FAILURE: &str = "隔离合成财务能力拒绝";
type Result<T> = std::result::Result<T, &'static str>;

/// 只能从严格隔离配置构造，连接池不接受调用方替换，也不接受任意目标或 verifier。
#[derive(Clone)]
pub struct Capability {
    pool: PgPool,
}
impl Capability {
    pub fn from_env() -> Result<Self> {
        let options = configuration(|key| std::env::var(key).ok())?;
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .min_connections(0)
            .acquire_timeout(Duration::from_secs(2))
            .connect_lazy_with(options);
        Ok(Self { pool })
    }
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn validate_database(&self) -> Result<()> {
        // 回环约束在自建连接池的 URL；PG 服务容器内部地址不能当作宿主连接地址。
        let actual: ActualContext = tokio::time::timeout(Duration::from_secs(3),
            sqlx::query_as("SELECT current_database()::text AS database_name,session_user::text AS session_role,current_user::text AS current_role,inet_server_port() AS server_port,EXISTS(SELECT 1 FROM pg_stat_ssl WHERE pid=pg_backend_pid() AND ssl) AS ssl,1::bigint AS instance_id")
                .fetch_one(&self.pool)).await.map_err(|_| FAILURE)?.map_err(|_| FAILURE)?;
        if actual.permits(TARGET) {
            Ok(())
        } else {
            Err(FAILURE)
        }
    }

    pub async fn prepare(
        &self,
        identity: &RequestIdentity,
    ) -> std::result::Result<Material, closure::Error> {
        closure::prepare_with_policy(&self.pool, identity, TARGET, closure::Policy::IsolatedLoss)
            .await
    }

    pub async fn seal(
        &self,
        identity: &RequestIdentity,
    ) -> std::result::Result<(), closure::Error> {
        let material = self.prepare(identity).await?;
        let instance = material.registration["instance_id"]
            .as_i64()
            .ok_or(closure::Error::Denied)?;
        // 使用同一数据库的时钟，避免宿主与 PG 时钟差导致有效期不一致。
        let now: i64 =
            sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
                .fetch_one(&self.pool)
                .await?;
        let verifier = FixedStatement::new(
            instance,
            material.registration,
            now.checked_add(600).ok_or(closure::Error::Invalid)?,
        )
        .map_err(|_| closure::Error::Denied)?;
        let proof = verifier.proof.clone();
        ClosureWriter {
            pool: self.pool.clone(),
            verifier: Some(Arc::new(verifier)),
            policy: closure::Policy::IsolatedLoss,
        }
        .seal(identity, TARGET, &proof)
        .await
    }

    /// 固定账单验真器不对外暴露；摄取也必须持有隔离上下文及当前管理员读写许可。
    pub async fn ingest(
        &self,
        identity: &RequestIdentity,
    ) -> std::result::Result<(), closure::Error> {
        let mut permit = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *permit)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='4s'")
            .execute(&mut *permit)
            .await?;
        let instance = closure::authorize(&mut permit, identity, TARGET).await?;
        let actor = identity
            .lock(&mut permit)
            .await
            .map_err(|_| closure::Error::Denied)?;
        if actor.login != "m2_admin" {
            return Err(closure::Error::Denied);
        }
        identity
            .instance(&mut permit, instance, Permission::Configure)
            .await
            .map_err(|_| closure::Error::Denied)?;
        if context_on(&mut permit, TARGET).await? != instance {
            return Err(closure::Error::Denied);
        }
        ledger::Ledger::new(self.pool.clone())
            .ingest(&batch(), &FixedBillSource)
            .await
            .map_err(|_| closure::Error::Denied)?;
        permit.commit().await?;
        Ok(())
    }

    pub async fn current_seal_on(
        &self,
        conn: &mut PgConnection,
        identity: &RequestIdentity,
        target: &str,
    ) -> std::result::Result<bool, closure::Error> {
        if target != TARGET {
            return Err(closure::Error::Denied);
        }
        // 不自报身份；与正式读取一样，在调用方事务内重新持有当前读许可。
        identity
            .target(conn, target, Permission::Read)
            .await
            .map_err(|_| closure::Error::Denied)?;
        closure::current_seal_with_policy(conn, target, closure::Policy::IsolatedLoss).await
    }
}

fn configuration(mut read: impl FnMut(&str) -> Option<String>) -> Result<PgConnectOptions> {
    if read("GITHUB_ACTIONS").as_deref() != Some("true")
        || read("M2_ISOLATED_FIXTURE").as_deref() != Some("1")
        || read("RUNNER_ENVIRONMENT").as_deref() != Some("github-hosted")
        || !read("GITHUB_RUN_ID").is_some_and(|s| {
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && s.bytes().any(|b| b != b'0')
        })
        || !read("GITHUB_SHA").is_some_and(|s| {
            s.len() == 40
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        || read("HTTP_ADDR").as_deref() != Some("127.0.0.1:8080")
        || read("AUTH_ORIGIN").as_deref() != Some("http://127.0.0.1:8080")
        || read("AUTH_INSECURE_LOOPBACK").as_deref() != Some("1")
    {
        return Err(FAILURE);
    }
    for key in [
        "PGHOSTADDR",
        "PGHOST",
        "PGPORT",
        "PGUSER",
        "PGPASSWORD",
        "PGDATABASE",
        "PGOPTIONS",
        "PGSSLMODE",
        "PGSSLROOTCERT",
        "PGSSLCERT",
        "PGSSLKEY",
        "PGAPPNAME",
        "PGPASSFILE",
        "PGSERVICE",
        "PGSERVICEFILE",
    ] {
        if read(key).is_some() {
            return Err(FAILURE);
        }
    }
    let raw = Secret::new(read("DATABASE_URL").ok_or(FAILURE)?);
    // 固定合成回环 URL 的更窄子集；禁止编码、查询串、片段、socket、主机/角色覆盖。
    let rest = raw
        .strip_prefix("postgres://m2_fixture:")
        .or_else(|| raw.strip_prefix("postgresql://m2_fixture:"))
        .ok_or(FAILURE)?;
    let secret = rest
        .strip_suffix("@127.0.0.1:5432/m2_fixture")
        .ok_or(FAILURE)?;
    if secret.is_empty()
        || !secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err(FAILURE);
    }
    Ok(PgConnectOptions::from_str(&raw)
        .map_err(|_| FAILURE)?
        .ssl_mode(PgSslMode::Disable)
        .disable_statement_logging())
}

#[derive(sqlx::FromRow)]
struct ActualContext {
    database_name: String,
    session_role: String,
    current_role: String,
    server_port: i32,
    ssl: bool,
    instance_id: i64,
}
impl ActualContext {
    fn permits(&self, target: &str) -> bool {
        target == TARGET
            && self.database_name == "m2_fixture"
            && self.session_role == "m2_fixture"
            && self.current_role == "m2_fixture"
            && self.server_port == 5432
            && !self.ssl
            && self.instance_id > 0
    }
}

pub(super) async fn context_on(
    conn: &mut PgConnection,
    target: &str,
) -> std::result::Result<i64, closure::Error> {
    if target != TARGET {
        return Err(closure::Error::Denied);
    }
    // 核对实际库名、角色、端口和明文状态，以及原夹具与新 selector 的同实例绑定。
    let context: ActualContext = sqlx::query_as("SELECT current_database()::text AS database_name,session_user::text AS session_role,current_user::text AS current_role,inet_server_port() AS server_port,EXISTS(SELECT 1 FROM pg_stat_ssl WHERE pid=pg_backend_pid() AND ssl) AS ssl,i.id AS instance_id FROM access_instances i JOIN access_instance_targets a ON a.instance_id=i.id AND a.stable_key='m2-fixture' JOIN finance_read_targets base ON base.target_key=a.stable_key AND base.instance_id=i.id JOIN access_instance_targets loss ON loss.instance_id=i.id AND loss.stable_key=$1 WHERE i.enabled AND i.display_name='隔离模拟实例' AND base.ledger_instance_id='m2-ledger' AND base.channel_id='m2-channel' AND base.group_id='no-downstream' AND base.requested_model='simulation/pass' AND base.upstream_model='simulation/pass' AND base.provenance='synthetic' FOR SHARE OF i,a,base,loss")
        .bind(target).fetch_optional(conn).await?.ok_or(closure::Error::Denied)?;
    if context.permits(target) {
        Ok(context.instance_id)
    } else {
        Err(closure::Error::Denied)
    }
}

pub(super) fn check_material(
    material: &Material,
    instance: i64,
) -> std::result::Result<(), closure::Error> {
    let expected = expected_material(instance, material.registration.clone())
        .map_err(|_| closure::Error::Denied)?;
    if serde_json::to_value(material).map_err(|_| closure::Error::Invalid)?
        == serde_json::to_value(expected).map_err(|_| closure::Error::Invalid)?
    {
        Ok(())
    } else {
        Err(closure::Error::Denied)
    }
}

pub(super) fn check_proof(
    material: &Material,
    proof: &SealProof,
) -> std::result::Result<(), closure::Error> {
    let instance = material.registration["instance_id"]
        .as_i64()
        .ok_or(closure::Error::Denied)?;
    FixedStatement::new(instance, material.registration.clone(), proof.expires_at)
        .map_err(|_| closure::Error::Denied)?
        .verify(material, proof)
}

fn money(amount: Decimal) -> Money {
    Money {
        amount,
        currency: Some("CNY".into()),
        fx: None,
    }
}

fn scope() -> Scope {
    Scope {
        instance_id: LEDGER.into(),
        binding_generation: 1,
        channel_id: "m2-loss-channel".into(),
        group_id: "no-downstream".into(),
        model: "simulation/pass".into(),
        purpose: "chat".into(),
        unit: Unit::MillionTokens,
        window: Window {
            start: 100,
            end: 200,
        },
    }
}

fn version() -> Version {
    Version {
        id: "m2-loss-rule".into(),
        revision: 1,
    }
}

fn evidence(id: &str, side: Side) -> Evidence {
    Evidence {
        side,
        source: SOURCE.into(),
        instance_id: LEDGER.into(),
        binding_generation: 1,
        record_id: id.into(),
    }
}

fn meter() -> Meter {
    Meter {
        input_basis: InputBasis::Exclusive,
        items: [
            (Component::InputMiss, 500_000),
            (Component::CacheRead, 250_000),
            (Component::CacheWrite, 250_000),
        ]
        .into_iter()
        .map(|(component, quantity)| Usage {
            component,
            quantity: Decimal::from(quantity),
        })
        .collect(),
    }
}

pub fn registration() -> Registration {
    let scope = scope();
    // 三个互斥组件均有估算价与基准价；每请求百万 token 的基准成本恰为 1。
    let rates: Vec<_> = [
        Component::InputMiss,
        Component::CacheRead,
        Component::CacheWrite,
    ]
    .into_iter()
    .map(|component| Rate {
        component,
        price: money(Decimal::ONE),
    })
    .collect();
    Registration {
        basis: Basis {
            scope: scope.clone(),
            upstream_model: scope.model.clone(),
            currency: "CNY".into(),
        },
        revision: 1,
        namespaces: [Side::Downstream, Side::Upstream]
            .into_iter()
            .map(|side| Namespace {
                side,
                source: SOURCE.into(),
                instance_id: LEDGER.into(),
                binding_generation: 1,
            })
            .collect(),
        // 合成来源贯穿登记、账单、封窗和返回投影，不能产生真实覆盖。
        provenance: Provenance::Synthetic,
        max_age_seconds: 3600,
        billing_rules: vec![BillingRule {
            version: version(),
            model: scope.model,
            purpose: scope.purpose,
            unit: scope.unit,
            valid: scope.window,
            estimated: rates.clone(),
            reference: rates,
        }],
        exchange_rates: vec![],
        low_margin: Decimal::new(1, 1),
        cache_deviation: Decimal::new(5, 1),
        minimum_samples: 1,
    }
}

pub fn batch() -> Batch {
    let scope = scope();
    let request = Request {
        evidence: evidence("m2-loss-request", Side::Downstream),
        scope: scope.clone(),
        rule: version(),
        authorized: true,
        final_revenue: Some(money(Decimal::from(3))),
        meter: meter(),
    };
    let attempts: Vec<_> = [
        ("m2-loss-attempt-failed", Outcome::Failed),
        ("m2-loss-attempt-success", Outcome::Success),
    ]
    .into_iter()
    .map(|(id, outcome)| Attempt {
        evidence: evidence(id, Side::Downstream),
        request: request.evidence.clone(),
        scope: scope.clone(),
        rule: version(),
        outcome,
        meter: meter(),
    })
    .collect();
    let coverage = AttemptCoverage {
        evidence: evidence("m2-loss-coverage", Side::Downstream),
        request: request.evidence.clone(),
        scope: scope.clone(),
        authorized: true,
        state: CoverageState::Complete {
            attempt_ids: attempts.iter().map(|a| a.evidence.clone()).collect(),
        },
    };
    let bills = attempts
        .iter()
        .zip(["m2-loss-bill-failed", "m2-loss-bill-success"])
        .map(|(attempt, id)| Bill {
            evidence: evidence(id, Side::Upstream),
            attempt: attempt.evidence.clone(),
            scope: scope.clone(),
            rule: version(),
            settlement_id: id.into(),
            revision: 1,
            state: BillState::Reconciled,
            complete: true,
            charges: [
                (Component::InputMiss, 125),
                (Component::CacheRead, 50),
                (Component::CacheWrite, 25),
            ]
            .into_iter()
            .map(|(component, cents)| Charge {
                component,
                money: money(Decimal::new(cents, 2)),
            })
            .collect(),
        })
        .collect::<Vec<_>>();
    Batch {
        stable_key: "m2-loss-batch".into(),
        source_namespace: SOURCE.into(),
        scope,
        upstream_model: "simulation/pass".into(),
        currency: "CNY".into(),
        watermark_start: 100,
        watermark_end: 200,
        frozen_at: 200,
        authorization: AuthorizationState::Authorized,
        provenance: Provenance::Synthetic,
        events: std::iter::once(FinanceEvent::Request(request))
            .chain(std::iter::once(FinanceEvent::Coverage(coverage)))
            .chain(attempts.into_iter().map(FinanceEvent::Attempt))
            .chain(bills.into_iter().map(FinanceEvent::Bill))
            .collect(),
    }
}

struct FixedBillSource;
impl TrustedBillSource for FixedBillSource {
    fn verify(&self, candidate: &Batch) -> std::result::Result<(), ledger::Error> {
        if candidate == &batch() {
            Ok(())
        } else {
            Err(ledger::Error::Denied)
        }
    }
}

pub fn registration_value(instance: i64) -> Value {
    let r = registration();
    let s = &r.basis.scope;
    json!({
        "target_key": TARGET, "instance_id": instance, "ledger_instance_id": s.instance_id,
        "channel_id": s.channel_id, "group_id": s.group_id, "requested_model": s.model,
        "upstream_model": r.basis.upstream_model, "purpose": s.purpose, "binding_generation": s.binding_generation,
        "billing_unit": s.unit, "currency": r.basis.currency, "period_start": s.window.start, "period_end": s.window.end,
        "registration_revision": r.revision, "provenance": r.provenance, "max_age_seconds": r.max_age_seconds,
        "billing_rules": r.billing_rules, "exchange_rates": r.exchange_rates,
        "low_margin": r.low_margin.to_string(), "cache_deviation": r.cache_deviation.to_string(), "minimum_samples": r.minimum_samples,
    })
}

/// 由固定账单重建预期逐记录集合，不把 prepare 返回的任意快照当成可信声明。
pub fn expected_material(instance: i64, registered: Value) -> Result<Material> {
    let mut contract = registered.clone();
    let created = contract
        .as_object_mut()
        .ok_or(FAILURE)?
        .remove("created_at")
        .ok_or(FAILURE)?;
    if !created.is_string() || contract != registration_value(instance) {
        return Err(FAILURE);
    }
    let mut records = Vec::new();
    let mut sides = std::collections::BTreeMap::new();
    for event in batch().events {
        let (ev, kind, at) = match &event {
            FinanceEvent::Request(r) => (&r.evidence, "request", 100),
            FinanceEvent::Coverage(r) => (&r.evidence, "coverage", 199),
            FinanceEvent::Attempt(r) => (&r.evidence, "attempt", 100),
            FinanceEvent::Bill(r) => (&r.evidence, "bill", 199),
        };
        let key = format!("{:?}:{}", ev.side, ev.record_id);
        sides.insert(key.clone(), ev.side.clone());
        records.push(json!({"source": SOURCE, "key": key, "kind": kind, "occurred_at": at, "payload": event}));
    }
    records.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
    let sources = [Side::Downstream, Side::Upstream]
        .into_iter()
        .map(|side| {
            let selected: Vec<_> = records
                .iter()
                .filter(|r| r["key"].as_str().and_then(|key| sides.get(key)) == Some(&side))
                .collect();
            Ok(SourceSet {
                namespace: SOURCE.into(),
                side,
                record_count: selected.len(),
                records_digest: closure::digest(&json!(selected)).map_err(|_| FAILURE)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let snapshot_digest = closure::digest(&json!({
        "format": "finance.isolated.loss.window.v1", "registration": registered, "sources": sources,
        "fences": [{"source": SOURCE, "epoch": 1}], "records": records,
    }))
    .map_err(|_| FAILURE)?;
    Ok(Material {
        target_key: TARGET.into(),
        registration: registered,
        snapshot_digest,
        sources,
        records,
    })
}

struct FixedStatement {
    material: Material,
    proof: SealProof,
}
impl FixedStatement {
    fn new(instance: i64, registered: Value, expires_at: i64) -> Result<Self> {
        let material = expected_material(instance, registered)?;
        let statements = material
            .sources
            .iter()
            .map(|source| {
                Ok(NativeStatement {
                    source: source.clone(),
                    extent: NativeExtent::CompleteRecords,
                    // 域分隔显式表明这是本作业合成声明，不冒充供应方签名或凭据。
                    statement_identity_digest: closure::digest(&json!([
                        "m2.isolated.synthetic.loss.identity.v1",
                        TARGET,
                        source.side
                    ]))
                    .map_err(|_| FAILURE)?,
                    statement_evidence_digest: closure::digest(&json!([
                        "m2.isolated.synthetic.loss.statement.v1",
                        material.snapshot_digest,
                        source,
                        expires_at
                    ]))
                    .map_err(|_| FAILURE)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let proof = SealProof {
            seal_key: "m2-loss-seal".into(),
            snapshot_digest: material.snapshot_digest.clone(),
            expires_at,
            statements,
        };
        Ok(Self { material, proof })
    }
}
impl NativeStatementVerifier for FixedStatement {
    fn verifier_id(&self) -> &str {
        "m2_isolated_synthetic_loss"
    }
    fn verify(
        &self,
        material: &Material,
        proof: &SealProof,
    ) -> std::result::Result<(), closure::Error> {
        let actual = serde_json::to_value(material).map_err(|_| closure::Error::Invalid)?;
        let expected = serde_json::to_value(&self.material).map_err(|_| closure::Error::Invalid)?;
        if actual == expected && proof == &self.proof {
            Ok(())
        } else {
            Err(closure::Error::Denied)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CoverageStatus, Input, MultiplierState, reconcile};

    fn environment() -> std::collections::BTreeMap<&'static str, String> {
        [
            ("GITHUB_ACTIONS", "true"),
            ("M2_ISOLATED_FIXTURE", "1"),
            ("RUNNER_ENVIRONMENT", "github-hosted"),
            ("GITHUB_RUN_ID", "123"),
            ("GITHUB_SHA", "e9cdb6ba4e4bbf20a200e40f4c0f3618ba19f576"),
            ("HTTP_ADDR", "127.0.0.1:8080"),
            ("AUTH_ORIGIN", "http://127.0.0.1:8080"),
            ("AUTH_INSECURE_LOOPBACK", "1"),
            (
                "DATABASE_URL",
                "postgres://m2_fixture:isolated-test-only@127.0.0.1:5432/m2_fixture",
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k, v.into()))
        .collect()
    }

    #[test]
    fn isolated_configuration_requires_all_context_before_database_read() {
        let env = environment();
        assert!(configuration(|key| env.get(key).cloned()).is_ok());
        for key in env.keys().filter(|key| **key != "DATABASE_URL") {
            let mut bad = env.clone();
            bad.remove(key);
            assert!(
                configuration(|read| {
                    assert_ne!(read, "DATABASE_URL");
                    bad.get(read).cloned()
                })
                .is_err()
            );
        }
        for (key, value) in [
            ("GITHUB_ACTIONS", "TRUE"),
            ("M2_ISOLATED_FIXTURE", "0"),
            ("RUNNER_ENVIRONMENT", "self-hosted"),
            ("GITHUB_RUN_ID", "0"),
            ("GITHUB_SHA", "invalid"),
            ("HTTP_ADDR", "0.0.0.0:8080"),
            ("AUTH_ORIGIN", "https://127.0.0.1:8080"),
            ("AUTH_INSECURE_LOOPBACK", "0"),
            ("PGOPTIONS", "override"),
            ("PGSSLMODE", "disable"),
            ("PGHOST", "127.0.0.1"),
        ] {
            let mut bad = env.clone();
            bad.insert(key, value.into());
            assert!(configuration(|read| bad.get(read).cloned()).is_err());
        }
        let db = &env["DATABASE_URL"];
        for raw in [
            db.replace("m2_fixture:", "postgres:"),
            db.replace("127.0.0.1", "localhost"),
            db.replace("5432", "5433"),
            format!("{db}?options=anything"),
            format!("{db}#fragment"),
            format!(" {db}"),
            db.replace("isolated-test-only", ""),
            db.replace("m2_fixture:", "%6d2_fixture:"),
        ] {
            let mut bad = env.clone();
            bad.insert("DATABASE_URL", raw);
            assert!(configuration(|read| bad.get(read).cloned()).is_err());
        }
    }

    #[test]
    fn actual_database_context_and_exact_target_are_mandatory() {
        let good = || ActualContext {
            database_name: "m2_fixture".into(),
            session_role: "m2_fixture".into(),
            current_role: "m2_fixture".into(),
            server_port: 5432,
            ssl: false,
            instance_id: 42,
        };
        assert!(good().permits(TARGET));
        assert!(!good().permits("m2-fixture"));
        for change in 0..6 {
            let mut context = good();
            match change {
                0 => context.database_name = "production".into(),
                1 => context.session_role = "postgres".into(),
                2 => context.current_role = "other".into(),
                3 => context.server_port = 5433,
                4 => context.ssl = true,
                _ => context.instance_id = 0,
            }
            assert!(!context.permits(TARGET));
        }
    }

    #[test]
    fn exact_synthetic_material_cannot_cross_native_or_accept_mixed_provenance() {
        let m = expected_material(42, registered()).expect("固定合成快照");
        assert_eq!(check_material(&m, 42), Ok(()));
        assert_eq!(check_material(&m, 43), Err(closure::Error::Denied));
        assert!(!closure::Policy::Native.accepts_provenance("synthetic"));
        assert!(closure::Policy::Native.accepts_provenance("observed"));
        assert!(closure::Policy::IsolatedLoss.accepts_provenance("synthetic"));
        assert!(!closure::Policy::IsolatedLoss.accepts_provenance("observed"));
        let mut changed = m.clone();
        changed.registration["provenance"] = json!("observed");
        assert_eq!(check_material(&changed, 42), Err(closure::Error::Denied));
        for index in 0..m.records.len() {
            let mut changed = m.clone();
            changed.records[index]["occurred_at"] = json!(101);
            assert_eq!(check_material(&changed, 42), Err(closure::Error::Denied));
        }
        let mut changed = m.clone();
        changed.records.swap(0, 1);
        assert_eq!(check_material(&changed, 42), Err(closure::Error::Denied));
        assert_ne!(
            closure::Policy::Native.format(),
            closure::Policy::IsolatedLoss.format()
        );
        let fixture = FixedStatement::new(42, registered(), 1000).expect("固定声明");
        assert!(closure::validate_proof(&fixture.material, &fixture.proof, 500).is_ok());
        assert!(closure::validate_proof(&fixture.material, &fixture.proof, 1000).is_err());
        assert_eq!(check_proof(&fixture.material, &fixture.proof), Ok(()));
    }

    fn input() -> Input {
        let r = registration();
        let b = batch();
        let mut input = Input {
            provenance: b.provenance,
            currency: b.currency,
            window: b.scope.window,
            minimum_samples: r.minimum_samples,
            low_margin: r.low_margin,
            cache_deviation: r.cache_deviation,
            rules: r.billing_rules,
            exchange_rates: r.exchange_rates,
            requests: vec![],
            attempt_coverage: vec![],
            attempts: vec![],
            bills: vec![],
        };
        for event in b.events {
            match event {
                FinanceEvent::Request(r) => input.requests.push(r),
                FinanceEvent::Coverage(c) => input.attempt_coverage.push(c),
                FinanceEvent::Attempt(a) => input.attempts.push(a),
                FinanceEvent::Bill(b) => input.bills.push(b),
            }
        }
        input
    }

    fn registered() -> Value {
        let mut value = registration_value(42);
        value["created_at"] = json!("2026-12-04T00:00:00+00:00");
        value
    }

    #[test]
    fn actual_reconcile_proves_retry_cache_loss_and_multiplier() {
        let data = input();
        assert_eq!(data.provenance, Provenance::Synthetic);
        assert_eq!(registration().provenance, Provenance::Synthetic);
        assert_eq!(
            data.attempts
                .iter()
                .map(|a| a.outcome.clone())
                .collect::<Vec<_>>(),
            vec![Outcome::Failed, Outcome::Success]
        );
        let result = reconcile(&data).expect("固定样本应可对账");
        assert_eq!(result.multiplier.real_coverage, None);
        assert_eq!(result.provenance, Provenance::Synthetic);
        assert_eq!(result.multiplier.provenance, Provenance::Synthetic);
        let projected = serde_json::to_value(&result).expect("合成报告序列化");
        assert!(
            projected["provenance"] == "synthetic"
                && projected["multiplier"]["provenance"] == "synthetic"
        );
        assert!(projected["multiplier"]["real_coverage"].is_null());
        assert!(result.issues.is_empty());
        assert_eq!((result.request_count, result.attempt_count), (1, 2));
        assert_eq!(result.revenue.total, Some(Decimal::from(3)));
        assert_eq!(result.actual_cost.total, Some(Decimal::from(4)));
        assert_eq!(result.reconciled_cost.total, Some(Decimal::from(4)));
        assert_eq!(result.estimated_cost.total, Some(Decimal::from(2)));
        assert_eq!(result.gross_profit, Some(Decimal::NEGATIVE_ONE));
        let row = &result.requests[0];
        assert_eq!(row.coverage, CoverageStatus::Complete);
        assert_eq!(row.expected_attempts, Some(2));
        assert_eq!(row.coverage_ratio, Some(Decimal::ONE));
        assert_eq!(
            row.actual_components[&Component::InputMiss],
            Decimal::new(25, 1)
        );
        assert_eq!(row.actual_components[&Component::CacheRead], Decimal::ONE);
        assert_eq!(
            row.actual_components[&Component::CacheWrite],
            Decimal::new(5, 1)
        );
        assert_eq!(row.reference_cost, Some(Decimal::ONE));
        assert_eq!(
            row.bill_evidence,
            vec![
                evidence("m2-loss-bill-failed", Side::Upstream),
                evidence("m2-loss-bill-success", Side::Upstream)
            ]
        );
        assert_eq!(result.multiplier.state, MultiplierState::Complete);
        assert_eq!(result.multiplier.minimum_samples, 1);
        assert_eq!(result.multiplier.numerator, Decimal::from(4));
        assert_eq!(result.multiplier.denominator, Decimal::ONE);
        assert_eq!(result.multiplier.value, Some(Decimal::from(4)));
        // 少一个失败尝试账单就不能声称全额成本和倍率，证明测试并非仅检查常量。
        let mut missing = data.clone();
        missing.bills.remove(0);
        let partial = reconcile(&missing).expect("缺账应产生不完整报告");
        assert_eq!(partial.actual_cost.total, None);
        assert_eq!(partial.gross_profit, None);
        assert_eq!(partial.multiplier.value, None);
    }

    #[test]
    fn batch_verifier_rejects_changed_content_even_with_same_totals() {
        let fixed = batch();
        assert_eq!(FixedBillSource.verify(&fixed), Ok(()));
        for index in 0..9 {
            let mut changed = fixed.clone();
            match index {
                0 => changed.stable_key.push('x'),
                1 => changed.source_namespace.push('x'),
                2 => changed.authorization = AuthorizationState::Revoked,
                3 => changed.provenance = Provenance::Observed,
                4 => changed.scope.binding_generation += 1,
                5 => {
                    changed.events.pop();
                }
                6 => changed.events.swap(0, 1),
                7 => {
                    if let FinanceEvent::Coverage(c) = &mut changed.events[1] {
                        c.state = CoverageState::NoBillableAttempts;
                    }
                }
                _ => {
                    if let FinanceEvent::Bill(b) = &mut changed.events[4] {
                        b.charges[0].money.amount += Decimal::new(25, 2);
                        b.charges[2].money.amount -= Decimal::new(25, 2);
                    }
                }
            }
            assert_eq!(FixedBillSource.verify(&changed), Err(ledger::Error::Denied));
        }
    }

    #[test]
    fn statement_is_bound_to_exact_material_registration_and_proof() {
        let fixed = FixedStatement::new(42, registered(), 1000).expect("固定声明");
        assert_eq!(fixed.verify(&fixed.material, &fixed.proof), Ok(()));
        assert_eq!(
            fixed
                .material
                .sources
                .iter()
                .map(|s| s.record_count)
                .collect::<Vec<_>>(),
            vec![4, 2]
        );
        for index in 0..10 {
            let mut m = fixed.material.clone();
            let mut p = fixed.proof.clone();
            match index {
                0 => m.target_key.push('x'),
                1 => m.registration["instance_id"] = json!(43),
                2 => m.registration["minimum_samples"] = json!(3),
                3 => {
                    m.records.pop();
                }
                4 => m.sources[0].records_digest = "a".repeat(64),
                5 => {
                    m.snapshot_digest = "b".repeat(64);
                    p.snapshot_digest = m.snapshot_digest.clone();
                }
                6 => p.expires_at += 1,
                7 => p.statements[0].extent = NativeExtent::ExplicitlyEmpty,
                8 => p.statements[1].statement_evidence_digest = "c".repeat(64),
                _ => p.statements[0].statement_identity_digest = "d".repeat(64),
            }
            assert_eq!(fixed.verify(&m, &p), Err(closure::Error::Denied));
        }
        for key in [
            "minimum_samples",
            "binding_generation",
            "registration_revision",
            "period_start",
            "instance_id",
        ] {
            let mut registration = registered();
            registration[key] = json!(99);
            assert!(FixedStatement::new(42, registration, 1000).is_err());
        }
        let mut registration = registered();
        registration["billing_rules"][0]["reference"][0]["price"]["amount"] = json!("2");
        assert!(FixedStatement::new(42, registration, 1000).is_err());
    }
}
