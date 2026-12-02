use api_manger_runtime::DatabaseConfig;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use tower::ServiceExt;

#[tokio::test]
async fn setup_and_credentials_require_same_origin_cookie_without_database() {
    let pool = DatabaseConfig::parse("postgres://fixture:fixture@127.0.0.1/fixture")
        .unwrap()
        .pool();
    pool.close().await;
    let app = api_server::router(pool);
    for path in [
        "/api/v1/access/setup/commands",
        "/api/v1/access/credentials",
    ] {
        for (origin, cookie, expected) in [
            (
                "https://foreign.example",
                "__Host-api_manger_session=ignored",
                StatusCode::FORBIDDEN,
            ),
            ("https://localhost", "", StatusCode::UNAUTHORIZED),
            (
                "https://localhost",
                "__Host-api_manger_session=a; __Host-api_manger_session=b",
                StatusCode::UNAUTHORIZED,
            ),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(path)
                        .header("origin", origin)
                        .header("cookie", cookie)
                        .header("authorization", "Bearer cannot-authorize")
                        .header("content-type", "application/json")
                        .body(Body::from(r#"{"candidate":"never-echo-candidate"}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
            assert_eq!(response.headers()["cache-control"], "no-store");
            let body = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            assert!(
                !std::str::from_utf8(&body)
                    .unwrap()
                    .contains("never-echo-candidate")
            );
        }
    }
    for path in [
        "/api/v1/access/setup",
        "/api/v1/access/credentials?instance_id=1&purpose=downstream_admin",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("authorization", "Bearer cannot-authorize")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn current_session_requires_authentication_without_contacting_database() {
    let pool = DatabaseConfig::parse("postgres://fixture:fixture@127.0.0.1/fixture")
        .unwrap()
        .pool();
    pool.close().await;
    let response = api_server::router(pool)
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/session")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn mutations_reject_missing_foreign_null_and_cross_site_origins() {
    let pool = DatabaseConfig::parse("postgres://fixture:fixture@127.0.0.1/fixture")
        .unwrap()
        .pool();
    pool.close().await;
    let app = api_server::router(pool);
    for path in ["/api/v1/auth/login", "/api/v1/auth/logout"] {
        for origin in [
            None,
            Some("null"),
            Some("https://evil.example"),
            Some("http://localhost"),
            Some("https://localhost.evil.example"),
        ] {
            let mut request = Request::builder()
                .method("POST")
                .uri(path)
                .header("content-type", "application/json");
            if let Some(origin) = origin {
                request = request.header("origin", origin);
            }
            let response = app
                .clone()
                .oneshot(
                    request
                        .body(Body::from(
                            r#"{"login":"admin","password":"do-not-echo-this"}"#,
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert_eq!(response.headers()["cache-control"], "no-store");
            let bytes = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            assert_eq!(&bytes[..], b"{\"status\":\"forbidden\"}");
        }
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(path)
                    .header("origin", "https://localhost")
                    .header("sec-fetch-site", "cross-site")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
}

#[tokio::test]
async fn bearer_and_duplicate_cookies_never_authenticate() {
    let pool = DatabaseConfig::parse("postgres://fixture:fixture@127.0.0.1/fixture")
        .unwrap()
        .pool();
    pool.close().await;
    let app = api_server::router(pool);
    for cookie in [
        "other=secret",
        "__Host-api_manger_session=bad",
        "__Host-api_manger_session=a; __Host-api_manger_session=b",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/auth/session")
                    .header("authorization", "Bearer development-token")
                    .header("cookie", cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn malformed_login_never_reflects_submitted_body() {
    let pool = DatabaseConfig::parse("postgres://fixture:fixture@127.0.0.1/fixture")
        .unwrap()
        .pool();
    pool.close().await;
    let response = api_server::router(pool)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", "https://localhost")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"password":"do-not-echo-this","unknown_secret":"private"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .unwrap();
    assert_eq!(&bytes[..], b"{\"status\":\"invalid_request\"}");
}

#[test]
fn initialization_rejects_non_interactive_input_without_echo() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_api-server"))
        .arg("--init-admin")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("交互终端")
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_api-server"))
        .args(["--init-admin", "do-not-echo-this"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        !String::from_utf8(output.stderr)
            .unwrap()
            .contains("do-not-echo-this")
    );
}

#[tokio::test]
async fn local_http_router_uses_a_separate_cookie_and_explicit_origin() {
    let pool = DatabaseConfig::parse("postgres://fixture:fixture@127.0.0.1/fixture")
        .unwrap()
        .pool();
    pool.close().await;
    let local = api_server::router_with_auth(
        pool.clone(),
        api_server::auth::AuthConfig::parse(
            "http://127.0.0.1:8080",
            true,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap(),
    );
    for (origin, expected) in [
        ("https://localhost", StatusCode::FORBIDDEN),
        ("http://127.0.0.1:8080", StatusCode::SERVICE_UNAVAILABLE),
    ] {
        let response = local
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/auth/login")
                    .header("origin", origin)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"login":"admin","password":"do-not-echo-this"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }
    for (router, cookie) in [
        (local, "__Host-api_manger_session"),
        (api_server::router(pool), "api_manger_local_session"),
    ] {
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/v1/auth/session")
                    .header("cookie", format!("{cookie}={}", "a".repeat(64)))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn no_http_initialization_or_state_changing_get_routes_exist() {
    let pool = DatabaseConfig::parse("postgres://fixture:fixture@127.0.0.1/fixture")
        .unwrap()
        .pool();
    pool.close().await;
    let app = api_server::router(pool);
    for (method, path, status) in [
        ("POST", "/api/v1/auth/initialize", StatusCode::NOT_FOUND),
        ("GET", "/api/v1/auth/login", StatusCode::METHOD_NOT_ALLOWED),
        ("GET", "/api/v1/auth/logout", StatusCode::METHOD_NOT_ALLOWED),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
}

#[tokio::test]
async fn business_routes_never_accept_static_bearer_or_implicit_origin() {
    let pool = DatabaseConfig::parse("postgres://fixture:fixture@127.0.0.1/fixture")
        .unwrap()
        .pool();
    pool.close().await;
    let app = api_server::router(pool);
    for (method, path) in [
        ("GET", "/api/v1/catalog/sites"),
        ("POST", "/api/v1/catalog/sites"),
        ("GET", "/api/v1/intake/rules"),
        ("POST", "/api/v1/intake/jobs/manual"),
        ("POST", "/api/v1/discovery/sources/x/imports"),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("authorization", "Bearer development-token")
                    .header("x-role", "administrator")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    for origin in [None, Some("https://evil.example"), Some("null")] {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/v1/catalog/sites")
            .header(
                "cookie",
                format!("__Host-api_manger_session={}", "a".repeat(64)),
            );
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::from("{}")).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
}
