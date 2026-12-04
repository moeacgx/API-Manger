//! 只由隔离工作流编译；没有 HTTP 入口，密码仅从本次作业环境读取。
use api_manger_access::{Access, Secret, postgres::PostgresStore};
use api_manger_catalog::{Catalog, Classification, CreateSite, CreateTag, domain::QuoteInput};
use api_manger_intake::{Intake, postgres::UpdateRule};
mod credential_fixture;
#[path = "credential_fixture/seed.rs"]
mod credential_modes;
mod m2_finance_fixture {
    //! 仅供隔离 M2 作业的一次性合成亏损样本；没有生产装配或外部账单输入。
    use crate::credential_fixture::{self, Gate};
    use api_manger_access::{
        Access, Permission, Role, Secret, authorization::RequestIdentity, postgres::PostgresStore,
    };
    use api_manger_finance::{
        Attempt, AttemptCoverage, Bill, BillState, BillingRule, Charge, Component, CoverageState,
        Evidence, InputBasis, Meter, Money, Outcome, Provenance, Rate, Request, Scope, Side, Unit,
        Usage, Version, Window,
        closure::{
            self, ClosureWriter, Material, NativeExtent, NativeStatement, NativeStatementVerifier,
            SealProof, SourceSet,
        },
        home::{Basis, Namespace, Registration},
        ledger::{self, AuthorizationState, Batch, FinanceEvent, Ledger, TrustedBillSource},
    };
    use rust_decimal::Decimal;
    use serde_json::{Value, json};
    use sqlx::PgPool;
    use std::{ffi::OsString, sync::Arc, time::Duration};

    const MODE: &str = "finance-loss-seed";
    const TARGET: &str = "m2-reconciled-loss";
    const SOURCE: &str = "m2-loss-fixture";
    const LEDGER: &str = "m2-loss-ledger";
    const FAILURE: &str = "隔离合成财务种子操作失败";
    const REPLAY: &str = "隔离合成财务种子为一次性操作，已有登记或账本，拒绝重放";
    type Result<T> = std::result::Result<T, &'static str>;

    fn invocation(args: &[OsString]) -> Result<()> {
        if args.len() == 1 && args[0] == MODE {
            Ok(())
        } else {
            Err(FAILURE)
        }
    }

    pub async fn run(args: Vec<OsString>) -> Result<()> {
        // 参数与门禁必须先于密码读取、连接池创建和任何数据库读取。
        invocation(&args)?;
        let gate = Gate::from_env().map_err(|_| FAILURE)?;
        let secret = Secret::new(std::env::var("M2_FIXTURE_PASSWORD").map_err(|_| FAILURE)?);
        let pool = gate.pool().map_err(|_| FAILURE)?;
        let result = session(&pool, secret).await;
        let closed = api_manger_runtime::close_pool(&pool)
            .await
            .map_err(|_| FAILURE);
        if result == Err(REPLAY) {
            // 只输出固定拒绝原因；残留登记及账本保留在随作业销毁的 PG 中作为证据。
            eprintln!("{REPLAY}");
        }
        result?;
        closed?;
        println!("隔离合成失败重试与缓存亏损样本已封窗（非真实供应方证据）");
        Ok(())
    }

