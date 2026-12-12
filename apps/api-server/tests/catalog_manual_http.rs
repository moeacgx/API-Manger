//! 无数据库纯 HTTP 回归：正式入口必须先经过 Cookie / Origin 门禁。
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tower::ServiceExt;

#[tokio::test]
async fn manual_routes_require_cookie_before_body_and_never_accept_bearer() {
    let app = api_server::router(PgPoolOptions::new().connect_lazy_with(PgConnectOptions::new()));
    for path in [
        "/api/v1/catalog/sites/site/groups/manual",
        "/api/v1/catalog/groups/group/lines/manual",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(path)
                    .header("authorization", "Bearer fixture-only")
                    .header("origin", "https://localhost")
                    .header("content-type", "application/json")
                    .body(Body::from("invalid json"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(response.headers()["cache-control"], "no-store");
        let value: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
        assert_eq!(value["error"]["code"], "unauthenticated");
    }
}

#[tokio::test]
async fn manual_origin_and_duplicate_headers_are_rejected_without_database_access() {
    let app = api_server::router(PgPoolOptions::new().connect_lazy_with(PgConnectOptions::new()));
    for path in [
        "/api/v1/catalog/sites/site/groups/manual",
        "/api/v1/catalog/groups/group/lines/manual",
    ] {
        for case in [
            "missing",
            "cross-origin",
            "duplicate-origin",
            "cross-site",
            "duplicate-fetch",
        ] {
            let mut req = Request::builder()
                .method("POST")
                .uri(path)
                .header(
                    "cookie",
                    format!("__Host-api_manger_session={}", "a".repeat(64)),
                )
                .header("content-type", "application/json");
            req = match case {
                "missing" => req,
                "cross-origin" => req.header("origin", "https://evil.invalid"),
                "duplicate-origin" => req
                    .header("origin", "https://localhost")
                    .header("origin", "https://localhost"),
                "cross-site" => req
                    .header("origin", "https://localhost")
                    .header("sec-fetch-site", "cross-site"),
                _ => req
                    .header("origin", "https://localhost")
                    .header("sec-fetch-site", "same-origin")
                    .header("sec-fetch-site", "same-origin"),
            };
            let response = app
                .clone()
                .oneshot(req.body(Body::from("{}")).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{case}");
            assert_eq!(response.headers()["cache-control"], "no-store");
            let value: serde_json::Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap())
                    .unwrap();
            assert_eq!(value["error"]["code"], "forbidden");
        }
    }
}

#[tokio::test]
async fn manual_paths_do_not_open_fixture_or_wrong_parent_routes() {
    let app = api_server::router(PgPoolOptions::new().connect_lazy_with(PgConnectOptions::new()));
    for path in [
        "/api/v1/catalog/sites/s/groups",
        "/api/v1/catalog/groups/g/lines",
        "/api/v1/catalog/lines/l/groups/manual",
        "/api/v1/catalog/sites/s/lines/manual",
        "/api/v1/catalog/groups/g/groups/manual",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn manual_non_post_methods_cannot_bypass_cookie() {
    let app = api_server::router(PgPoolOptions::new().connect_lazy_with(PgConnectOptions::new()));
    for path in [
        "/api/v1/catalog/sites/site/groups/manual",
        "/api/v1/catalog/groups/group/lines/manual",
    ] {
        for method in ["GET", "HEAD", "PUT", "PATCH", "DELETE", "OPTIONS"] {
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
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{method} {path}"
            );
            assert_eq!(response.headers()["cache-control"], "no-store");
        }
    }
}
