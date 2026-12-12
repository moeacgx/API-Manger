#![cfg(feature = "migration-control-test")]
use api_manger_access::{Access, Secret, postgres::PostgresStore};
use api_manger_runtime::DatabaseConfig;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;

const INPUT: &str = include_str!("../../../crates/migration-apply/fixtures/isolated.json");
const ORIGIN: &str = "https://localhost";

#[path = "support/legacy_roundtrip.rs"]
mod legacy_roundtrip;

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    origin: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    if let Some(origin) = origin {
        request = request.header("origin", origin);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 300_000).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
async fn login(app: &Router, name: &str) -> String {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", ORIGIN)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"login":name,"password":"migration-control-ci-only"}).to_string(),
                ))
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
        .to_owned()
}
async fn fingerprint(pool: &PgPool) -> Value {
    sqlx::query_scalar("SELECT jsonb_build_array((SELECT count(*) FROM legacy_migration_batches),(SELECT count(*) FROM legacy_migration_receipts),(SELECT count(*) FROM legacy_migration_failures),(SELECT count(*) FROM catalog_sites),(SELECT count(*) FROM catalog_groups),(SELECT count(*) FROM catalog_lines),(SELECT count(*) FROM catalog_quotes),(SELECT count(*) FROM access_business_audit))")
        .fetch_one(pool).await.unwrap()
}
async fn provision(pool: &PgPool) -> (i64, i64) {
    let access = Access::new(PostgresStore::new(pool.clone()));
    let admin = access
        .initialize(
            "migration_admin",
            Secret::new("migration-control-ci-only".into()),
        )
        .await
        .unwrap();
    let reader:i64=sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) SELECT 'migration_reader',password_hash,'reader' FROM access_users WHERE id=$1 RETURNING id").bind(admin).fetch_one(pool).await.unwrap();
    let instance: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('fixture') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    for actor in [admin, reader] {
        sqlx::query(
            "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')",
        )
        .bind(actor)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query("INSERT INTO legacy_migration_controls(scope,instance_id,enabled) VALUES('legacy_fixture',$1,false)").bind(instance).execute(pool).await.unwrap();
    (admin, reader)
}
fn config() -> api_server::auth::AuthConfig {
    api_server::auth::AuthConfig::parse(ORIGIN, false, "127.0.0.1:8080".parse().unwrap()).unwrap()
}
fn request_body(input: &str, preview: &Value, keys: Vec<String>, operation: &str) -> Value {
    json!({"input":input,"preview_id":preview["id"],"approved_item_keys":keys,"operation_key":operation})
}

