#![cfg(feature = "postgres-integration")]

use api_manger_access::{Access, Secret, postgres::PostgresStore};
use api_manger_finance::{
    Attempt, AttemptCoverage, Bill, BillState, BillingRule, Charge, Component, CoverageState,
    Evidence, InputBasis, Meter, Money, Outcome, Provenance, Rate, Request, Scope, Side, Unit,
    Usage, Version, Window,
    ledger::{AuthorizationState, Batch, FinanceEvent, Ledger, TrustedBillSource},
};
use api_manger_runtime::{DatabaseConfig, close_pool};
use axum::{
    body::Body,
    http::{Request as HttpRequest, StatusCode},
};
use rust_decimal::Decimal;
use serde_json::json;
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::sync::atomic::{AtomicU64, Ordering};
use tower::ServiceExt;

#[path = "finance/final_session.rs"]
mod final_session;

struct VerifiedFixture;
impl TrustedBillSource for VerifiedFixture {
    fn verify(&self, _: &Batch) -> Result<(), api_manger_finance::ledger::Error> {
        Ok(())
    }
}
fn d(value: &str) -> Decimal {
    value.parse().unwrap()
}
fn evidence(id: &str, side: Side) -> Evidence {
    Evidence {
        side,
        source: "finance-fixture".into(),
        instance_id: "ledger-instance".into(),
        binding_generation: 1,
        record_id: id.into(),
    }
}
fn money(value: &str) -> Money {
    Money {
        amount: d(value),
        currency: Some("CNY".into()),
        fx: None,
    }
}
fn scope() -> Scope {
    Scope {
        instance_id: "ledger-instance".into(),
        binding_generation: 1,
        channel_id: "channel-9".into(),
        group_id: "group-4".into(),
        model: "request-model".into(),
        purpose: "chat".into(),
        unit: Unit::MillionTokens,
        window: Window {
            start: 100,
            end: 200,
        },
    }
}
fn synthetic_batch() -> Batch {
    let scope = scope();
    let rule = Version {
        id: "fixture-rule".into(),
        revision: 1,
    };
    let request_evidence = evidence("request-1", Side::Downstream);
    let failed_evidence = evidence("attempt-failed", Side::Downstream);
    let success_evidence = evidence("attempt-success", Side::Downstream);
    let meter = Meter {
        input_basis: InputBasis::Exclusive,
        items: vec![
            Usage {
                component: Component::InputMiss,
                quantity: d("900000"),
            },
            Usage {
                component: Component::CacheRead,
                quantity: d("100000"),
            },
        ],
    };
    let request = Request {
        evidence: request_evidence.clone(),
        scope: scope.clone(),
        rule: rule.clone(),
        authorized: true,
        final_revenue: Some(money("3")),
        meter: meter.clone(),
    };
    let coverage = AttemptCoverage {
        evidence: evidence("coverage-1", Side::Downstream),
        request: request_evidence.clone(),
        scope: scope.clone(),
        authorized: true,
        state: CoverageState::Complete {
            attempt_ids: vec![failed_evidence.clone(), success_evidence.clone()],
        },
    };
    let attempts = [
        Attempt {
            evidence: failed_evidence.clone(),
            request: request_evidence.clone(),
            scope: scope.clone(),
            rule: rule.clone(),
            outcome: Outcome::Failed,
            meter: meter.clone(),
        },
        Attempt {
            evidence: success_evidence.clone(),
            request: request_evidence,
            scope: scope.clone(),
            rule: rule.clone(),
            outcome: Outcome::Success,
            meter,
        },
    ];
    let bills = attempts
        .iter()
        .enumerate()
        .map(|(i, attempt)| Bill {
            evidence: evidence(&format!("bill-{i}"), Side::Upstream),
            attempt: attempt.evidence.clone(),
            scope: scope.clone(),
            rule: rule.clone(),
            settlement_id: format!("settlement-{i}"),
            revision: 1,
            state: BillState::Reconciled,
            complete: true,
            charges: vec![
                Charge {
                    component: Component::InputMiss,
                    money: money("1.5"),
                },
                Charge {
                    component: Component::CacheRead,
                    money: money("0.5"),
                },
            ],
        })
        .collect::<Vec<_>>();
    Batch {
        stable_key: "fixture-batch".into(),
        source_namespace: "finance-fixture".into(),
        scope,
        upstream_model: "upstream-model".into(),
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
static NEXT_TEST_SCHEMA: AtomicU64 = AtomicU64::new(0);

fn test_schema_name(process_id: u32, sequence: u64) -> String {
    format!("finance_http_{process_id:x}_{sequence:x}")
}

#[test]
fn finance_schema_names_are_distinct_without_clock_resolution() {
    let first = test_schema_name(u32::MAX, u64::MAX - 1);
    let same_process = test_schema_name(u32::MAX, u64::MAX);
    let other_process = test_schema_name(u32::MAX - 1, u64::MAX - 1);
    assert_ne!(first, same_process);
    assert_ne!(first, other_process);
    for name in [first, same_process, other_process] {
        assert!(name.len() <= 63);
        assert!(
            name.bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        );
    }
}

async fn isolated_pool() -> (PgPool, String, PgPool) {
    let admin = DatabaseConfig::from_env()
        .expect("CI 提供隔离的合成 PostgreSQL")
        .pool();
    let sequence = NEXT_TEST_SCHEMA
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
            value.checked_add(1)
        })
        .expect("测试 schema 序号耗尽");
    let schema = test_schema_name(std::process::id(), sequence);
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .after_connect({
            let search_path = format!("SET search_path TO {schema}");
            move |conn, _| {
                let query = search_path.clone();
                Box::pin(async move {
                    sqlx::query(&query).execute(conn).await?;
                    Ok(())
                })
            }
        })
        .connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    sqlx::migrate!("../../migrations")
        .run(&mut *connection)
        .await
        .unwrap();
    drop(connection);
    (pool, schema, admin)
}

