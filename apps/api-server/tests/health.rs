use api_manger_runtime::DatabaseConfig;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use tower::ServiceExt;

async fn assert_response(app: Router, path: &str, status: StatusCode, body: &str) {
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        app.oneshot(Request::builder().uri(path).body(Body::empty()).unwrap()),
    )
    .await
    .expect("健康检查必须有界")
    .unwrap();
    assert_eq!(response.status(), status);
    assert_eq!(response.headers()["content-type"], "application/json");
    let actual = to_bytes(response.into_body(), 1024).await.unwrap();
    assert_eq!(&actual[..], body.as_bytes());
}

#[tokio::test]
async fn liveness_is_independent_of_failed_readiness() {
    let pool = DatabaseConfig::parse("postgres://dev:secret_marker@127.0.0.1/dev")
        .unwrap()
        .pool();
    pool.close().await;
    let app = api_server::router(pool);
    assert_response(
        app.clone(),
        "/api/v1/health/live",
        StatusCode::OK,
        r#"{"status":"live"}"#,
    )
    .await;
    assert_response(
        app.clone(),
        "/api/v1/health/ready",
        StatusCode::SERVICE_UNAVAILABLE,
        r#"{"status":"not_ready"}"#,
    )
    .await;
    assert_response(
        app,
        "/api/v1/health/live",
        StatusCode::OK,
        r#"{"status":"live"}"#,
    )
    .await;
}

#[tokio::test]
async fn unresponsive_database_is_bounded_and_never_leaks_credentials() {
    // 接受 TCP 但不回应 PostgreSQL 握手，验证真正的超时路径。
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let pool = DatabaseConfig::parse(&format!(
        "postgres://dev:secret_marker@{addr}/private_database"
    ))
    .unwrap()
    .pool();
    let app = api_server::router(pool.clone());
    let stalled = async {
        let (_socket, _) = listener.accept().await.unwrap();
        std::future::pending::<()>().await;
    };
    tokio::select! {
        _ = stalled => unreachable!(),
        _ = async {
            tokio::join!(
                assert_response(app.clone(), "/api/v1/health/ready", StatusCode::SERVICE_UNAVAILABLE, r#"{"status":"not_ready"}"#),
                assert_response(app, "/api/v1/health/live", StatusCode::OK, r#"{"status":"live"}"#),
            );
        } => {},
    }
    api_manger_runtime::close_pool(&pool).await.unwrap();
}

#[cfg(feature = "postgres-integration")]
#[tokio::test]
async fn real_postgres_reports_ready() {
    // CI 显式启用，缺失环境变量或数据库不可用直接失败，不跳过。
    let pool = DatabaseConfig::from_env()
        .expect("集成测试必须配置独立 PostgreSQL")
        .pool();
    assert_response(
        api_server::router(pool.clone()),
        "/api/v1/health/ready",
        StatusCode::OK,
        r#"{"status":"ready"}"#,
    )
    .await;
    api_manger_runtime::close_pool(&pool).await.unwrap();
}
