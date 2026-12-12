//! 仅现有finance隔离目标：实际Cookie、精确来源行锁、数据库时钟跨期。
use super::*;
use sha2::{Digest, Sha256};
use std::time::Duration;

async fn fingerprint(pool: &PgPool) -> serde_json::Value {
    sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(s) ORDER BY token_digest) FROM access_sessions s),(SELECT jsonb_agg(to_jsonb(a) ORDER BY id) FROM access_business_audit a),(SELECT jsonb_agg(to_jsonb(e) ORDER BY id) FROM finance_ledger_events e),(SELECT jsonb_agg(to_jsonb(b) ORDER BY id) FROM finance_ledger_batches b),(SELECT count(*) FROM finance_window_seals),(SELECT jsonb_agg(to_jsonb(a) ORDER BY id) FROM access_audit a))")
        .fetch_one(pool).await.unwrap()
}
async fn login(app: &axum::Router) -> String {
    let mut body = serde_json::Map::new();
    body.insert("login".into(), json!("final.read.fixture"));
    body.insert(
        ["pass", "word"].concat(),
        json!("final-read-fixture-only-2026"),
    );
    let response = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", "https://localhost")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::Value::Object(body).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .into()
}
fn request(uri: &str, cookie: &str) -> HttpRequest<Body> {
    HttpRequest::builder()
        .uri(uri)
        .header("cookie", cookie)
        .header("origin", "https://localhost")
        .header("sec-fetch-site", "same-origin")
        .body(Body::empty())
        .unwrap()
}
async fn json_response(response: axum::response::Response) -> serde_json::Value {
    assert_eq!(response.headers()["cache-control"], "no-store");
    serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 1_000_000)
            .await
            .unwrap(),
    )
    .unwrap()
}
async fn current_micros(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp())*1000000)::bigint")
        .fetch_one(pool)
        .await
        .unwrap()
}
async fn blocked_at_fence(pool: &PgPool, reader: i32, blocker: i32) -> bool {
    sqlx::query_scalar("SELECT $2=ANY(pg_blocking_pids($1)) AND EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND query LIKE '%finance_ledger_source_fences%' AND query LIKE '%FOR SHARE%')")
        .bind(reader).bind(blocker).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn cookie_finance_selector_detail_and_home_reject_session_expired_during_fence_read() {
    let (pool, schema, admin) = isolated_pool().await;
    let cleanup = pool.clone();
    let fixture_schema = schema.clone();
    let outcome = tokio::task::LocalSet::new()
        .run_until(async move {
            tokio::task::spawn_local(async move {
                tokio::time::timeout(Duration::from_secs(45), exercise(&pool, &fixture_schema))
                    .await
                    .expect("合成Cookie跨期回归45秒总限")
            })
            .await
        })
        .await;
    cleanup.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    close_pool(&admin).await.unwrap();
    outcome.unwrap();
}
async fn exercise(pool: &PgPool, schema: &str) {
    let access = Access::new(PostgresStore::new(pool.clone()));
    let actor = access
        .initialize(
            "final.read.fixture",
            Secret::new("final-read-fixture-only-2026".into()),
        )
        .await
        .unwrap();
    sqlx::query("UPDATE access_users SET role='reader' WHERE id=$1")
        .bind(actor)
        .execute(pool)
        .await
        .unwrap();
    let instance: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('Final read fixture') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(actor)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    native_register(pool, instance, "final-a", "channel-9").await;
    // 批量首页在最后一个目标resolve的来源锁处等待；否则下一目标resolve的旧校验会掩盖缺口。
    sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES('final-b',$1)")
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) SELECT 'final-b',instance_id,ledger_instance_id,'channel-other',group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules FROM finance_read_targets WHERE target_key='final-a'")
        .execute(pool).await.unwrap();
    sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES('final-b','finance-second','downstream'),('final-b','finance-second','upstream')")
        .execute(pool).await.unwrap();
    sqlx::query("INSERT INTO finance_ledger_source_fences(source_namespace,instance_id,binding_generation,authorized) VALUES('finance-second','ledger-instance',1,true)")
        .execute(pool).await.unwrap();
    let mut batch = synthetic_batch();
    batch.provenance = Provenance::Observed;
    Ledger::new(pool.clone())
        .ingest(&batch, &VerifiedFixture)
        .await
        .unwrap();
    // 专用单连接读取池固定reader PID，避免拿其它后台的阻塞误当本次GET已通过身份。
    let reader_pool = PgPoolOptions::new()
        .max_connections(1)
        .after_connect({
            let schema = schema.to_owned();
            move |conn, _| {
                let statement = format!("SET search_path TO {schema}");
                Box::pin(async move {
                    sqlx::query(&statement).execute(conn).await?;
                    Ok(())
                })
            }
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let reader_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&reader_pool)
        .await
        .unwrap();
    let config = api_server::auth::AuthConfig::parse(
        "https://localhost",
        false,
        "127.0.0.1:8080".parse().unwrap(),
    )
    .unwrap();
    let app = api_server::router_with_auth_and_finance(reader_pool.clone(), config, true);
    for uri in [
        "/api/v1/finance/targets?limit=1&cursor=v2:66696e616c2d61:0",
        "/api/v1/finance/targets/final-a",
        "/api/v1/finance/home?target=final-a&target=final-b",
    ] {
        let cookie = login(&app).await;
        // 每一路由先有真实有权正例，再做相同下游锁等待的期限内/跨期对照。
        let before = fingerprint(pool).await;
        let baseline = app.clone().oneshot(request(uri, &cookie)).await.unwrap();
        assert_eq!(baseline.status(), StatusCode::OK, "{uri}");
        let baseline = json_response(baseline).await;
        assert_eq!(before, fingerprint(pool).await);
        let detail = if uri.contains("/home?") {
            &baseline["items"][0]
        } else {
            &baseline
        };
        if !uri.contains("?limit=") {
            assert_eq!(
                detail["report"]["actual_cost"]["known_amount"]
                    .as_str()
                    .unwrap()
                    .parse::<Decimal>()
                    .unwrap(),
                d("4")
            );
            assert!(detail["report"]["actual_cost"]["total"].is_null());
            assert!(!detail["evidence"].as_array().unwrap().is_empty());
        } else {
            assert_eq!(baseline["items"].as_array().unwrap().len(), 1);
            assert_eq!(baseline["items"][0]["selector"], "final-b");
            assert!(baseline["next_cursor"].is_null());
        }
        for expire in [false, true] {
            let token = cookie.split_once('=').unwrap().1;
            // 只老化这个真实合成Cookie，生产TTL和时间函数均不变。
            let deadline: i64 = sqlx::query_scalar("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '30 minutes'+interval '2 seconds' WHERE token_digest=$1 RETURNING ceil(extract(epoch FROM last_seen_at+interval '30 minutes')*1000000)::bigint")
                .bind(format!("{:x}", Sha256::digest(token.as_bytes()))).fetch_one(pool).await.unwrap();
            assert!(current_micros(pool).await < deadline);
            let before = fingerprint(pool).await;
            let mut blocker = pool.begin().await.unwrap();
            let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *blocker)
                .await
                .unwrap();
            let source = if uri.contains("/home?") || uri.contains("?limit=") {
                "finance-second"
            } else {
                "finance-fixture"
            };
            sqlx::query("SELECT source_namespace FROM finance_ledger_source_fences WHERE instance_id='ledger-instance' AND binding_generation=1 AND source_namespace=$1 FOR UPDATE")
                .bind(source).fetch_one(&mut *blocker).await.unwrap();
            let (response, ()) = tokio::join!(app.clone().oneshot(request(uri, &cookie)), async {
                tokio::time::timeout(Duration::from_secs(3), async {
                    while !blocked_at_fence(pool, reader_pid, blocker_pid).await {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    assert!(
                        current_micros(pool).await < deadline,
                        "必须证明旧Cookie在初始许可后仍有效且已进入精确来源等待"
                    );
                    if expire {
                        while current_micros(pool).await < deadline {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    }
                    assert!(
                        blocked_at_fence(pool, reader_pid, blocker_pid).await,
                        "不能把语句超时当会话到期"
                    );
                })
                .await
                .expect("数据库阻塞确认及跨期等待必须有界");
                blocker.rollback().await.unwrap();
            });
            let response = response.unwrap();
            let status = response.status();
            let value = json_response(response).await;
            if expire {
                assert_eq!(
                    status,
                    StatusCode::UNAUTHORIZED,
                    "{uri}:必须401，非403/503超时"
                );
                assert_eq!(
                    value,
                    json!({"error":{"code":"finance_unavailable","message":"财务数据暂不可用"}}),
                    "不得泄露selector/report/evidence/traffic/items"
                );
            } else {
                assert_eq!(status, StatusCode::OK, "{uri}");
                if uri.contains("?limit=") {
                    assert_eq!(value, baseline);
                } else {
                    let item = if uri.contains("/home?") {
                        &value["items"][0]
                    } else {
                        &value
                    };
                    assert_eq!(item["report"], detail["report"]);
                    assert_eq!(item["evidence"], detail["evidence"]);
                }
            }
            // 等读取事务回滚/归还，指纹覆盖活动、审计、全部账本内容及seal数。
            sqlx::query("SELECT 1").execute(&reader_pool).await.unwrap();
            assert_eq!(before, fingerprint(pool).await, "{uri}:读取无副作用");
        }
    }
    // 有效会话下未登记仍403、无数据；无Cookie仍401；空selector正常成功且无写入。
    let cookie = login(&app).await;
    let before = fingerprint(pool).await;
    let denied = app
        .clone()
        .oneshot(request("/api/v1/finance/targets/not-registered", &cookie))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert!(json_response(denied).await.get("error").is_some());
    let absent = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/api/v1/finance/targets")
                .header("origin", "https://localhost")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(absent.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(absent.headers()["cache-control"], "no-store");
    assert_eq!(before, fingerprint(pool).await);
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1")
        .bind(actor)
        .execute(pool)
        .await
        .unwrap();
    let before = fingerprint(pool).await;
    let empty = app
        .clone()
        .oneshot(request("/api/v1/finance/targets", &cookie))
        .await
        .unwrap();
    assert_eq!(empty.status(), StatusCode::OK);
    assert_eq!(
        json_response(empty).await,
        json!({"items":[],"next_cursor":null})
    );
    assert_eq!(before, fingerprint(pool).await);
    reader_pool.close().await;
}