#[tokio::test]
async fn cookie_finance_gets_recheck_instance_permission_and_return_partial_provenance() {
    let (pool, schema, admin) = isolated_pool().await;
    let cleanup_pool = pool.clone();
    let outcome = tokio::task::LocalSet::new().run_until(async move { tokio::task::spawn_local(async move {
        let access = Access::new(PostgresStore::new(pool.clone()));
        let fixture_value = "finance-test-key-12";
        let actor_id = access.initialize("finance.reader", Secret::new(fixture_value.into())).await.unwrap();
        sqlx::query("UPDATE access_users SET role='reader' WHERE id=$1").bind(actor_id).execute(&pool).await.unwrap();
        let instance_id: i64 = sqlx::query_scalar("INSERT INTO access_instances(display_name) VALUES('Synthetic instance') RETURNING id").fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')").bind(actor_id).bind(instance_id).execute(&pool).await.unwrap();
        let other_instance: i64 = sqlx::query_scalar("INSERT INTO access_instances(display_name) VALUES('Other synthetic instance') RETURNING id").fetch_one(&pool).await.unwrap();
        let same_label_instance: i64 = sqlx::query_scalar("INSERT INTO access_instances(display_name) VALUES('Synthetic instance') RETURNING id").fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')").bind(actor_id).bind(same_label_instance).execute(&pool).await.unwrap();
        for (target, owner) in [("finance-target", instance_id), ("missing-source-target", instance_id), ("other-instance-target", other_instance), ("unregistered-target", instance_id), ("same-label-target", same_label_instance)] {
            sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)").bind(target).bind(owner).execute(&pool).await.unwrap();
        }
        let rule = BillingRule { version: Version { id: "fixture-rule".into(), revision: 1 }, model: "request-model".into(), purpose: "chat".into(), unit: Unit::MillionTokens, valid: Window { start: 100, end: 200 }, estimated: vec![
            Rate { component: Component::InputMiss, price: money("1") }, Rate { component: Component::CacheRead, price: money("0.1") },
        ], reference: vec![] };
        sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) VALUES($1,$2,'ledger-instance','channel-9','group-4','request-model','upstream-model','chat',1,'million_tokens','CNY',100,200,1,'synthetic',3600,$3)")
            .bind("finance-target").bind(instance_id).bind(serde_json::to_value(vec![rule]).unwrap()).execute(&pool).await.unwrap();
        for side in ["downstream", "upstream"] {
            sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES('finance-target','finance-fixture',$1)").bind(side).execute(&pool).await.unwrap();
        }
        Ledger::new(pool.clone()).ingest(&synthetic_batch(), &VerifiedFixture).await.unwrap();
        sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) SELECT 'same-label-target',$1,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules FROM finance_read_targets WHERE target_key='finance-target'")
            .bind(same_label_instance).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) SELECT 'same-label-target',source_namespace,evidence_side FROM finance_read_sources WHERE target_key='finance-target'")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) SELECT 'other-instance-target',$1,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules FROM finance_read_targets WHERE target_key='finance-target'")
            .bind(other_instance).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) SELECT 'other-instance-target',source_namespace,evidence_side FROM finance_read_sources WHERE target_key='finance-target'")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) SELECT 'missing-source-target',instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules FROM finance_read_targets WHERE target_key='finance-target'")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES('missing-source-target','missing-fixture','downstream'),('missing-source-target','missing-fixture','upstream')")
            .execute(&pool).await.unwrap();
        for index in 0..60 {
            let target = format!("finance-target-hidden-{index:03}");
            sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
                .bind(&target).bind(instance_id).execute(&pool).await.unwrap();
            sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) SELECT $1,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules FROM finance_read_targets WHERE target_key='finance-target'")
                .bind(&target).execute(&pool).await.unwrap();
            sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES($1,'hidden-fixture','downstream'),($1,'hidden-fixture','upstream')")
                .bind(&target).execute(&pool).await.unwrap();
        }

        let config = api_server::auth::AuthConfig::parse("https://localhost", false, "127.0.0.1:8080".parse().unwrap()).unwrap();
        let app = api_server::router_with_auth_and_finance(pool.clone(), config.clone(), false);
        let default_closed = app.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/finance-target").header("origin","https://localhost").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(default_closed.status(), StatusCode::UNAUTHORIZED);
        let tokenless_bearer = app.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/finance-target").header("origin","https://localhost").header("authorization","Bearer anything").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(tokenless_bearer.status(), StatusCode::UNAUTHORIZED);
        let selector_without_cookie = app.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets").header("origin","https://localhost").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(selector_without_cookie.status(), StatusCode::UNAUTHORIZED);
        let enabled = api_server::router_with_auth_and_finance(pool.clone(), config, true);
        let disabled = enabled.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/finance-target").header("origin","https://evil.example").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(disabled.status(), StatusCode::FORBIDDEN);

        let mut login_body = serde_json::Map::new();
        login_body.insert("login".into(), json!("finance.reader"));
        login_body.insert(["pass", "word"].concat(), json!(fixture_value));
        let login = enabled.clone().oneshot(HttpRequest::builder().method("POST").uri("/api/v1/auth/login").header("origin","https://localhost").header("content-type","application/json").body(Body::from(serde_json::Value::Object(login_body).to_string())).unwrap()).await.unwrap();
        assert_eq!(login.status(), StatusCode::OK);
        let cookie = login.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_owned();
        assert!(cookie.starts_with("__Host-api_manger_session="));
        let last_seen_before: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT last_seen_at FROM access_sessions WHERE actor_id=$1").bind(actor_id).fetch_one(&pool).await.unwrap();
        let selector_request = |uri: String| HttpRequest::builder().uri(uri).header("origin","https://localhost").header("sec-fetch-site","same-origin").header("cookie",&cookie).body(Body::empty()).unwrap();
        let first_page = enabled.clone().oneshot(selector_request("/api/v1/finance/targets?limit=1".into())).await.unwrap();
        assert_eq!(first_page.status(), StatusCode::OK);
        assert_eq!(first_page.headers()["cache-control"], "no-store");
        let first: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(first_page.into_body(), 32_000).await.unwrap()).unwrap();
        assert_eq!(first["items"].as_array().unwrap().len(), 1);
        assert_eq!(first["items"][0]["selector"], "finance-target");
        assert_eq!(first["items"][0]["instance_label"], "Synthetic instance");
        assert_eq!(first["items"][0]["comparison_window"]["start"], 100);
        assert!(first["items"][0].get("amount").is_none());
        assert!(first["items"][0].get("source_namespace").is_none());
        let next_cursor = first["next_cursor"].as_str().unwrap();
        assert!(next_cursor.starts_with("v2:"));
        let hidden_key_hex = "66696e616e63652d7461726765742d68696464656e2d303438";
        assert!(!next_cursor.contains(hidden_key_hex), "cursor leaked hidden selector: {next_cursor}");
        let second_page = enabled.clone().oneshot(selector_request(format!("/api/v1/finance/targets?limit=1&cursor={next_cursor}"))).await.unwrap();
        assert_eq!(second_page.status(), StatusCode::OK);
        let second: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(second_page.into_body(), 32_000).await.unwrap()).unwrap();
        assert_eq!(second["items"].as_array().unwrap().len(), 1);
        assert_eq!(second["items"][0]["selector"], "same-label-target");
        assert_eq!(second["items"][0]["instance_label"], "Synthetic instance");
        assert!(second["next_cursor"].is_null());
        let forged_position = enabled.clone().oneshot(selector_request("/api/v1/finance/targets?cursor=v1:6f746865722d696e7374616e63652d746172676574".into())).await.unwrap();
        assert_eq!(forged_position.status(), StatusCode::OK);
        let forged_body: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(forged_position.into_body(), 32_000).await.unwrap()).unwrap();
        assert_eq!(forged_body["items"].as_array().unwrap().len(), 1);
        assert_eq!(forged_body["items"][0]["selector"], "same-label-target");
        for query in ["limit=0", "limit=51", "limit=01", "limit=1&limit=2", "cursor=v2:1:61", "cursor=v1:1:zz", "other=x", &format!("cursor=v1:{}", "61".repeat(300))] {
            let invalid = enabled.clone().oneshot(selector_request(format!("/api/v1/finance/targets?{query}"))).await.unwrap();
            assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY, "query={query}");
        }
        let last_seen_after: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT last_seen_at FROM access_sessions WHERE actor_id=$1").bind(actor_id).fetch_one(&pool).await.unwrap();
        assert_eq!(last_seen_before, last_seen_after);
        let closed_with_session = app.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/finance-target").header("origin","https://localhost").header("sec-fetch-site","same-origin").header("cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(closed_with_session.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(closed_with_session.headers()["cache-control"], "no-store");
        let closed_selector = app.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets").header("origin","https://localhost").header("sec-fetch-site","same-origin").header("cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(closed_selector.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(closed_selector.headers()["cache-control"], "no-store");
        let view = enabled.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/finance-target").header("origin","https://localhost").header("sec-fetch-site","same-origin").header("cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(view.status(), StatusCode::OK);
        assert_eq!(view.headers()["cache-control"], "no-store");
        let body: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(view.into_body(), 1_000_000).await.unwrap()).unwrap();
        assert_eq!(body["state"], "Insufficient");
        assert_eq!(body["report"]["revenue"]["total"], serde_json::Value::Null);
        assert_eq!(body["report"]["actual_cost"]["known_amount"].as_str().unwrap().parse::<Decimal>().unwrap(), d("4"));
        assert_eq!(body["report"]["actual_cost"]["total"], serde_json::Value::Null);
        assert_eq!(body["report"]["gross_profit"], serde_json::Value::Null);
        assert!(body["evidence"].as_array().unwrap().iter().any(|e| e["record_id"] == "bill-0"));
        let home = enabled.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/home?target=finance-target").header("origin","https://localhost").header("sec-fetch-site","same-origin").header("cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(home.status(), StatusCode::OK);
        // 迟到争议修订保留旧账，但使完整实付不可确认；不能回退旧已对账版本。
        let mut correction = synthetic_batch();
        correction.stable_key = "late-dispute".into();
        let mut bill = match correction.events.last().unwrap().clone() { FinanceEvent::Bill(bill) => bill, _ => unreachable!() };
        bill.evidence.record_id = "bill-1-revision-2".into();
        bill.revision = 2;
        bill.state = BillState::Disputed;
        correction.events = vec![FinanceEvent::Bill(bill)];
        Ledger::new(pool.clone()).ingest(&correction, &VerifiedFixture).await.unwrap();
        let partial = enabled.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/finance-target").header("sec-fetch-site","same-origin").header("cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(partial.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(partial.into_body(), 1_000_000).await.unwrap()).unwrap();
        assert_eq!(body["report"]["actual_cost"]["known_amount"].as_str().unwrap().parse::<Decimal>().unwrap(), d("2"));
        assert!(body["report"]["actual_cost"]["total"].is_null());
        assert!(body["report"]["gross_profit"].is_null());
        assert!(body["report"]["multiplier"]["value"].is_null());
        for query in ["target=finance-target&instance_id=999", "target=finance-target&target=finance-target"] {
            let invalid = enabled.clone().oneshot(HttpRequest::builder().uri(format!("/api/v1/finance/home?{query}")).header("origin","https://localhost").header("cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(invalid.headers()["cache-control"], "no-store");
        }
        let cross = enabled.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/other-instance-target").header("origin","https://localhost").header("sec-fetch-site","same-origin").header("cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(cross.status(), StatusCode::FORBIDDEN);
        let unregistered = enabled.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/unregistered-target").header("origin","https://localhost").header("sec-fetch-site","same-origin").header("cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(unregistered.status(), StatusCode::FORBIDDEN);
        sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='read'").bind(actor_id).bind(instance_id).execute(&pool).await.unwrap();
        let revoked = enabled.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/finance-target").header("origin","https://localhost").header("sec-fetch-site","same-origin").header("cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(revoked.status(), StatusCode::FORBIDDEN);
        let grant_hidden = enabled.clone().oneshot(selector_request("/api/v1/finance/targets".into())).await.unwrap();
        assert_eq!(grant_hidden.status(), StatusCode::OK);
        let grant_hidden_body: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(grant_hidden.into_body(), 32_000).await.unwrap()).unwrap();
        assert_eq!(grant_hidden_body["items"].as_array().unwrap().len(), 1);
        assert_eq!(grant_hidden_body["items"][0]["selector"], "same-label-target");
        sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')").bind(actor_id).bind(instance_id).execute(&pool).await.unwrap();
        Ledger::new(pool.clone()).revoke_source("finance-fixture", "ledger-instance", 1).await.unwrap();
        let revoked_source = enabled.clone().oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/finance-target").header("origin","https://localhost").header("cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(revoked_source.status(), StatusCode::FORBIDDEN);
        let source_hidden = enabled.clone().oneshot(selector_request("/api/v1/finance/targets".into())).await.unwrap();
        assert_eq!(source_hidden.status(), StatusCode::OK);
        let source_hidden_body: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(source_hidden.into_body(), 32_000).await.unwrap()).unwrap();
        assert!(source_hidden_body["items"].as_array().unwrap().is_empty());
        sqlx::query("UPDATE access_users SET enabled=FALSE WHERE id=$1").bind(actor_id).execute(&pool).await.unwrap();
        let revoked_user = enabled.oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/finance-target").header("origin","https://localhost").header("cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(revoked_user.status(), StatusCode::UNAUTHORIZED);
    }).await }).await;
    cleanup_pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    close_pool(&admin).await.unwrap();
    outcome.unwrap();
}

