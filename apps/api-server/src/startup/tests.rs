use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
    routing::get,
};
use std::time::Duration;
use tower::ServiceExt;

fn app() -> Router {
    Router::new()
        .route(
            "/api/v1/health/live",
            get(|| async { axum::Json(serde_json::json!({"status":"live"})) }),
        )
        .route(
            "/api/v1/health/ready",
            get(|| async { axum::Json(serde_json::json!({"status":"ready"})) }),
        )
}

async fn response(app: Router, path: &str, expected: StatusCode, body: &str) {
    let response = app
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), expected);
    assert_eq!(
        &to_bytes(response.into_body(), 1024).await.unwrap()[..],
        body.as_bytes()
    );
}

#[tokio::test]
async fn pending_activation_must_not_block_live_or_closed_readiness() {
    let mut prepared = tokio::time::timeout(
        Duration::from_millis(100),
        prepare(app(), None, std::future::pending),
    )
    .await
    .expect("激活未完成时仍须提供 HTTP")
    .expect("数据库未就绪不是无效启动配置");
    response(
        prepared.app.clone(),
        "/api/v1/health/live",
        StatusCode::OK,
        r#"{"status":"live"}"#,
    )
    .await;
    response(
        prepared.app.clone(),
        "/api/v1/health/ready",
        StatusCode::SERVICE_UNAVAILABLE,
        r#"{"status":"not_ready"}"#,
    )
    .await;
    prepared.activation.stop().await;
}

#[tokio::test]
async fn failed_activation_must_not_terminate_http() {
    let mut prepared = prepare(app(), None, || async { Err(()) })
        .await
        .expect("激活事务失败仍须提供 HTTP");
    response(
        prepared.app.clone(),
        "/api/v1/health/live",
        StatusCode::OK,
        r#"{"status":"live"}"#,
    )
    .await;
    response(
        prepared.app.clone(),
        "/api/v1/health/ready",
        StatusCode::SERVICE_UNAVAILABLE,
        r#"{"status":"not_ready"}"#,
    )
    .await;
    prepared.activation.stop().await;
}

use std::sync::atomic::AtomicUsize;
use tokio::sync::{mpsc, oneshot};

async fn request(app: &Router, method: Method, path: &str) -> Response {
    tokio::time::timeout(
        Duration::from_secs(2),
        app.clone().oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap(),
        ),
    )
    .await
    .expect("进程内请求必须有界")
    .unwrap()
}

async fn wait_for(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while !condition() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("状态转换必须有界");
}

