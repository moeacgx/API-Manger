#![cfg(feature = "postgres-integration")]

use api_manger_finance::ledger::{
    AuthorizationState, Batch, CurrentReadLicense, Error, FinanceEvent, Ledger, ReadScope,
    TrustedBillSource,
};
use api_manger_finance::*;
use rust_decimal::Decimal;
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

struct Trusted;
impl TrustedBillSource for Trusted {
    fn verify(&self, _: &Batch) -> Result<(), Error> {
        Ok(())
    }
}
struct License(AtomicBool);
impl CurrentReadLicense for License {
    fn permits_current_read(&self, _: &ReadScope) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}
fn ev(source: &str, id: &str, instance: &str, side: Side) -> Evidence {
    Evidence {
        side,
        source: source.into(),
        instance_id: instance.into(),
        binding_generation: 1,
        record_id: id.into(),
    }
}
fn scope(instance: &str, channel: &str, model: &str) -> Scope {
    Scope {
        instance_id: instance.into(),
        binding_generation: 1,
        channel_id: channel.into(),
        group_id: "same-display-group".into(),
        model: model.into(),
        purpose: "chat".into(),
        unit: Unit::MillionTokens,
        window: Window {
            start: 100,
            end: 200,
        },
    }
}
fn batch(source: &str, instance: &str, channel: &str, model: &str, key: &str) -> Batch {
    let scope = scope(instance, channel, model);
    let request = ev(source, "request-1", instance, Side::Downstream);
    let attempt_failed = ev(source, "attempt-failed", instance, Side::Downstream);
    let attempt_ok = ev(source, "attempt-ok", instance, Side::Downstream);
    let rule = Version {
        id: "synthetic-rule".into(),
        revision: 1,
    };
    let meter = Meter {
        input_basis: InputBasis::Exclusive,
        items: vec![
            Usage {
                component: Component::CacheRead,
                quantity: d("1000"),
            },
            Usage {
                component: Component::InputMiss,
                quantity: d("9000"),
            },
        ],
    };
    let coverage = AttemptCoverage {
        evidence: ev(source, "coverage-1", instance, Side::Downstream),
        request: request.clone(),
        scope: scope.clone(),
        authorized: true,
        state: CoverageState::Complete {
            attempt_ids: vec![attempt_failed.clone(), attempt_ok.clone()],
        },
    };
    let failed = Attempt {
        evidence: attempt_failed.clone(),
        request: request.clone(),
        scope: scope.clone(),
        rule: rule.clone(),
        outcome: Outcome::Failed,
        meter: meter.clone(),
    };
    let success = Attempt {
        evidence: attempt_ok.clone(),
        request: request.clone(),
        scope: scope.clone(),
        rule: rule.clone(),
        outcome: Outcome::Success,
        meter,
    };
    let bill = Bill {
        evidence: ev(source, "settlement-1-r1", instance, Side::Upstream),
        attempt: attempt_failed,
        scope: scope.clone(),
        rule: rule.clone(),
        settlement_id: "settlement-1".into(),
        revision: 1,
        state: BillState::Reconciled,
        complete: true,
        charges: vec![Charge {
            component: Component::CacheRead,
            money: Money {
                amount: d("0.02"),
                currency: Some("CNY".into()),
                fx: None,
            },
        }],
    };
    let request = Request {
        evidence: request,
        scope: scope.clone(),
        rule,
        authorized: true,
        final_revenue: Some(Money {
            amount: d("1.00"),
            currency: Some("CNY".into()),
            fx: None,
        }),
        meter: Meter {
            input_basis: InputBasis::Exclusive,
            items: vec![Usage {
                component: Component::InputMiss,
                quantity: d("10000"),
            }],
        },
    };
    Batch {
        stable_key: key.into(),
        source_namespace: source.into(),
        scope,
        upstream_model: "upstream-model".into(),
        currency: "CNY".into(),
        watermark_start: 100,
        watermark_end: 200,
        frozen_at: 200,
        authorization: AuthorizationState::Authorized,
        provenance: Provenance::Synthetic,
        events: vec![
            FinanceEvent::Request(request),
            FinanceEvent::Coverage(coverage),
            FinanceEvent::Attempt(failed),
            FinanceEvent::Attempt(success),
            FinanceEvent::Bill(bill),
        ],
    }
}
fn read(instance: &str, channel: &str, model: &str) -> ReadScope {
    ReadScope {
        instance_id: instance.into(),
        channel_id: channel.into(),
        group_id: "same-display-group".into(),
        requested_model: model.into(),
        upstream_model: "upstream-model".into(),
        binding_generation: 1,
        currency: "CNY".into(),
        unit: Unit::MillionTokens,
        period: Window {
            start: 100,
            end: 200,
        },
    }
}
async fn isolated_pool() -> (PgPool, String) {
    let url = std::env::var("DATABASE_URL").expect("仅 CI 提供的合成 PostgreSQL 凭据");
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    let schema = format!(
        "finance_test_{}",
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap()
            .unsigned_abs()
    );
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
    let options = PgPoolOptions::new().max_connections(5).after_connect({
        let schema = schema.clone();
        move |conn, _| {
            let sql = format!("SET search_path TO {schema}");
            Box::pin(async move {
                sqlx::query(&sql).execute(conn).await?;
                Ok(())
            })
        }
    });
    let pool = options.connect(&url).await.unwrap();
    let all = sqlx::migrate!("../../migrations");
    let mut old = sqlx::migrate!("../../migrations");
    old.migrations = std::borrow::Cow::Owned(
        old.iter()
            .filter(|m| m.version <= 202612020001)
            .cloned()
            .collect(),
    );
    old.run(&pool).await.unwrap();
    all.run(&pool).await.unwrap();
    all.run(&pool).await.unwrap();
    (pool, schema)
}