// 内部测试装配只接受预先冻结的精确声明，生产没有该实现。
struct NativeFixture(api_manger_finance::closure::SealProof);
impl api_manger_finance::closure::NativeStatementVerifier for NativeFixture {
    fn verifier_id(&self) -> &str {
        "isolated_cookie_native"
    }
    fn verify(
        &self,
        m: &api_manger_finance::closure::Material,
        p: &api_manger_finance::closure::SealProof,
    ) -> Result<(), api_manger_finance::closure::Error> {
        if p == &self.0 && m.snapshot_digest == self.0.snapshot_digest {
            Ok(())
        } else {
            Err(api_manger_finance::closure::Error::Denied)
        }
    }
}
async fn install_native_fixture_seal(
    pool: &PgPool,
    identity: &api_manger_access::authorization::RequestIdentity,
    target: &str,
    key: &str,
) {
    use api_manger_finance::closure::*;
    let m = prepare(pool, identity, target).await.unwrap();
    let proof = SealProof {
        seal_key: key.into(),
        snapshot_digest: m.snapshot_digest.clone(),
        expires_at: chrono::Utc::now().timestamp() + 600,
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
    };
    ClosureWriter::new(
        pool.clone(),
        Some(std::sync::Arc::new(NativeFixture(proof.clone()))),
    )
    .seal(identity, target, &proof)
    .await
    .unwrap();
}
async fn native_detail(app: &axum::Router, cookie: &str, target: &str) -> serde_json::Value {
    let response = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri(format!("/api/v1/finance/targets/{target}"))
                .header("origin", "https://localhost")
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 1_000_000)
            .await
            .unwrap(),
    )
    .unwrap()
}
async fn native_register(pool: &PgPool, instance: i64, target: &str, channel: &str) {
    let rule = BillingRule {
        version: Version {
            id: "fixture-rule".into(),
            revision: 1,
        },
        model: "request-model".into(),
        purpose: "chat".into(),
        unit: Unit::MillionTokens,
        valid: Window {
            start: 100,
            end: 200,
        },
        estimated: vec![
            Rate {
                component: Component::InputMiss,
                price: money("1"),
            },
            Rate {
                component: Component::CacheRead,
                price: money("1"),
            },
        ],
        reference: vec![
            Rate {
                component: Component::InputMiss,
                price: money("1"),
            },
            Rate {
                component: Component::CacheRead,
                price: money("1"),
            },
        ],
    };
    sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
        .bind(target)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) VALUES($1,$2,'ledger-instance',$3,'group-4','request-model','upstream-model','chat',1,'million_tokens','CNY',100,200,1,'observed',3600,$4)")
        .bind(target).bind(instance).bind(channel).bind(serde_json::to_value(vec![rule]).unwrap()).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES($1,'finance-fixture','downstream'),($1,'finance-fixture','upstream')").bind(target).execute(pool).await.unwrap();
}
#[tokio::test]
async fn cookie_native_window_seal_unlocks_only_reconciled_totals_and_invalidates_late_bill() {
    let (pool, schema, admin) = isolated_pool().await;
    let cleanup = pool.clone();
    let outcome=tokio::task::LocalSet::new().run_until(async move {tokio::task::spawn_local(async move {
        tokio::time::timeout(std::time::Duration::from_secs(45),async {
            let access=Access::new(PostgresStore::new(pool.clone()));let secret="native-cookie-fixture-2026";
            let actor=access.initialize("native.cookie",Secret::new(secret.into())).await.unwrap();
            let instance:i64=sqlx::query_scalar("INSERT INTO access_instances(display_name) VALUES('isolated native') RETURNING id").fetch_one(&pool).await.unwrap();
            sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')").bind(actor).bind(instance).execute(&pool).await.unwrap();
            native_register(&pool,instance,"native-full","channel-9").await;
            let config=api_server::auth::AuthConfig::parse("https://localhost",false,"127.0.0.1:8080".parse().unwrap()).unwrap();
            let app=api_server::router_with_auth_and_finance(pool.clone(),config,true);
            let mut login=serde_json::Map::new();login.insert("login".into(),json!("native.cookie"));login.insert(["pass","word"].concat(),json!(secret));
            let response=app.clone().oneshot(HttpRequest::builder().method("POST").uri("/api/v1/auth/login").header("origin","https://localhost").header("content-type","application/json").body(Body::from(serde_json::Value::Object(login).to_string())).unwrap()).await.unwrap();
            assert_eq!(response.status(),StatusCode::OK);
            let cookie=response.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
            let identity=api_manger_access::authorization::RequestIdentity::from_cookie(cookie.split_once('=').unwrap().1).unwrap();
            // 全部数据自造；Observed 标签仅走正式路径的类型，不代表真实生产账单。
            let mut batch=synthetic_batch();batch.provenance=Provenance::Observed;
            Ledger::new(pool.clone()).ingest(&batch,&VerifiedFixture).await.unwrap();
            let partial=native_detail(&app,&cookie,"native-full").await;
            assert_eq!(partial["scope_complete"],false);assert!(partial["report"]["actual_cost"]["total"].is_null());
            // 读取及预备仍只要求原来的Read；真正写封窗前显式授予同实例Configure。
            api_manger_finance::closure::prepare(&pool,&identity,"native-full").await.unwrap();
            sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')")
                .bind(actor).bind(instance).execute(&pool).await.unwrap();
            install_native_fixture_seal(&pool,&identity,"native-full","first").await;
            let full=native_detail(&app,&cookie,"native-full").await;
            assert_eq!(full["state"],"Complete");assert_eq!(full["scope_complete"],true);
            assert_eq!(full["report"]["actual_cost"]["total"].as_str().unwrap().parse::<Decimal>().unwrap(),d("4"));
            assert_eq!(full["report"]["revenue"]["total"].as_str().unwrap().parse::<Decimal>().unwrap(),d("3"));
            assert_eq!(full["report"]["gross_profit"].as_str().unwrap().parse::<Decimal>().unwrap(),d("-1"));
            assert!(!full["report"]["gross_margin"].is_null());
            sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='configure'")
                .bind(actor).bind(instance).execute(&pool).await.unwrap();
            let read_only_full=native_detail(&app,&cookie,"native-full").await;
            assert_eq!(read_only_full["scope_complete"],true);
            assert_eq!(read_only_full["report"]["actual_cost"]["total"],full["report"]["actual_cost"]["total"]);
            sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')")
                .bind(actor).bind(instance).execute(&pool).await.unwrap();

            // 失败重试及缓存账单已计入4；迟到争议修订使旧封窗失效，小计仍保留。
            let mut late=batch.clone();late.stable_key="native-late".into();
            let mut bill=match late.events.last().unwrap().clone(){FinanceEvent::Bill(b)=>b,_=>unreachable!()};
            bill.evidence.record_id="native-late-bill".into();bill.revision=2;bill.state=BillState::Disputed;late.events=vec![FinanceEvent::Bill(bill)];
            Ledger::new(pool.clone()).ingest(&late,&VerifiedFixture).await.unwrap();
            let partial=native_detail(&app,&cookie,"native-full").await;assert_eq!(partial["scope_complete"],false);assert!(partial["report"]["gross_profit"].is_null());
            install_native_fixture_seal(&pool,&identity,"native-full","disputed-complete-records").await;
            let disputed=native_detail(&app,&cookie,"native-full").await;assert_eq!(disputed["scope_complete"],true);assert!(disputed["report"]["actual_cost"]["total"].is_null());assert!(disputed["report"]["gross_profit"].is_null());
            // 合法零收入+明确无收费尝试：上游原生空侧必须有证明，0不能变成未知。
            native_register(&pool,instance,"native-zero","zero").await;
            let mut zero=batch.clone();zero.stable_key="native-zero".into();zero.scope.channel_id="zero".into();
            let mut request=match zero.events[0].clone(){FinanceEvent::Request(r)=>r,_=>unreachable!()};request.scope=zero.scope.clone();request.evidence.record_id="zero-request".into();request.final_revenue=Some(money("0"));
            let coverage=AttemptCoverage{evidence:evidence("zero-coverage",Side::Downstream),request:request.evidence.clone(),scope:zero.scope.clone(),authorized:true,state:CoverageState::NoBillableAttempts};
            zero.events=vec![FinanceEvent::Request(request),FinanceEvent::Coverage(coverage)];Ledger::new(pool.clone()).ingest(&zero,&VerifiedFixture).await.unwrap();
            install_native_fixture_seal(&pool,&identity,"native-zero","zero").await;
            let zero=native_detail(&app,&cookie,"native-zero").await;assert_eq!(zero["state"],"Complete");assert_eq!(zero["report"]["actual_cost"]["total"].as_str().unwrap().parse::<Decimal>().unwrap(),d("0"));assert_eq!(zero["report"]["revenue"]["total"].as_str().unwrap().parse::<Decimal>().unwrap(),d("0"));assert!(zero["report"]["gross_margin"].is_null());
            // 来源撤销再恢复不复活封窗；普通读取许可仍决定可见性。
            sqlx::query("UPDATE finance_ledger_source_fences SET authorized=false WHERE source_namespace='finance-fixture'").execute(&pool).await.unwrap();
            sqlx::query("UPDATE finance_ledger_source_fences SET authorized=true WHERE source_namespace='finance-fixture'").execute(&pool).await.unwrap();
            assert_eq!(native_detail(&app,&cookie,"native-zero").await["scope_complete"],false);
            sqlx::query("DELETE FROM access_grants WHERE actor_id=$1").bind(actor).execute(&pool).await.unwrap();
            let denied=app.oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/native-zero").header("origin","https://localhost").header("cookie",cookie).body(Body::empty()).unwrap()).await.unwrap();assert_eq!(denied.status(),StatusCode::FORBIDDEN);
        }).await.expect("45秒数据库合同上限");
    }).await}).await;
    cleanup.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    close_pool(&admin).await.unwrap();
    outcome.unwrap();
}