#[tokio::test]
async fn all_business_families_are_closed_before_commit_without_running_original_middleware() {
    let pool = api_manger_runtime::DatabaseConfig::parse(
        "postgres://dev:local_synthetic_only@127.0.0.1/dev",
    )
    .unwrap()
    .pool();
    pool.close().await;
    let auth = api_server::auth::AuthConfig::parse(
        "http://127.0.0.1:8080",
        true,
        "127.0.0.1:8080".parse().unwrap(),
    )
    .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    // 使用正式路由拓扑，外部来源为空；内层计数器证明既有门禁/处理器未被调用。
    let original = api_server::router_with_sources(pool, auth, Vec::new()).route_layer(
        middleware::from_fn(move |req: Request<Body>, next: Next| {
            let calls = observed.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                next.run(req).await
            }
        }),
    );
    let mut prepared = prepare(original, None, std::future::pending).await.unwrap();
    let cases = [
        (
            Method::GET,
            "/api/v1/health/ready",
            json!({"status":"not_ready"}),
        ),
        (
            Method::POST,
            "/api/v1/auth/login",
            json!({"status":"unavailable"}),
        ),
        (
            Method::GET,
            "/api/v1/auth/session",
            json!({"status":"unavailable"}),
        ),
        (
            Method::POST,
            "/api/v1/auth/logout",
            json!({"status":"unavailable"}),
        ),
        (
            Method::GET,
            "/api/v1/access/setup",
            json!({"status":"unavailable"}),
        ),
        (
            Method::POST,
            "/api/v1/access/setup/commands",
            json!({"status":"unavailable"}),
        ),
        (
            Method::GET,
            "/api/v1/access/credentials",
            json!({"status":"unavailable"}),
        ),
        (
            Method::POST,
            "/api/v1/access/credentials",
            json!({"status":"unavailable","operation_id":null}),
        ),
        (
            Method::GET,
            "/api/v1/catalog/sites",
            json!({"error":{"code":"site_startup_pending","message":"站点目录启动检查尚未完成"}}),
        ),
        (
            Method::GET,
            "/api/v1/catalog/sites/exact-a/api-connection",
            json!({"error":{"code":"connection_unavailable","message":"站点 API 连接暂不可用"}}),
        ),
        (
            Method::POST,
            "/api/v1/catalog/sites/exact-a/api-connection/test",
            json!({"error":{"code":"connection_unavailable","message":"站点 API 连接暂不可用"}}),
        ),
        (
            Method::GET,
            "/api/v1/catalog/taxonomy",
            json!({"status":"unavailable"}),
        ),
        (
            Method::GET,
            "/api/v1/discovery/sources",
            json!({"status":"unavailable"}),
        ),
        (
            Method::POST,
            "/api/v1/discovery/sources/test/refresh",
            json!({"status":"unavailable"}),
        ),
        (
            Method::POST,
            "/api/v1/discovery/sources/test/imports",
            json!({"status":"unavailable"}),
        ),
        (
            Method::GET,
            "/api/v1/intake/rules",
            json!({"error":{"code":"unavailable","message":"入库服务暂不可用"}}),
        ),
        (
            Method::GET,
            "/api/v1/quality/plans",
            json!({"error":{"code":"unavailable","message":"质量操作未完成，请按原因码核对会话、范围或版本"}}),
        ),
        (
            Method::GET,
            "/api/v1/finance/home",
            json!({"error":{"code":"finance_unavailable","message":"财务数据暂不可用"}}),
        ),
        (
            Method::GET,
            "/api/v1/operations/home",
            json!({"status":"unavailable"}),
        ),
        (
            Method::GET,
            "/api/v1/traffic/targets",
            json!({"error":{"code":"traffic_history_unavailable"}}),
        ),
        (
            Method::GET,
            "/api/v1/ops/knowledge/test/test/history",
            json!({"error":{"code":"knowledge_unavailable","message":"知识操作未完成，请核对会话、权限、登记或版本"}}),
        ),
        (
            Method::GET,
            "/api/v1/ops/targets",
            json!({"error":{"code":"consultation_unavailable","message":"咨询未完成，请刷新会话、可见目标及来源权限"}}),
        ),
    ];
    for (method, path, body) in cases {
        let response = request(&prepared.app, method, path).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        let actual: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
        assert_eq!(actual, body, "{path}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    for path in [
        "/api",
        "/api/v1/unknown",
        "/api/v1/auth/missing",
        "/api/v1/health/live/extra",
        "/api/v1/catalog/snapshots",
    ] {
        assert_eq!(
            request(&prepared.app, Method::GET, path).await.status(),
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    response(
        prepared.app.clone(),
        "/api/v1/health/live",
        StatusCode::OK,
        r#"{"status":"live"}"#,
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    prepared.activation.stop().await;
}

#[tokio::test]
async fn failure_then_commit_opens_once_and_readiness_keeps_using_original_probe() {
    let probes = Arc::new(AtomicUsize::new(0));
    let database = Arc::new(AtomicBool::new(true));
    let handler_calls = Arc::new(AtomicUsize::new(0));
    let seen_probes = probes.clone();
    let seen_database = database.clone();
    let seen_handlers = handler_calls.clone();
    let original = Router::new()
        .route(
            "/api/v1/health/live",
            get(|| async { Json(json!({"status":"live"})) }),
        )
        .route(
            "/api/v1/health/ready",
            get(move || {
                let probes = seen_probes.clone();
                let database = seen_database.clone();
                async move {
                    probes.fetch_add(1, Ordering::SeqCst);
                    if database.load(Ordering::SeqCst) {
                        (StatusCode::OK, Json(json!({"status":"ready"})))
                    } else {
                        (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(json!({"status":"not_ready"})),
                        )
                    }
                }
            }),
        )
        .route(
            "/api/v1/auth/session",
            get(move || {
                let calls = seen_handlers.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    StatusCode::UNAUTHORIZED
                }
            }),
        );
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempt_count = attempts.clone();
    let (results, mut commits) = mpsc::unbounded_channel();
    let mut prepared = prepare_with_timing(
        original,
        None,
        move || {
            attempt_count.fetch_add(1, Ordering::SeqCst);
            // 每次调用获得独立的提交回执，不以事务开始或请求到达作为成功。
            let (commit, receipt) = oneshot::channel::<Result<(), ()>>();
            results.send(commit).unwrap();
            async move { receipt.await.unwrap() }
        },
        Duration::from_secs(2),
        Duration::from_millis(10),
    )
    .unwrap();
    let first = commits.recv().await.unwrap();
    assert_eq!(
        request(&prepared.app, Method::GET, "/api/v1/auth/session")
            .await
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    first.send(Err(())).unwrap();
    let second = commits.recv().await.unwrap();
    response(
        prepared.app.clone(),
        "/api/v1/health/ready",
        StatusCode::SERVICE_UNAVAILABLE,
        r#"{"status":"not_ready"}"#,
    )
    .await;
    assert_eq!(probes.load(Ordering::SeqCst), 0);
    assert_eq!(handler_calls.load(Ordering::SeqCst), 0);
    second.send(Ok(())).unwrap();
    wait_for(|| prepared.activation.gate.0.load(Ordering::Acquire)).await;
    assert_eq!(
        request(&prepared.app, Method::GET, "/api/v1/auth/session")
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(handler_calls.load(Ordering::SeqCst), 1);
    response(
        prepared.app.clone(),
        "/api/v1/health/ready",
        StatusCode::OK,
        r#"{"status":"ready"}"#,
    )
    .await;
    database.store(false, Ordering::SeqCst);
    response(
        prepared.app.clone(),
        "/api/v1/health/ready",
        StatusCode::SERVICE_UNAVAILABLE,
        r#"{"status":"not_ready"}"#,
    )
    .await;
    assert_eq!(probes.load(Ordering::SeqCst), 2);
    assert!(commits.recv().await.is_none());
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    prepared.activation.stop().await;
}

#[tokio::test]
async fn activation_success_does_not_override_real_readiness_or_cookie_rejection() {
    let pool = api_manger_runtime::DatabaseConfig::parse(
        "postgres://dev:local_synthetic_only@127.0.0.1/dev",
    )
    .unwrap()
    .pool();
    pool.close().await;
    let auth = api_server::auth::AuthConfig::parse(
        "http://127.0.0.1:8080",
        true,
        "127.0.0.1:8080".parse().unwrap(),
    )
    .unwrap();
    let mut prepared = prepare(
        api_server::router_with_sources(pool, auth, Vec::new()),
        None,
        || async { Ok(()) },
    )
    .await
    .unwrap();
    wait_for(|| prepared.activation.gate.0.load(Ordering::Acquire)).await;
    response(
        prepared.app.clone(),
        "/api/v1/health/ready",
        StatusCode::SERVICE_UNAVAILABLE,
        r#"{"status":"not_ready"}"#,
    )
    .await;
    response(
        prepared.app.clone(),
        "/api/v1/auth/session",
        StatusCode::UNAUTHORIZED,
        r#"{"status":"unauthenticated"}"#,
    )
    .await;
    prepared.activation.stop().await;
}

struct PendingAttempt {
    active: Arc<AtomicUsize>,
    dropped: Arc<AtomicUsize>,
}

impl Drop for PendingAttempt {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::SeqCst);
        self.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn timed_out_attempts_are_serial_and_shutdown_drops_pending_activation() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicUsize::new(0));
    let (count, concurrent, cancelled) = (attempts.clone(), active.clone(), dropped.clone());
    let mut prepared = prepare_with_timing(
        app(),
        None,
        move || {
            count.fetch_add(1, Ordering::SeqCst);
            assert_eq!(
                concurrent.fetch_add(1, Ordering::SeqCst),
                0,
                "不得并发激活事务"
            );
            let pending = PendingAttempt {
                active: concurrent.clone(),
                dropped: cancelled.clone(),
            };
            async move {
                let _pending = pending;
                std::future::pending::<Result<(), ()>>().await
            }
        },
        Duration::from_millis(20),
        Duration::from_millis(10),
    )
    .unwrap();
    wait_for(|| attempts.load(Ordering::SeqCst) >= 2 && active.load(Ordering::SeqCst) == 1).await;
    assert!(dropped.load(Ordering::SeqCst) >= 1);
    prepared.activation.stop().await;
    assert_eq!(active.load(Ordering::SeqCst), 0);
    let stopped = attempts.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(70)).await;
    assert_eq!(attempts.load(Ordering::SeqCst), stopped);
    assert_eq!(dropped.load(Ordering::SeqCst), stopped);
    assert!(!prepared.activation.gate.0.load(Ordering::Acquire));
}

#[tokio::test]
async fn shutdown_during_retry_wait_does_not_begin_another_attempt() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let count = attempts.clone();
    let mut prepared = prepare_with_timing(
        app(),
        None,
        move || {
            count.fetch_add(1, Ordering::SeqCst);
            async { Err(()) }
        },
        Duration::from_millis(20),
        Duration::from_millis(50),
    )
    .unwrap();
    wait_for(|| attempts.load(Ordering::SeqCst) == 1).await;
    prepared.activation.stop().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

struct StaticRoot(std::path::PathBuf);
impl StaticRoot {
    fn new() -> Self {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!("startup-static-{}", std::process::id()));
        std::fs::create_dir_all(root.parent().unwrap()).unwrap();
        std::fs::create_dir(&root).expect("只创建本次测试独占目录");
        std::fs::write(root.join("index.html"), "<h1>合成管理端</h1>").unwrap();
        Self(root)
    }
}
impl Drop for StaticRoot {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[tokio::test]
async fn static_entry_is_available_while_unknown_paths_keep_their_contract() {
    let root = StaticRoot::new();
    let mut prepared = prepare(app(), Some(&root.0), std::future::pending)
        .await
        .unwrap();
    response(
        prepared.app.clone(),
        "/",
        StatusCode::OK,
        "<h1>合成管理端</h1>",
    )
    .await;
    let head = request(&prepared.app, Method::HEAD, "/").await;
    assert_eq!(head.status(), StatusCode::OK);
    assert!(to_bytes(head.into_body(), 1024).await.unwrap().is_empty());
    for (method, path) in [
        (Method::GET, "/api/v1/missing"),
        (Method::GET, "/api"),
        (Method::POST, "/"),
        (Method::GET, "/.env"),
        (Method::GET, "/assets/../index.html"),
        (Method::GET, "/login"),
    ] {
        assert_eq!(
            request(&prepared.app, method, path).await.status(),
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    let attempts = Arc::new(AtomicUsize::new(0));
    let count = attempts.clone();
    let invalid = prepare(app(), Some(&root.0.join("missing")), move || {
        count.fetch_add(1, Ordering::SeqCst);
        async { Ok(()) }
    })
    .await;
    assert!(invalid.is_err(), "无效静态配置仍必须拒绝启动");
    assert_eq!(attempts.load(Ordering::SeqCst), 0);
    prepared.activation.stop().await;
}