#[tokio::test]
async fn finance_ledger_roundtrip_fences_conflicts_and_pages_are_isolated() {
    let (pool, schema) = isolated_pool().await;
    let ledger = Arc::new(Ledger::new(pool.clone()));
    let source = Trusted;
    let license = License(AtomicBool::new(true));
    let first = batch("source-a", "instance-a", "channel-a", "model-a", "batch-1");

    // 两个并发相同批次应均幂等成功。
    let (a, b) = tokio::join!(
        ledger.ingest(&first, &source),
        ledger.ingest(&first, &source)
    );
    a.unwrap();
    b.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM finance_ledger_events")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 5);

    // 相同 scope 下，不同来源和相同 record_id/发生时刻必须稳定分页、不漏不重。
    let second = batch("source-b", "instance-a", "channel-a", "model-a", "batch-2");
    ledger.ingest(&second, &source).await.unwrap();
    let mut cursor = None;
    let mut seen = Vec::new();
    loop {
        let page = ledger
            .page(
                &read("instance-a", "channel-a", "model-a"),
                cursor.as_ref(),
                1,
                &license,
            )
            .await
            .unwrap();
        seen.extend(
            page.records
                .into_iter()
                .map(|r| (r.source_namespace, r.stable_record_key)),
        );
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 10);
    assert_eq!(
        seen.iter().collect::<std::collections::BTreeSet<_>>().len(),
        10
    );

    // 同名组的另一渠道、另一实例和另一请求模型不得混入范围。
    ledger
        .ingest(
            &batch("source-c", "instance-a", "channel-b", "model-a", "batch-3"),
            &source,
        )
        .await
        .unwrap();
    ledger
        .ingest(
            &batch("source-d", "instance-b", "channel-a", "model-a", "batch-4"),
            &source,
        )
        .await
        .unwrap();
    ledger
        .ingest(
            &batch("source-e", "instance-a", "channel-a", "model-b", "batch-5"),
            &source,
        )
        .await
        .unwrap();
    let scoped = ledger
        .page(
            &read("instance-a", "channel-a", "model-a"),
            None,
            100,
            &license,
        )
        .await
        .unwrap();
    assert_eq!(scoped.records.len(), 10);
    let event_kinds: Vec<_> = scoped
        .records
        .iter()
        .map(|record| match &record.event {
            FinanceEvent::Request(request) => {
                assert_eq!(request.final_revenue.as_ref().unwrap().amount, d("1.00"));
                "request"
            }
            FinanceEvent::Coverage(coverage) => {
                assert!(matches!(coverage.state, CoverageState::Complete { .. }));
                "coverage"
            }
            FinanceEvent::Attempt(attempt) => {
                assert_eq!(attempt.meter.items[0].component, Component::CacheRead);
                if attempt.outcome == Outcome::Failed {
                    "failed_attempt"
                } else {
                    "successful_attempt"
                }
            }
            FinanceEvent::Bill(bill) => {
                assert_eq!(bill.charges[0].money.amount, d("0.02"));
                "bill"
            }
        })
        .collect();
    for expected in [
        "request",
        "coverage",
        "failed_attempt",
        "successful_attempt",
        "bill",
    ] {
        assert!(event_kinds.contains(&expected));
    }

    // 同批异内容以及跨批选择性事件冲突均原子回滚。
    let mut changed_batch = first.clone();
    if let FinanceEvent::Request(ref mut r) = changed_batch.events[0] {
        r.final_revenue.as_mut().unwrap().amount = d("2");
    }
    assert_eq!(
        ledger.ingest(&changed_batch, &source).await,
        Err(Error::Conflict)
    );
    let mut colliding = batch(
        "source-a",
        "instance-a",
        "channel-a",
        "model-a",
        "batch-conflict",
    );
    if let FinanceEvent::Request(ref mut r) = colliding.events[0] {
        r.final_revenue.as_mut().unwrap().amount = d("99");
    }
    assert_eq!(
        ledger.ingest(&colliding, &source).await,
        Err(Error::Conflict)
    );
    let batches: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM finance_ledger_batches WHERE stable_batch_key='batch-conflict'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(batches, 0);

    // 授权撤销即使没有旧批次也写入持久 tombstone；新批次不能复活旧代。
    ledger
        .ingest(
            &batch(
                "source-revoked",
                "instance-r",
                "channel-r",
                "model-r",
                "before-revoke",
            ),
            &source,
        )
        .await
        .unwrap();
    assert_eq!(
        ledger
            .revoke_source("source-revoked", "instance-r", 1)
            .await
            .unwrap(),
        1
    );
    assert!(
        ledger
            .page(
                &read("instance-r", "channel-r", "model-r"),
                None,
                100,
                &license
            )
            .await
            .unwrap()
            .records
            .is_empty()
    );
    assert_eq!(
        ledger
            .ingest(
                &batch(
                    "source-revoked",
                    "instance-r",
                    "channel-r",
                    "model-r",
                    "late"
                ),
                &source
            )
            .await,
        Err(Error::Denied)
    );
    license.0.store(false, Ordering::SeqCst);
    assert!(matches!(
        ledger
            .page(
                &read("instance-a", "channel-a", "model-a"),
                None,
                1,
                &license
            )
            .await,
        Err(Error::Denied)
    ));

    pool.close().await;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
