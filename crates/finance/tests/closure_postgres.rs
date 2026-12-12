#![cfg(feature = "postgres-integration")]
//! 仅隔离数据库的自造账单声明；精确匹配预先冻结的声明摘要，禁止生产安装。
use api_manger_access::{Access, Secret, authorization::RequestIdentity, postgres::PostgresStore};
use api_manger_finance::{closure::*, ledger::*, *};
use chrono::Utc;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
#[path = "closure_postgres/expiry.rs"]
mod expiry;
struct FixtureVerifier {
    expected: SealProof,
}
impl NativeStatementVerifier for FixtureVerifier {
    fn verifier_id(&self) -> &str {
        "isolated_native_statement"
    }
    fn verify(&self, m: &Material, p: &SealProof) -> Result<(), closure::Error> {
        if p == &self.expected && p.snapshot_digest == m.snapshot_digest {
            Ok(())
        } else {
            Err(closure::Error::Denied)
        }
    }
}
struct CountingVerifier {
    inner: FixtureVerifier,
    calls: Arc<AtomicUsize>,
}
impl NativeStatementVerifier for CountingVerifier {
    fn verifier_id(&self) -> &str {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.verifier_id()
    }
    fn verify(&self, m: &Material, p: &SealProof) -> Result<(), closure::Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.verify(m, p)
    }
}
async fn fingerprint(pool: &PgPool) -> serde_json::Value {
    sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(s) ORDER BY token_digest) FROM access_sessions s),(SELECT count(*) FROM access_business_audit),(SELECT count(*) FROM finance_window_seals),(SELECT count(*) FROM finance_ledger_events))")
        .fetch_one(pool).await.unwrap()
}
struct LedgerFixture;
impl TrustedBillSource for LedgerFixture {
    fn verify(&self, _: &Batch) -> Result<(), ledger::Error> {
        Ok(())
    }
}
fn proof(m: &Material, key: &str) -> SealProof {
    SealProof {
        seal_key: key.into(),
        snapshot_digest: m.snapshot_digest.clone(),
        expires_at: Utc::now().timestamp() + 600,
        statements: m
            .sources
            .iter()
            .enumerate()
            .map(|(i, s)| NativeStatement {
                source: s.clone(),
                statement_identity_digest: format!("{:064x}", i + 1),
                statement_evidence_digest: "b".repeat(64),
                extent: if s.record_count == 0 {
                    NativeExtent::ExplicitlyEmpty
                } else {
                    NativeExtent::CompleteRecords
                },
            })
            .collect(),
    }
}
fn signed_verifier(m: &Material, proof: &SealProof) -> closure::signed::SignedStatements {
    use closure::signed::{PinnedSources, SCHEMA, SourceSignature, TrustedSource, signing_message};
    let keys: Vec<_> = m
        .sources
        .iter()
        .enumerate()
        .map(|(i, source)| {
            let key = Ed25519KeyPair::from_seed_unchecked(&[51 + i as u8; 32]).unwrap();
            (source.clone(), key)
        })
        .collect();
    let trusted = keys
        .iter()
        .map(|(source, key)| {
            TrustedSource::install(
                &source.namespace,
                source.side.clone(),
                key.public_key().as_ref().try_into().unwrap(),
                source.record_count == 0,
            )
            .unwrap()
        })
        .collect();
    let pins = Arc::new(PinnedSources::install(&m.target_key, &m.registration, trusted).unwrap());
    let signatures = proof
        .statements
        .iter()
        .map(|statement| {
            let (_, key) = keys
                .iter()
                .find(|(source, _)| source == &statement.source)
                .unwrap();
            let message = signing_message(
                m,
                proof,
                &statement.source.namespace,
                &statement.source.side,
            )
            .unwrap();
            SourceSignature::new(
                &statement.source.namespace,
                statement.source.side.clone(),
                key.sign(&message).as_ref(),
            )
            .unwrap()
        })
        .collect();
    pins.receipt(SCHEMA, signatures).unwrap()
}
async fn current(pool: &PgPool, target: &str) -> bool {
    let mut tx = pool.begin().await.unwrap();
    let result = current_seal_on(&mut tx, target).await.unwrap();
    tx.rollback().await.unwrap();
    result
}
async fn registration(pool: &PgPool, instance: i64, target: &str, purpose: &str, end: i64) {
    sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
        .bind(target)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) VALUES($1,$2,'ledger','channel','group','model','upstream',$3,1,'image','CNY',100,$4,1,'observed',3600,'[]')")
        .bind(target).bind(instance).bind(purpose).bind(end).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES($1,'native_a','downstream'),($1,'native_b','upstream')").bind(target).execute(pool).await.unwrap();
}
#[tokio::test]
async fn native_closure_schema_replay_scope_epoch_empty_and_late_records() {
    let url = std::env::var("DATABASE_URL").expect("仅显式隔离PG配置");
    let root = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    let schema = format!(
        "native_closure_{}",
        Utc::now().timestamp_nanos_opt().unwrap()
    );
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&root)
        .await
        .unwrap();
    let options = root
        .connect_options()
        .as_ref()
        .clone()
        .options([("search_path", schema.as_str())]);
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .unwrap();
    let tested = pool.clone();
    let outcome = tokio::task::LocalSet::new()
        .run_until(async move {
            tokio::task::spawn_local(async move {
                tokio::time::timeout(std::time::Duration::from_secs(45), exercise(tested))
                    .await
                    .unwrap()
            })
            .await
        })
        .await;
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await
        .unwrap();
    root.close().await;
    outcome.unwrap();
}
async fn exercise(pool: PgPool) {
    let mut old = sqlx::migrate!("../../migrations");
    old.migrations = Cow::Owned(
        old.iter()
            .filter(|m| m.version < 202612070222)
            .cloned()
            .collect(),
    );
    old.run(&pool).await.unwrap();
    sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
    sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
    let access = Access::new(PostgresStore::new(pool.clone()));
    let secret = Secret::new("isolated-native-statement-fixture-2026".into());
    let actor = access
        .initialize("native.fixture", secret.clone())
        .await
        .unwrap();
    let token = access.login("native.fixture", secret).await.unwrap();
    let identity = RequestIdentity::from_cookie(token.as_str()).unwrap();
    let instance: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('fixture') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(actor)
        .bind(instance)
        .execute(&pool)
        .await
        .unwrap();
    registration(&pool, instance, "one", "chat", 200).await;
    registration(&pool, instance, "wrong-purpose", "image", 200).await;
    registration(&pool, instance, "wrong-window", "chat", 201).await;
    for source in ["native_a", "native_b"] {
        sqlx::query("INSERT INTO finance_ledger_source_fences(source_namespace,instance_id,binding_generation,authorized) VALUES($1,'ledger',1,true)").bind(source).execute(&pool).await.unwrap();
    }
    assert!(
        sqlx::query("DELETE FROM finance_ledger_source_fences WHERE source_namespace='native_a'")
            .execute(&pool)
            .await
            .is_err()
    );
    // 让误用 instance(Configure) 的活动刷新在指纹中可见。
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '2 minutes' WHERE actor_id=$1")
        .bind(actor).execute(&pool).await.unwrap();
    let before_prepare = fingerprint(&pool).await;
    let material = prepare(&pool, &identity, "one").await.unwrap();
    let original = proof(&material, "first");
    assert!(!current(&pool, "one").await);
    assert_eq!(
        before_prepare,
        fingerprint(&pool).await,
        "只有Read仍可预备且不刷新会话"
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = ClosureWriter::new(
        pool.clone(),
        Some(Arc::new(CountingVerifier {
            inner: FixtureVerifier {
                expected: original.clone(),
            },
            calls: calls.clone(),
        })),
    );
    assert_eq!(
        counted.seal(&identity, "one", &original).await,
        Err(closure::Error::Denied)
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "无写许可不能调用验真器的任何方法"
    );
    assert_eq!(
        before_prepare,
        fingerprint(&pool).await,
        "被拒绝无持久化或会话活动"
    );
    let other: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('unrelated fixture') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')",
    )
    .bind(actor)
    .bind(other)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        counted.seal(&identity, "one", &original).await,
        Err(closure::Error::Denied)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(before_prepare, fingerprint(&pool).await);
    sqlx::query(
        "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')",
    )
    .bind(actor)
    .bind(instance)
    .execute(&pool)
    .await
    .unwrap();

    assert!(!current(&pool, "one").await);
    assert_eq!(
        ClosureWriter::new(pool.clone(), None)
            .seal(&identity, "one", &original)
            .await,
        Err(closure::Error::Disabled)
    );
    let writer = ClosureWriter::new(
        pool.clone(),
        Some(Arc::new(signed_verifier(&material, &original))),
    );
    for change in 0..5 {
        let mut bad = original.clone();
        match change {
            0 => {
                bad.statements.pop();
            }
            1 => bad.statements[0].source.namespace = "aggregate".into(),
            2 => bad.statements[0].source.records_digest = "d".repeat(64),
            3 => bad.statements[0].extent = NativeExtent::CompleteRecords,
            _ => bad.statements[0].statement_evidence_digest = "e".repeat(64),
        };
        assert!(writer.seal(&identity, "one", &bad).await.is_err());
    }
    let (a, b) = tokio::join!(
        writer.seal(&identity, "one", &original),
        writer.seal(&identity, "one", &original)
    );
    a.unwrap();
    b.unwrap();
    assert!(current(&pool, "one").await);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM finance_window_seals")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    // 撤Configure只阻止新写入，不撤Read，也不隐藏仍有效的封窗。
    sqlx::query(
        "DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='configure'",
    )
    .bind(actor)
    .bind(instance)
    .execute(&pool)
    .await
    .unwrap();
    let before_denied = fingerprint(&pool).await;
    let mut next = original.clone();
    next.seal_key = "denied-new-seal".into();
    let denied_calls = Arc::new(AtomicUsize::new(0));
    let denied_writer = ClosureWriter::new(
        pool.clone(),
        Some(Arc::new(CountingVerifier {
            inner: FixtureVerifier {
                expected: next.clone(),
            },
            calls: denied_calls.clone(),
        })),
    );
    assert_eq!(
        denied_writer.seal(&identity, "one", &next).await,
        Err(closure::Error::Denied)
    );
    assert_eq!(denied_calls.load(Ordering::SeqCst), 0);
    assert!(current(&pool, "one").await);
    assert_eq!(
        prepare(&pool, &identity, "one")
            .await
            .unwrap()
            .snapshot_digest,
        material.snapshot_digest
    );
    assert_eq!(before_denied, fingerprint(&pool).await);
    sqlx::query(
        "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')",
    )
    .bind(actor)
    .bind(instance)
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        writer
            .seal(&identity, "wrong-purpose", &original)
            .await
            .is_err()
    );
    assert!(
        writer
            .seal(&identity, "wrong-window", &original)
            .await
            .is_err()
    );
    let mut collision = original.clone();
    collision.statements[0].statement_evidence_digest = "f".repeat(64);
    let collision_writer = ClosureWriter::new(
        pool.clone(),
        Some(Arc::new(FixtureVerifier {
            expected: collision.clone(),
        })),
    );
    assert_eq!(
        collision_writer.seal(&identity, "one", &collision).await,
        Err(closure::Error::Conflict)
    );
    assert!(
        sqlx::query("UPDATE finance_window_seals SET expires_at=0")
            .execute(&pool)
            .await
            .is_err()
    );
    sqlx::query("UPDATE finance_ledger_source_fences SET authorized=false WHERE source_namespace='native_a'").execute(&pool).await.unwrap();
    assert!(!current(&pool, "one").await);
    sqlx::query(
        "UPDATE finance_ledger_source_fences SET authorized=true WHERE source_namespace='native_a'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(!current(&pool, "one").await);
    let material = prepare(&pool, &identity, "one").await.unwrap();
    assert_ne!(material.snapshot_digest, original.snapshot_digest);
    let fresh = proof(&material, "after-regrant");
    ClosureWriter::new(
        pool.clone(),
        Some(Arc::new(FixtureVerifier {
            expected: fresh.clone(),
        })),
    )
    .seal(&identity, "one", &fresh)
    .await
    .unwrap();
    assert!(current(&pool, "one").await);
    let request = Request {
        evidence: Evidence {
            side: Side::Downstream,
            source: "native_a".into(),
            instance_id: "ledger".into(),
            binding_generation: 1,
            record_id: "late-zero".into(),
        },
        scope: Scope {
            instance_id: "ledger".into(),
            binding_generation: 1,
            channel_id: "channel".into(),
            group_id: "group".into(),
            model: "model".into(),
            purpose: "chat".into(),
            unit: Unit::Image,
            window: Window {
                start: 100,
                end: 200,
            },
        },
        rule: Version {
            id: "rule".into(),
            revision: 1,
        },
        authorized: true,
        final_revenue: Some(Money {
            amount: 0.into(),
            currency: Some("CNY".into()),
            fx: None,
        }),
        meter: Meter {
            input_basis: InputBasis::Exclusive,
            items: vec![Usage {
                component: Component::Image,
                quantity: 1.into(),
            }],
        },
    };
    let batch = Batch {
        stable_key: "late".into(),
        source_namespace: "native_a".into(),
        scope: request.scope.clone(),
        upstream_model: "upstream".into(),
        currency: "CNY".into(),
        watermark_start: 100,
        watermark_end: 200,
        frozen_at: 200,
        authorization: AuthorizationState::Authorized,
        provenance: Provenance::Observed,
        events: vec![FinanceEvent::Request(request)],
    };
    Ledger::new(pool.clone())
        .ingest(&batch, &LedgerFixture)
        .await
        .unwrap();
    assert!(!current(&pool, "one").await);
    let late_material = prepare(&pool, &identity, "one").await.unwrap();
    assert_eq!(late_material.sources[0].record_count, 1);
    assert_eq!(
        late_material.records[0]["payload"]["data"]["final_revenue"]["amount"],
        json!("0")
    );
    let before = digest(&json!(late_material.records)).unwrap();
    Ledger::new(pool.clone())
        .ingest(&batch, &LedgerFixture)
        .await
        .unwrap();
    assert_eq!(
        before,
        digest(&json!(
            prepare(&pool, &identity, "one").await.unwrap().records
        ))
        .unwrap()
    );
    sqlx::query("INSERT INTO finance_ledger_source_fences(source_namespace,instance_id,binding_generation,authorized) VALUES('third','ledger',1,true)").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES('one','third','upstream')").execute(&pool).await.unwrap();
    assert_eq!(
        prepare(&pool, &identity, "one")
            .await
            .unwrap()
            .sources
            .len(),
        3
    );
    assert!(!current(&pool, "one").await);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM finance_window_seals")
            .fetch_one(&pool)
            .await
            .unwrap(),
        2
    );
    expiry::insert_wait_and_expired_replay(&pool, &identity).await;
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    assert!(prepare(&pool, &identity, "one").await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM finance_window_seals")
            .fetch_one(&pool)
            .await
            .unwrap(),
        3
    );
}