// 财务关联观察合同：全部数据自造，复用固定协议解码，不启动HTTP服务或访问下游。
#[derive(Clone)]
struct FinanceTrafficFixture {
    registration: api_manger_traffic_store::Registration,
    now: u64,
    variant: u8,
}
impl api_manger_traffic_store::TrustedPorts for FinanceTrafficFixture {
    type Subject = ();
    type Body = std::io::Cursor<Vec<u8>>;
    fn now(&self) -> u64 {
        self.now
    }
    async fn resolve(
        &self,
        _: &mut sqlx::PgConnection,
        _: &(),
        _: &api_manger_traffic::Id,
    ) -> Result<api_manger_traffic_store::Registration, api_manger_traffic_store::Error> {
        Ok(self.registration.clone())
    }
    async fn fetch(
        &self,
        _: &api_manger_traffic_store::Registration,
        _: &api_manger_traffic::newapi::StabilityRequest,
    ) -> Result<api_manger_traffic::newapi::ReadResponse<Self::Body>, api_manger_traffic_store::Error>
    {
        use sha2::{Digest, Sha256};
        let r = &self.registration;
        let mut body: serde_json::Value = serde_json::from_str(include_str!(
            "../../../crates/traffic/tests/fixtures/newapi-16e54faa-stability.json"
        ))
        .unwrap();
        body["data"]["items"][0]["channel_id"] = json!(r.proof.key.channel_id);
        body["data"]["items"][0]["group"] = json!(r.proof.key.group_code.as_str());
        body["data"]["items"][0]["model_hash"] = json!(format!(
            "{:x}",
            Sha256::digest(r.proof.key.requested_model.as_str().as_bytes())
        ));
        let m = &mut body["data"]["items"][0]["windows"][0];
        m["start_timestamp"] = json!(r.window.start);
        m["end_timestamp"] = json!(r.window.end);
        m["upstream_429_count"] = json!(2);
        m["upstream_4xx_count"] = json!(2);
        m["avg_latency_ms"] = json!(100 + self.variant as u64);
        for (field, value) in [
            ("generated_at", self.now),
            ("reliable_from_ts", r.window.start - 300),
            ("data_start_ts", r.window.start),
            ("data_end_ts", r.window.end),
            ("last_flushed_at", r.window.end),
        ] {
            body["data"]["meta"][field] = json!(value);
        }
        Ok(api_manger_traffic::newapi::ReadResponse {
            status: 200,
            decoded_length: None,
            body: std::io::Cursor::new(serde_json::to_vec(&body).unwrap()),
        })
    }
}
fn traffic_registration(end: u64) -> api_manger_traffic_store::Registration {
    use api_manger_traffic::{BindingProof, Id, ModelKey, Window};
    api_manger_traffic_store::Registration {
        proof: BindingProof {
            key: ModelKey {
                instance: Id::new("ledger-instance").unwrap(),
                channel_id: 7,
                group_code: Id::new("group-4").unwrap(),
                requested_model: Id::new("request-model").unwrap(),
                upstream_model: Id::new("upstream-model").unwrap(),
                binding_generation: 1,
            },
            source: Id::new("traffic-local-fixture").unwrap(),
            permitted: true,
            expires_at: u64::MAX,
        },
        revision: 1,
        window: Window {
            start: end - 300,
            end,
        },
        bucket_level: "5m".into(),
        bucket_seconds: 300,
        max_age_seconds: 600,
    }
}
async fn traffic_collect_fixture(
    pool: &PgPool,
    target: &str,
    reg: api_manger_traffic_store::Registration,
    variant: u8,
) {
    let store = api_manger_traffic_store::ObservationStore::new(
        pool.clone(),
        Some(FinanceTrafficFixture {
            registration: reg,
            now: chrono::Utc::now().timestamp() as u64,
            variant,
        }),
    );
    store
        .collect(&(), &api_manger_traffic::Id::new(target).unwrap())
        .await
        .unwrap();
}
async fn observation_fingerprint(pool: &PgPool) -> serde_json::Value {
    sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(s) ORDER BY token_digest) FROM access_sessions s),(SELECT count(*) FROM access_business_audit),(SELECT count(*) FROM finance_ledger_events),(SELECT count(*) FROM finance_window_seals),(SELECT jsonb_agg(to_jsonb(f) ORDER BY target_id) FROM traffic_observation_fences f),(SELECT jsonb_agg(to_jsonb(o) ORDER BY id) FROM traffic_observation_samples o))")
        .fetch_one(pool).await.unwrap()
}
async fn traffic_fixture_target(
    pool: &PgPool,
    target: &str,
    instance: i64,
    reg: &api_manger_traffic_store::Registration,
) {
    sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
        .bind(target)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO traffic_history_targets(target_key,instance_id,ledger_instance_id,channel_id,group_code,requested_model,upstream_model,binding_generation,source_ref,registration_revision,bucket_level,bucket_seconds,max_age_seconds,enabled) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,1,'5m',300,600,true)")
        .bind(target).bind(instance).bind(reg.proof.key.instance.as_str()).bind(reg.proof.key.channel_id as i64).bind(reg.proof.key.group_code.as_str()).bind(reg.proof.key.requested_model.as_str()).bind(reg.proof.key.upstream_model.as_str()).bind(reg.proof.key.binding_generation as i64).bind(reg.proof.source.as_str()).execute(pool).await.unwrap();
    let k = &reg.proof.key;
    let mut exact = json!({"ledger":k.instance.as_str(),"channel":k.channel_id,"group":k.group_code.as_str(),"requested":k.requested_model.as_str(),"upstream":k.upstream_model.as_str(),"generation":k.binding_generation,"source":reg.proof.source.as_str(),"revision":reg.revision,"bucket":reg.bucket_level,"seconds":reg.bucket_seconds,"age":reg.max_age_seconds});
    if target == "traffic-untrusted" {
        exact["generation"] = json!(9);
    }
    sqlx::query("INSERT INTO traffic_collector_authority_targets(service_id,target_key,instance_id,authority_version,registration,origin,credential_ref,credential_version) VALUES('observation-service',$1,$2,1,$3,'https://fixture.invalid','unused-fixture',1)")
        .bind(target).bind(instance).bind(exact).execute(pool).await.unwrap();
}
async fn finance_observation_target(
    pool: &PgPool,
    instance: i64,
    target: &str,
    channel: &str,
    end: i64,
) {
    sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
        .bind(target)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    let window = Window {
        start: end - 300,
        end,
    };
    let rule = BillingRule {
        version: Version {
            id: "fixture-rule".into(),
            revision: 1,
        },
        model: "request-model".into(),
        purpose: "chat".into(),
        unit: Unit::MillionTokens,
        valid: window,
        estimated: vec![
            Rate {
                component: Component::InputMiss,
                price: money("1"),
            },
            Rate {
                component: Component::CacheRead,
                price: money("1"),
            },
        ],
        reference: vec![
            Rate {
                component: Component::InputMiss,
                price: money("1"),
            },
            Rate {
                component: Component::CacheRead,
                price: money("1"),
            },
        ],
    };
    sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) VALUES($1,$2,'ledger-instance',$3,'group-4','request-model','upstream-model','chat',1,'million_tokens','CNY',$4,$5,1,'observed',3600,$6)")
        .bind(target).bind(instance).bind(channel).bind(end-300).bind(end).bind(serde_json::to_value(vec![rule]).unwrap()).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES($1,'finance-fixture','downstream'),($1,'finance-fixture','upstream')").bind(target).execute(pool).await.unwrap();
}
async fn fixture_link(pool: &PgPool, finance: &str, traffic: &str) {
    sqlx::query("INSERT INTO finance_traffic_observation_links(finance_target,finance_revision,traffic_target,traffic_revision,service_id,authority_version) VALUES($1,1,$2,1,'observation-service',1)").bind(finance).bind(traffic).execute(pool).await.unwrap();
}
#[tokio::test]
async fn cookie_finance_exact_traffic_observation_is_independently_authorized_and_never_settlement()
{
    let (pool, schema, admin) = isolated_pool().await;
    let cleanup = pool.clone();
    let outcome=tokio::task::LocalSet::new().run_until(async move{tokio::task::spawn_local(async move{
        tokio::time::timeout(std::time::Duration::from_secs(45),async{
            let access=Access::new(PostgresStore::new(pool.clone()));let secret="traffic-finance-fixture-2026";
            let actor=access.initialize("traffic.finance",Secret::new(secret.into())).await.unwrap();
            let instance:i64=sqlx::query_scalar("INSERT INTO access_instances(display_name) VALUES('同名实例') RETURNING id").fetch_one(&pool).await.unwrap();
            let other:i64=sqlx::query_scalar("INSERT INTO access_instances(display_name) VALUES('同名实例') RETURNING id").fetch_one(&pool).await.unwrap();
            sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read'),($1,$2,'configure')").bind(actor).bind(instance).execute(&pool).await.unwrap();
            let end=chrono::Utc::now().timestamp()/300*300;
            for (target,channel,window_end) in [("observation-finance","7",end),("numeric-alias","07",end),("adjacent","7",end-300),("wrong-instance","7",end),("wrong-binding","7",end),("conflict-case","7",end),("version-case","7",end),("unknown-case","7",end),("untrusted-case","7",end)]{
                finance_observation_target(&pool,instance,target,channel,window_end).await;
            }
            let mut batch=synthetic_batch();batch.provenance=Provenance::Observed;batch.scope.channel_id="7".into();batch.scope.window=Window{start:end-300,end};batch.watermark_start=end-300;batch.watermark_end=end;batch.frozen_at=end;
            for event in &mut batch.events {match event{FinanceEvent::Request(v)=>v.scope=batch.scope.clone(),FinanceEvent::Attempt(v)=>v.scope=batch.scope.clone(),FinanceEvent::Coverage(v)=>v.scope=batch.scope.clone(),FinanceEvent::Bill(v)=>v.scope=batch.scope.clone()}}
            Ledger::new(pool.clone()).ingest(&batch,&VerifiedFixture).await.unwrap();
            let config=api_server::auth::AuthConfig::parse("https://localhost",false,"127.0.0.1:8080".parse().unwrap()).unwrap();let app=api_server::router_with_auth_and_finance(pool.clone(),config,true);
            let mut login=serde_json::Map::new();login.insert("login".into(),json!("traffic.finance"));login.insert(["pass","word"].concat(),json!(secret));
            let response=app.clone().oneshot(HttpRequest::builder().method("POST").uri("/api/v1/auth/login").header("origin","https://localhost").header("content-type","application/json").body(Body::from(serde_json::Value::Object(login).to_string())).unwrap()).await.unwrap();assert_eq!(response.status(),StatusCode::OK);
            let cookie=response.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
            let identity=api_manger_access::authorization::RequestIdentity::from_cookie(cookie.split_once('=').unwrap().1).unwrap();
            let partial=native_detail(&app,&cookie,"observation-finance").await;assert!(partial["traffic"].is_null());assert!(partial["report"]["actual_cost"]["total"].is_null());
            sqlx::query("INSERT INTO traffic_collector_authorities(service_id,version,enabled,expires_at) VALUES('observation-service',1,true,clock_timestamp()+interval '1 hour')").execute(&pool).await.unwrap();
            let reg=traffic_registration(end as u64);
            traffic_fixture_target(&pool,"traffic-exact",instance,&reg).await;
            traffic_fixture_target(&pool,"traffic-other",other,&reg).await;
            let mut rebound=reg.clone();rebound.proof.key.binding_generation=2;traffic_fixture_target(&pool,"traffic-rebound",instance,&rebound).await;
            traffic_collect_fixture(&pool,"traffic-exact",reg.clone(),0).await;
            for t in ["traffic-conflict","traffic-version","traffic-unknown","traffic-untrusted"]{traffic_fixture_target(&pool,t,instance,&reg).await;traffic_collect_fixture(&pool,t,reg.clone(),0).await;}

            for (finance,traffic) in [("observation-finance","traffic-exact"),("numeric-alias","traffic-exact"),("adjacent","traffic-exact"),("wrong-instance","traffic-other"),("wrong-binding","traffic-rebound"),("conflict-case","traffic-conflict"),("version-case","traffic-version"),("unknown-case","traffic-unknown"),("untrusted-case","traffic-untrusted")]{fixture_link(&pool,finance,traffic).await;}
            assert!(native_detail(&app,&cookie,"observation-finance").await["traffic"].is_null(),"默认关闭");
            sqlx::query("UPDATE finance_traffic_observation_links SET enabled=true,link_revision=link_revision+1").execute(&pool).await.unwrap();
            sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '2 minutes' WHERE actor_id=$1").bind(actor).execute(&pool).await.unwrap();
            let before=observation_fingerprint(&pool).await;
            let observed=native_detail(&app,&cookie,"observation-finance").await;
            assert_eq!(observed["report"],partial["report"]);assert_eq!(observed["evidence"],partial["evidence"]);assert_eq!(observed["scope_complete"],partial["scope_complete"]);assert_eq!(observed["provenance"],partial["provenance"]);
            assert_eq!(observed["traffic"]["observation"]["upstream_429"],2);assert_eq!(observed["traffic"]["complete"],false);assert_eq!(observed["traffic"]["stable_sample"],false);assert_eq!(observed["traffic"]["suitability"],"aggregate_only");assert_eq!(observed["traffic"]["observation"]["trial_passed"],false);
            assert!(observed["traffic"]["observation"]["evidence"]["source"].as_str().unwrap().starts_with("traffic-observation:"));
            assert!(observed["suggestions"].as_array().unwrap().iter().any(|s|s["kind"]=="ReviewOnlineErrors"));
            for target in ["numeric-alias","adjacent","wrong-instance","wrong-binding","untrusted-case"]{assert!(native_detail(&app,&cookie,target).await["traffic"].is_null(),"{target}");}
            assert_eq!(before,observation_fingerprint(&pool).await,"只读路径不得刷新会话/修改观察");
            // 真正金额来自独立原生账单证明；观察在封窗前后均不改变数值。
            install_native_fixture_seal(&pool,&identity,"observation-finance","observed-billing").await;
            let sealed=native_detail(&app,&cookie,"observation-finance").await;assert_eq!(sealed["state"],"Complete");
            sqlx::query("UPDATE finance_traffic_observation_links SET enabled=false,link_revision=link_revision+1 WHERE finance_target='observation-finance'").execute(&pool).await.unwrap();
            let sealed_without=native_detail(&app,&cookie,"observation-finance").await;assert!(sealed_without["traffic"].is_null());assert_eq!(sealed_without["report"],sealed["report"]);
            sqlx::query("UPDATE finance_traffic_observation_links SET enabled=true,link_revision=link_revision+1 WHERE finance_target='observation-finance'").execute(&pool).await.unwrap();
            // 单条迟到/陈旧信号降为观察复核；不当作当前健康。
            sqlx::query("UPDATE traffic_observation_samples SET late=true WHERE target_id='traffic-exact'").execute(&pool).await.unwrap();
            let late=native_detail(&app,&cookie,"observation-finance").await;assert_eq!(late["traffic"]["observation"]["stale"],true);assert!(late["suggestions"].as_array().unwrap().iter().any(|s|s["kind"]=="ReviewObservation"));
            // 第二个同窗变体不选最新、不相加；独立目标避免遮蔽后面的撤权断言。
            let conflict_before=native_detail(&app,&cookie,"conflict-case").await;assert!(!conflict_before["traffic"].is_null());
            traffic_collect_fixture(&pool,"traffic-conflict",reg.clone(),1).await;
            let conflicting=native_detail(&app,&cookie,"conflict-case").await;assert!(conflicting["traffic"].is_null());assert_eq!(conflicting["report"],conflict_before["report"]);
            assert!(!native_detail(&app,&cookie,"version-case").await["traffic"].is_null());
            sqlx::query("UPDATE traffic_history_targets SET registration_revision=2 WHERE target_key='traffic-version'").execute(&pool).await.unwrap();assert!(native_detail(&app,&cookie,"version-case").await["traffic"].is_null());
            assert!(!native_detail(&app,&cookie,"unknown-case").await["traffic"].is_null());
            sqlx::query("UPDATE traffic_observation_samples SET sample=jsonb_set(sample,'{metrics}','null'::jsonb) WHERE target_id='traffic-unknown'").execute(&pool).await.unwrap();assert!(native_detail(&app,&cookie,"unknown-case").await["traffic"].is_null());
            assert!(!native_detail(&app,&cookie,"observation-finance").await["traffic"].is_null());
            // 服务许可撤销/新版本及当前登记漂移均不复用旧关联。
            sqlx::query("UPDATE traffic_collector_authorities SET enabled=false,version=2 WHERE service_id='observation-service'").execute(&pool).await.unwrap();assert!(native_detail(&app,&cookie,"observation-finance").await["traffic"].is_null());
            sqlx::query("UPDATE traffic_collector_authorities SET enabled=true,version=3,expires_at=clock_timestamp()+interval '1 hour' WHERE service_id='observation-service'").execute(&pool).await.unwrap();assert!(native_detail(&app,&cookie,"observation-finance").await["traffic"].is_null(),"旧许可版本关联不复活");
            sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND permission='read'").bind(actor).execute(&pool).await.unwrap();
            let denied=app.oneshot(HttpRequest::builder().uri("/api/v1/finance/targets/observation-finance").header("origin","https://localhost").header("cookie",cookie).body(Body::empty()).unwrap()).await.unwrap();assert_eq!(denied.status(),StatusCode::FORBIDDEN);
        }).await.expect("45秒隔离PG合同上限");
    }).await}).await;
    cleanup.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    close_pool(&admin).await.unwrap();
    outcome.unwrap();
}