    async fn session(pool: &PgPool, secret: Secret) -> Result<()> {
        let access = Access::new(PostgresStore::new(pool.clone()));
        let token = tokio::time::timeout(Duration::from_secs(5), access.login("m2_admin", secret))
            .await
            .map_err(|_| FAILURE)?
            .map_err(|_| FAILURE)?;
        // 工作超时不包住注销；得到独立种子会话后，成功和失败均走正式注销。
        let result = tokio::time::timeout(Duration::from_secs(20), async {
            let identity = RequestIdentity::from_cookie(token.as_str()).map_err(|_| FAILURE)?;
            seed(pool, &identity).await
        })
        .await
        .map_err(|_| FAILURE)
        .and_then(std::convert::identity);
        let logout = tokio::time::timeout(Duration::from_secs(5), access.logout(token.as_str()))
            .await
            .map_err(|_| FAILURE)
            .and_then(|r| r.map_err(|_| FAILURE));
        result.and(logout)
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

    fn registration() -> Registration {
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
            // 只在此隔离二进制走正式状态机；不表示真实供应方观测或真实线上覆盖。
            provenance: Provenance::Observed,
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

    fn batch() -> Batch {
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
            provenance: Provenance::Observed,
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

    fn registration_value(instance: i64) -> Value {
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
    fn expected_material(instance: i64, registered: Value) -> Result<Material> {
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
            "format": "finance.native.window.v1", "registration": registered, "sources": sources,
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
            let expected =
                serde_json::to_value(&self.material).map_err(|_| closure::Error::Invalid)?;
            if actual == expected && proof == &self.proof {
                Ok(())
            } else {
                Err(closure::Error::Denied)
            }
        }
    }

    async fn seed(pool: &PgPool, identity: &RequestIdentity) -> Result<()> {
        let (instance, registered) = register(pool, identity).await?;
        // 在摄取事务整个生命期持有当前用户、会话、实例和读写授权锁。
        let mut permit = credential_fixture::transaction(pool, false)
            .await
            .map_err(|_| FAILURE)?;
        authorize(&mut permit, identity, instance).await?;
        Ledger::new(pool.clone())
            .ingest(&batch(), &FixedBillSource)
            .await
            .map_err(|_| FAILURE)?;
        permit.commit().await.map_err(|_| FAILURE)?;
        let verifier =
            FixedStatement::new(instance, registered, chrono::Utc::now().timestamp() + 600)?;
        let material = closure::prepare(pool, identity, TARGET)
            .await
            .map_err(|_| FAILURE)?;
        verifier
            .verify(&material, &verifier.proof)
            .map_err(|_| FAILURE)?;
        let proof = verifier.proof.clone();
        ClosureWriter::new(pool.clone(), Some(Arc::new(verifier)))
            .seal(identity, TARGET, &proof)
            .await
            .map_err(|_| FAILURE)
    }

    async fn authorize(
        conn: &mut sqlx::PgConnection,
        identity: &RequestIdentity,
        instance: i64,
    ) -> Result<()> {
        let actor = identity.lock(conn).await.map_err(|_| FAILURE)?;
        if actor.login != "m2_admin" || actor.role != Role::Administrator {
            return Err(FAILURE);
        }
        identity
            .instance(conn, instance, Permission::Read)
            .await
            .map_err(|_| FAILURE)?;
        identity
            .instance(conn, instance, Permission::Configure)
            .await
            .map_err(|_| FAILURE)
    }

    async fn register(pool: &PgPool, identity: &RequestIdentity) -> Result<(i64, Value)> {
        let mut tx = credential_fixture::transaction(pool, false)
            .await
            .map_err(|_| FAILURE)?;
        let instance = identity
            .target(&mut tx, "m2-fixture", Permission::Read)
            .await
            .map_err(|_| FAILURE)?;
        authorize(&mut tx, identity, instance).await?;
        let same: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM access_instances WHERE id=$1 AND display_name='隔离模拟实例' AND enabled)")
        .bind(instance).fetch_one(&mut *tx).await.map_err(|_| FAILURE)?;
        if !same {
            return Err(FAILURE);
        }
        // 固定选择器充当一次性占位；先检查所有专属来源/实例残留，不恢复或覆盖任何旧状态。
        let present: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM access_instance_targets WHERE stable_key=$1) OR EXISTS(SELECT 1 FROM finance_read_targets WHERE target_key=$1 OR ledger_instance_id=$2) OR EXISTS(SELECT 1 FROM finance_read_sources WHERE source_namespace=$3) OR EXISTS(SELECT 1 FROM finance_ledger_source_fences WHERE instance_id=$2 OR source_namespace=$3) OR EXISTS(SELECT 1 FROM finance_ledger_batches WHERE instance_id=$2 OR source_namespace=$3) OR EXISTS(SELECT 1 FROM finance_ledger_events WHERE instance_id=$2 OR source_namespace=$3)")
        .bind(TARGET).bind(LEDGER).bind(SOURCE).fetch_one(&mut *tx).await.map_err(|_| FAILURE)?;
        if present {
            return Err(REPLAY);
        }
        sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
            .bind(TARGET)
            .bind(instance)
            .execute(&mut *tx)
            .await
            .map_err(|_| FAILURE)?;
        let contract = registration_value(instance);
        // 使用同一构造函数绑定完整登记；数据库只补充创建时间，不用默认样本门槛。
        let registered: Value = sqlx::query_scalar("INSERT INTO finance_read_targets AS t (target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules,exchange_rates,low_margin,cache_deviation,minimum_samples) SELECT x.target_key,x.instance_id,x.ledger_instance_id,x.channel_id,x.group_id,x.requested_model,x.upstream_model,x.purpose,x.binding_generation,x.billing_unit,x.currency,x.period_start,x.period_end,x.registration_revision,x.provenance,x.max_age_seconds,x.billing_rules,x.exchange_rates,x.low_margin,x.cache_deviation,x.minimum_samples FROM jsonb_populate_record(NULL::finance_read_targets,$1) x RETURNING (to_jsonb(t)-'low_margin'-'cache_deviation') || jsonb_build_object('low_margin',t.low_margin::text,'cache_deviation',t.cache_deviation::text)")
        .bind(contract).fetch_one(&mut *tx).await.map_err(|_| FAILURE)?;
        for namespace in registration().namespaces {
            let side = match namespace.side {
                Side::Downstream => "downstream",
                Side::Upstream => "upstream",
            };
            sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES($1,$2,$3)")
            .bind(TARGET).bind(namespace.source).bind(side).execute(&mut *tx).await.map_err(|_| FAILURE)?;
        }
        expected_material(instance, registered.clone())?;
        tx.commit().await.map_err(|_| FAILURE)?;
        Ok((instance, registered))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use api_manger_finance::{CoverageStatus, Input, MultiplierState, reconcile};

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
        fn exact_mode_and_argument_count() {
            assert!(invocation(&[MODE.into()]).is_ok());
            for args in [
                vec![],
                vec!["seed".into()],
                vec!["finance-loss-seed ".into()],
                vec!["FINANCE-LOSS-SEED".into()],
                vec![MODE.into(), "extra".into()],
            ] {
                assert_eq!(invocation(&args), Err(FAILURE));
            }
        }

        #[test]
        fn actual_reconcile_proves_retry_cache_loss_and_multiplier() {
            let data = input();
            assert_eq!(
                data.attempts
                    .iter()
                    .map(|a| a.outcome.clone())
                    .collect::<Vec<_>>(),
                vec![Outcome::Failed, Outcome::Success]
            );
            let result = reconcile(&data).expect("固定样本应可对账");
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
                    3 => changed.provenance = Provenance::Synthetic,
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
}
#[tokio::main]
async fn main() -> std::process::ExitCode {
    if std::env::args()
        .nth(1)
        .as_deref()
        .is_some_and(|mode| credential_modes::is_mode(mode) || mode.starts_with("finance-"))
    {
        std::panic::set_hook(Box::new(|_| eprintln!("隔离种子操作失败")));
    }
    if run().await.is_err() {
        eprintln!("隔离种子操作失败");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "seed".into());
    if mode.starts_with("finance-") {
        return m2_finance_fixture::run(std::env::args_os().skip(1).collect())
            .await
            .map_err(Into::into);
    }
    if credential_modes::is_mode(&mode) {
        if std::env::args_os().len() != 2 {
            return Err(credential_fixture::FAILURE.into());
        }
        return credential_modes::run(&mode).await.map_err(Into::into);
    }
    if std::env::var("M2_ISOLATED_FIXTURE").as_deref() != Ok("1") {
        return Err("仅隔离作业".into());
    }
    let db = std::env::var("DATABASE_URL")?;
    let parsed = url::Url::parse(&db)?;
    if parsed.path() != "/m2_fixture" || parsed.host_str() != Some("127.0.0.1") {
        return Err("数据库不匹配".into());
    }
    let pool = api_manger_runtime::DatabaseConfig::parse(&db)?.pool();
    if mode == "approval-proof" {
        // 只读计数用于证明回放没有创建第二任务；只输出数量，不输出会话或请求正文。
        let proof: serde_json::Value = sqlx::query_scalar("SELECT jsonb_build_object('tasks',(SELECT count(*) FROM intake_binding_tasks),'versions',(SELECT count(*) FROM intake_approval_versions),'intents',(SELECT count(*) FROM downstream_binding_intents))")
            .fetch_one(&pool).await?;
        println!("{proof}");
    } else if mode == "expire" {
        sqlx::query("UPDATE catalog_sites SET authorization_state='expired',version=version+1 WHERE entry_url='https://m2-fixture.example.test'").execute(&pool).await?;
    } else if mode == "revoke" {
        sqlx::query("UPDATE access_users SET enabled=false WHERE login='m2_admin'")
            .execute(&pool)
            .await?;
    } else if mode == "restore" {
        sqlx::query("UPDATE access_users SET enabled=true,session_version=session_version+1 WHERE login='m2_admin'").execute(&pool).await?;
    } else if mode == "seed" {
        let access = Access::new(PostgresStore::new(pool.clone()));
        let actor = access
            .initialize(
                "m2_admin",
                Secret::new(std::env::var("M2_FIXTURE_PASSWORD")?),
            )
            .await
            .map_err(|_| "初始化失败")?;
        sqlx::query("INSERT INTO access_users(login,password_hash,role) SELECT 'm2_reader',password_hash,'reader' FROM access_users WHERE id=$1").bind(actor).execute(&pool).await?;
        let instance: i64 = sqlx::query_scalar(
            "INSERT INTO access_instances(display_name) VALUES('隔离模拟实例') RETURNING id",
        )
        .fetch_one(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO access_instance_targets(stable_key,instance_id) VALUES('m2-fixture',$1)",
        )
        .bind(instance)
        .execute(&pool)
        .await?;
        sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) SELECT id,$1,p FROM access_users CROSS JOIN unnest(ARRAY['read','configure']) p").bind(instance).execute(&pool).await?;
        // 仅本次隔离实例允许管理员审批；读角色不获得审批或凭据操作能力。
        sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'approve_bind')")
            .bind(actor).bind(instance).execute(&pool).await?;
        sqlx::query("INSERT INTO downstream_simulation_targets(instance_id,stable_key,group_id,enabled,allow_bind) VALUES($1,'m2-fixture','no-downstream',true,true)")
            .bind(instance).execute(&pool).await?;
        // 只登记合成读取范围，不写账单、观测或调用采集器；空证据必须保持未知。
        let rule = api_manger_finance::BillingRule {
            version: api_manger_finance::Version {
                id: "m2-rule".into(),
                revision: 1,
            },
            model: "simulation/pass".into(),
            purpose: "chat".into(),
            unit: api_manger_finance::Unit::MillionTokens,
            valid: api_manger_finance::Window {
                start: 100,
                end: 200,
            },
            estimated: vec![api_manger_finance::Rate {
                component: api_manger_finance::Component::InputMiss,
                price: api_manger_finance::Money {
                    amount: "1".parse()?,
                    currency: Some("CNY".into()),
                    fx: None,
                },
            }],
            reference: vec![],
        };
        sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) VALUES('m2-fixture',$1,'m2-ledger','m2-channel','no-downstream','simulation/pass','simulation/pass','chat',1,'million_tokens','CNY',100,200,1,'synthetic',3600,$2)")
            .bind(instance).bind(serde_json::to_value(vec![rule])?).execute(&pool).await?;
        for side in ["downstream", "upstream"] {
            sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES('m2-fixture','m2-no-observations',$1)")
                .bind(side).execute(&pool).await?;
        }
        // 两个方向共用同一来源；只登记授权栅栏，不产生账单或观测证据。
        sqlx::query("INSERT INTO finance_ledger_source_fences(source_namespace,instance_id,binding_generation,authorized) VALUES('m2-no-observations','m2-ledger',1,true)")
            .execute(&pool).await?;
        sqlx::query("INSERT INTO traffic_history_targets(target_key,instance_id,ledger_instance_id,channel_id,group_code,requested_model,upstream_model,binding_generation,source_ref,registration_revision,bucket_level,bucket_seconds,max_age_seconds,enabled) VALUES('m2-fixture',$1,'m2-ledger',7,'no-downstream','simulation/pass','simulation/pass',1,'m2-no-observations',1,'5m',300,600,true)")
            .bind(instance).execute(&pool).await?;
        let catalog = Catalog::new(pool.clone());
        let site = catalog
            .create_site(CreateSite {
                name: "隔离验收站".into(),
                entry_url: "https://m2-fixture.example.test".into(),
            })
            .await
            .map_err(|_| "站点失败")?;
        catalog
            .fixture_authorize(&site.id)
            .await
            .map_err(|_| "授权失败")?;
        // 首页只读取当前管理员收藏的合成站点，沿用正式集成夹具的精确归属。
        sqlx::query("INSERT INTO catalog_favorites(actor_id,site_id) VALUES($1,$2)")
            .bind(actor)
            .bind(&site.id)
            .execute(&pool)
            .await?;
        catalog
            .create_tag(CreateTag {
                key: "m2_fixture".into(),
                name: "隔离标签".into(),
                category_key: "codex".into(),
                description: String::new(),
                match_prompt: String::new(),
                exclude_prompt: String::new(),
            })
            .await
            .map_err(|_| "标签失败")?;
        let group = catalog
            .insert_group(&site.id, "same-group", "同一上游分组", "模拟", true)
            .await
            .map_err(|_| "分组失败")?;
        catalog
            .classify(
                &group,
                1,
                Classification {
                    category_key: Some("codex".into()),
                    tag_keys: vec!["m2_fixture".into()],
                },
            )
            .await
            .map_err(|_| "分类失败")?;
        for (key, name, nominal) in [
            ("simulation/pass", "首模型通过", "2"),
            ("simulation/expensive", "超价排除", "4"),
            ("simulation/fail", "尾模型失败", "2"),
        ] {
            let line = catalog
                .insert_line(&group, key, name, true)
                .await
                .map_err(|_| "模型失败")?;
            let quote = QuoteInput {
                nominal_multiplier: Some(nominal.parse()?),
                paid_cny: Some("1".parse()?),
                credited_usd: Some("10".parse()?),
                already_effective: false,
                currency: Some("CNY".into()),
                billing_unit: Some("token_reference".into()),
                checked_at: Some(chrono::Utc::now()),
                valid_until: Some(chrono::Utc::now() + chrono::Duration::hours(1)),
            };
            catalog
                .add_quote(&line, 1, quote)
                .await
                .map_err(|_| "报价失败")?;
        }
        let token = access
            .login(
                "m2_admin",
                Secret::new(std::env::var("M2_FIXTURE_PASSWORD")?),
            )
            .await
            .map_err(|_| "种子会话失败")?;
        let intake = Intake::authorized(
            pool.clone(),
            api_manger_access::authorization::RequestIdentity::from_cookie(token.as_str())
                .map_err(|_| "身份失败")?,
        );
        let spec = serde_json::from_value(
            serde_json::json!({"name":"隔离验收规则","tag_keys":["m2_fixture"],"match_mode":"any","max_multiplier":"0.25","plan":{"key":"m2_ci","version":1,"executor":"deterministic_simulation","rounds":3,"checks":["availability","text_authenticity"]},"target":{"instance_id":"m2-fixture","group_id":"no-downstream"}}),
        )?;
        let mut rule = intake.create(spec).await.map_err(|_| "规则失败")?;
        rule.spec.enabled = true;
        intake
            .update(
                &rule.id,
                UpdateRule {
                    expected_version: 1,
                    rule: rule.spec,
                },
            )
            .await
            .map_err(|_| "启用失败")?;
        access
            .logout(token.as_str())
            .await
            .map_err(|_| "种子退出失败")?;
    } else {
        return Err("未知种子操作".into());
    }
    pool.close().await;
    Ok(())
}
