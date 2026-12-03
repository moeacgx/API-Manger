#![cfg(feature = "postgres-integration")]
//! 合成目录与正式 Cookie 路由，未登记目标必须失败关闭，不调用供应商。
use api_manger_access::{Access, Secret, postgres::PostgresStore};
use api_manger_catalog::{Catalog, CreateSite};
use api_manger_runtime::DatabaseConfig;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

async fn call(
    app: &Router,
    cookie: &str,
    method: &str,
    path: &str,
    origin: Option<&str>,
    value: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("cookie", cookie)
        .header("content-type", "application/json");
    if let Some(origin) = origin {
        request = request.header("origin", origin);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(value.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 100_000).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

#[tokio::test]
async fn quality_cookie_commands_are_versioned_and_unregistered_targets_stay_blocked() {
    let root = DatabaseConfig::from_env().expect("仅隔离 CI 数据库").pool();
    let schema = format!(
        "quality_http_{}",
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
        .max_connections(5)
        .connect_with(options)
        .await
        .unwrap();
    sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
    let access = Access::new(PostgresStore::new(pool.clone()));
    access
        .initialize(
            "quality_http",
            Secret::new("synthetic-quality-passphrase".into()),
        )
        .await
        .unwrap();
    let token = access
        .login(
            "quality_http",
            Secret::new("synthetic-quality-passphrase".into()),
        )
        .await
        .unwrap();
    let cookie = format!("__Host-api_manger_session={}", token.as_str());
    let app = api_server::router_with_auth(
        pool.clone(),
        api_server::auth::AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap(),
    );
    let catalog = Catalog::new(pool.clone());
    let site = catalog
        .create_site(CreateSite {
            name: "质量合成站".into(),
            entry_url: "https://quality.example.test".into(),
        })
        .await
        .unwrap();
    let group = catalog
        .insert_group(&site.id, "quality", "合成分组", "", true)
        .await
        .unwrap();
    let line = catalog
        .insert_line(&group, "synthetic-model", "合成模型", true)
        .await
        .unwrap();
    let spec = json!({"name":"Cookie 质量计划","enabled":true,"selections":[{"line_id":line,"group_id":group,"checks":[{"kind":"availability","required":true,"samples":1,"minimum_samples":1}]}],"rounds":1,"interval_seconds":1,"minimum_observation_seconds":0,"sample_observation_ms":0,"periodic_seconds":null,"maximum_concurrency":1,"round_requests":1,"round_timeout_seconds":5,"request_timeout_seconds":1,"line_budget":{"requests":10,"tokens":40960,"cost_micros_cny":10},"plan_budget":{"requests":10,"tokens":40960,"cost_micros_cny":10},"cache_policy":null});
    let path = "/api/v1/quality/plans/cookie_quality";
    let command = json!({"expected_version":0,"spec":spec});
    for origin in [None, Some("https://foreign.invalid")] {
        assert_eq!(
            call(&app, &cookie, "PUT", path, origin, command.clone())
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM quality_plans")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let (status, saved) = call(
        &app,
        &cookie,
        "PUT",
        path,
        Some("https://localhost"),
        command.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["version"], 1);
    assert_eq!(
        call(
            &app,
            &cookie,
            "PUT",
            path,
            Some("https://localhost"),
            command
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let (status, read) = call(&app, &cookie, "GET", path, None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read["version"], 1);
    let (status, _) = call(
        &app,
        &cookie,
        "POST",
        &format!("{path}/executions"),
        Some("https://localhost"),
        json!({"expected_version":1,"operation_key":"cookie_run"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let (job, status, reason): (String, String, String) =
        sqlx::query_as("SELECT id,status,reason FROM quality_jobs WHERE plan_key='cookie_quality'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "blocked");
    assert_eq!(reason, "target_not_registered");
    assert_eq!(
        call(
            &app,
            &cookie,
            "GET",
            &format!("/api/v1/quality/jobs/{job}"),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    let worker = api_manger_quality_jobs::QualityJobs::worker(pool.clone());
    assert!(worker.claim().await.unwrap().is_none());
    let requests: i64 = sqlx::query_scalar("SELECT count(*) FROM quality_requests")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(requests, 0);
    // 格式错误先拒绝；格式合法但不存在的附件经会话鉴权后返回 404。
    assert_eq!(
        call(
            &app,
            &cookie,
            "GET",
            "/api/v1/quality/jobs/missing/artifacts/qa-missing",
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let missing_artifact = format!(
        "/api/v1/quality/jobs/missing/artifacts/qa-{}",
        "0".repeat(64)
    );
    assert_eq!(
        call(&app, &cookie, "GET", &missing_artifact, None, Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, "", "GET", &missing_artifact, None, Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await
        .unwrap();
    root.close().await;
}
