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
use tower::ServiceExt;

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
async fn isolated_pool() -> (PgPool, String, PgPool) {
    let admin = DatabaseConfig::from_env()
        .expect("CI 提供隔离的合成 PostgreSQL")
        .pool();
    let stamp = chrono::Utc::now()
        .timestamp_nanos_opt()
        .unwrap()
        .unsigned_abs();
    let schema = format!("finance_http_{stamp}");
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