#[tokio::test]
async fn finance_traffic_fixture_decodes_only_incomplete_observation_without_database() {
    use api_manger_traffic::newapi::{
        ObservationReason, ReadOutcome, StabilityRequest, decode_stability,
    };
    use api_manger_traffic_store::TrustedPorts;
    let reg = traffic_registration(1200);
    let fixture = FinanceTrafficFixture {
        registration: reg.clone(),
        now: 1210,
        variant: 0,
    };
    let request = StabilityRequest::new(
        7,
        "group-4",
        "request-model",
        "upstream-model",
        ("5m", 300),
        reg.window,
        1210,
    )
    .unwrap();
    let response = fixture.fetch(&reg, &request).await.unwrap();
    let ReadOutcome::Observed(observation) =
        decode_stability(&request, response, 1210, 600).unwrap()
    else {
        panic!("应返回合成观察")
    };
    assert_eq!(observation.metrics.upstream_429_count, 2);
    assert!(
        observation
            .reasons
            .contains(&ObservationReason::NoTargetClosureWatermark)
    );
    assert!(
        !observation
            .reasons
            .contains(&ObservationReason::ReportedRateMismatch)
    );
    assert!(
        !observation
            .reasons
            .contains(&ObservationReason::UnknownTimestamp)
    );
}