#[tokio::test]
async fn isolated_api_auth_origin_disabled_preview_replay_and_exact_rollback() {
    if std::env::var("MIGRATION_CONTROL_ISOLATED").as_deref() != Ok("1") {
        return;
    }
    let root = DatabaseConfig::from_env()
        .expect("專用隔離 PostgreSQL")
        .pool();
    let schema = format!(
        "migration_http_{}",
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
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
        .max_connections(8)
        .connect_with(options)
        .await
        .unwrap();
    let result = std::panic::AssertUnwindSafe(async {
        sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
        let (admin, reader) = provision(&pool).await;
        let default_app = api_server::router_with_auth(pool.clone(), config());
        assert_eq!(
            call(
                &default_app,
                "POST",
                "/api/v1/legacy-migration/previews",
                None,
                Some(ORIGIN),
                json!({})
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
        let app = api_server::router_with_migration_control(
            pool.clone(),
            config(),
            "legacy_fixture",
        )
        .unwrap();
        let admin_cookie = login(&app, "migration_admin").await;
        let reader_cookie = login(&app, "migration_reader").await;
        let before = fingerprint(&pool).await;
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/legacy-migration/previews",
                None,
                Some(ORIGIN),
                json!({"input":INPUT}),
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/legacy-migration/previews",
                Some(&admin_cookie),
                Some("https://foreign.invalid"),
                json!({})
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/legacy-migration/previews",
                Some(&reader_cookie),
                Some(ORIGIN),
                json!({})
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(before, fingerprint(&pool).await);
        sqlx::query("DELETE FROM access_grants WHERE actor_id=$1")
            .bind(admin)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/legacy-migration/previews",
                Some(&admin_cookie),
                Some(ORIGIN),
                json!({"input":INPUT}),
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) SELECT $1,instance_id,'configure' FROM legacy_migration_controls WHERE scope='legacy_fixture'")
            .bind(admin).execute(&pool).await.unwrap();
        let (status, _) = call(
            &app,
            "POST",
            "/api/v1/legacy-migration/previews",
            Some(&admin_cookie),
            Some(ORIGIN),
            json!({"input":INPUT}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN); // 控制不存在或关闭时无预演入口。
        sqlx::query(
            "UPDATE legacy_migration_controls SET enabled=true WHERE scope='legacy_fixture'",
        )
        .execute(&pool)
        .await
        .unwrap();
        let (status, preview) = call(
            &app,
            "POST",
            "/api/v1/legacy-migration/previews",
            Some(&admin_cookie),
            Some(ORIGIN),
            json!({"input":INPUT}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(before, fingerprint(&pool).await);
        assert!(preview["items"][0].get("evidence").is_none());
        assert!(
            preview["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["status"] == "review")
        );
        let applicable: Vec<String> = preview["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["applicable"] == true)
            .take(1)
            .map(|i| i["key"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(applicable.len(), 1);
        let body = request_body(INPUT, &preview, applicable, "one-object");
        let (status, receipt) = call(
            &app,
            "POST",
            "/api/v1/legacy-migration/approvals",
            Some(&admin_cookie),
            Some(ORIGIN),
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(receipt.as_array().unwrap().len(), 1);
        let replay = call(
            &app,
            "POST",
            "/api/v1/legacy-migration/approvals",
            Some(&admin_cookie),
            Some(ORIGIN),
            body,
        )
        .await;
        assert_eq!(replay.0, StatusCode::OK);
        assert_eq!(replay.1, receipt);
        let changed_input = format!("{INPUT} ");
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/legacy-migration/approvals",
                Some(&admin_cookie),
                Some(ORIGIN),
                request_body(
                    &changed_input,
                    &preview,
                    vec![receipt[0]["key"].as_str().unwrap().into()],
                    "one-object",
                ),
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
        let (_, stepped) = call(
            &app,
            "POST",
            "/api/v1/legacy-migration/batches/one-object/step",
            Some(&admin_cookie),
            Some(ORIGIN),
            json!({"limit":1}),
        )
        .await;
        assert_eq!(stepped[0]["outcome"], "applied");
        let queried = call(
            &app,
            "GET",
            "/api/v1/legacy-migration/batches/one-object/receipts",
            Some(&admin_cookie),
            None,
            Value::Null,
        )
        .await;
        assert_eq!(queried.0, StatusCode::OK);
        assert_eq!(queried.1[0]["outcome"], "applied");
        let rollback = call(
            &app,
            "POST",
            "/api/v1/legacy-migration/batches/one-object/rollback-previews",
            Some(&admin_cookie),
            Some(ORIGIN),
            Value::Null,
        )
        .await;
        assert_eq!(rollback.0, StatusCode::OK);
        assert_eq!(rollback.1["items"][0]["reason"], Value::Null);
        let (status, done) = call(
            &app,
            "POST",
            "/api/v1/legacy-migration/batches/one-object/rollbacks",
            Some(&admin_cookie),
            Some(ORIGIN),
            json!({"preview_id":rollback.1["id"],"limit":1}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(done[0]["reason"], Value::Null);
        let replay_after_rollback = call(
            &app,
            "POST",
            "/api/v1/legacy-migration/approvals",
            Some(&admin_cookie),
            Some(ORIGIN),
            request_body(
                INPUT,
                &preview,
                vec![
                    preview["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|i| i["applicable"] == true)
                        .unwrap()["key"]
                        .as_str()
                        .unwrap()
                        .into(),
                ],
                "one-object",
            ),
        )
        .await;
        assert_eq!(replay_after_rollback.0, StatusCode::OK);
        assert_eq!(replay_after_rollback.1[0]["outcome"], "applied");
        // 当前候选真实注册适配只在此显式隔离装配可达。
        sqlx::raw_sql(include_str!("../../../crates/migration-apply/fixtures/registered-groups.sql"))
            .execute(&pool).await.unwrap();
        let rule_input = include_str!("../../../crates/migration-apply/fixtures/reviewed-rule.json");
        let rule_value: Value = serde_json::from_str(rule_input).unwrap();
        sqlx::query("INSERT INTO intake_plans(key,version,spec) VALUES('reviewed_simulation',1,$1)")
            .bind(&rule_value["review"]["rules"][0]["spec"]["plan"]).execute(&pool).await.unwrap();
        // 将会话置于刷新阈值外，证明预演不会提交候选中间件的活动更新。
        sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '2 minutes'")
            .execute(&pool).await.unwrap();
        let session_before: Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(s) ORDER BY token_digest) FROM access_sessions s")
            .fetch_one(&pool).await.unwrap();
        let before_rule = fingerprint(&pool).await;
        let (status, preview) = call(&app,"POST","/api/v1/legacy-migration/previews",Some(&admin_cookie),Some(ORIGIN),json!({"input":rule_input})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(fingerprint(&pool).await,before_rule);
        let session_after: Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(s) ORDER BY token_digest) FROM access_sessions s")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(session_before, session_after);
        let row = preview["items"].as_array().unwrap().iter()
            .find(|i| i["key"].as_str().unwrap().starts_with("reviewed_rule:")).unwrap();
        assert_eq!(row["applicable"],true);
        let approval = request_body(rule_input,&preview,vec![row["key"].as_str().unwrap().into()],"http-rule");
        assert_eq!(call(&app,"POST","/api/v1/legacy-migration/approvals",Some(&admin_cookie),Some(ORIGIN),approval.clone()).await.0,StatusCode::OK);
        let (status, receipt) = call(&app,"POST","/api/v1/legacy-migration/batches/http-rule/step",Some(&admin_cookie),Some(ORIGIN),json!({"limit":1})).await;
        assert_eq!(status,StatusCode::OK);
        assert_eq!(receipt[0]["outcome"],"applied");
        assert_eq!(call(&app,"POST","/api/v1/legacy-migration/approvals",Some(&admin_cookie),Some(ORIGIN),approval).await.1,receipt);
        let enabled: bool = sqlx::query_scalar("SELECT (spec->>'enabled')::boolean FROM intake_rule_versions")
            .fetch_one(&pool).await.unwrap();
        assert!(!enabled);
        assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM intake_jobs").fetch_one(&pool).await.unwrap(),0);
        assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM intake_executions").fetch_one(&pool).await.unwrap(),0);
        let (status, rb) = call(&app,"POST","/api/v1/legacy-migration/batches/http-rule/rollback-previews",Some(&admin_cookie),Some(ORIGIN),Value::Null).await;
        assert_eq!(status,StatusCode::OK);
        assert_eq!(rb["items"][0]["reason"],Value::Null);
        let (status, rb) = call(&app,"POST","/api/v1/legacy-migration/batches/http-rule/rollbacks",Some(&admin_cookie),Some(ORIGIN),json!({"preview_id":rb["id"],"limit":1})).await;
        assert_eq!(status,StatusCode::OK);
        assert_eq!(rb[0]["reason"],Value::Null);
        assert_eq!(sqlx::query_scalar::<_, i64>("SELECT current_version FROM intake_rules").fetch_one(&pool).await.unwrap(),2);
        assert!(sqlx::query_scalar::<_, bool>("SELECT deleted FROM intake_rule_versions WHERE version=2").fetch_one(&pool).await.unwrap());
        let before_revoke = fingerprint(&pool).await;
        sqlx::query("DELETE FROM access_grants WHERE actor_id=$1")
            .bind(admin)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/legacy-migration/previews",
                Some(&admin_cookie),
                Some(ORIGIN),
                json!({"input":INPUT})
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(before_revoke, fingerprint(&pool).await);
        assert!(reader > 0);
    })
    .catch_unwind()
    .await;
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await
        .unwrap();
    api_manger_runtime::close_pool(&root).await.unwrap();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn control_router_rejects_non_isolated_database_before_ledger_access() {
    if std::env::var("MIGRATION_CONTROL_ISOLATED").as_deref() != Ok("1") {
        return;
    }
    let root = DatabaseConfig::from_env().unwrap().pool();
    sqlx::query("CREATE DATABASE migration_control_negative")
        .execute(&root)
        .await
        .unwrap();
    let url = std::env::var("DATABASE_URL").unwrap();
    let mut parsed = url::Url::parse(&url).unwrap();
    parsed.set_path("/migration_control_negative");
    let negative = DatabaseConfig::parse(parsed.as_str()).unwrap().pool();
    let schema = format!(
        "negative_{}",
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    );
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&negative)
        .await
        .unwrap();
    let options = negative
        .connect_options()
        .as_ref()
        .clone()
        .options([("search_path", schema.as_str())]);
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .connect_with(options)
        .await
        .unwrap();
    let result = std::panic::AssertUnwindSafe(async {
        sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
        provision(&pool).await;
        sqlx::query("UPDATE legacy_migration_controls SET enabled=true")
            .execute(&pool)
            .await
            .unwrap();
        let app =
            api_server::router_with_migration_control(pool.clone(), config(), "legacy_fixture")
                .unwrap();
        let cookie = login(&app, "migration_admin").await;
        let (status, _) = call(
            &app,
            "POST",
            "/api/v1/legacy-migration/previews",
            Some(&cookie),
            Some(ORIGIN),
            json!({"input":INPUT}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM legacy_migration_batches")
                .fetch_one(&pool)
                .await
                .unwrap(),
            0
        );
    })
    .catch_unwind()
    .await;
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&negative)
        .await
        .unwrap();
    negative.close().await;
    sqlx::query("DROP DATABASE migration_control_negative")
        .execute(&root)
        .await
        .unwrap();
    api_manger_runtime::close_pool(&root).await.unwrap();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

use futures_util::FutureExt;
