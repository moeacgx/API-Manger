use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tower::ServiceExt;

#[tokio::test]
async fn site_connection_requires_cookie_and_same_origin_before_parsing() {
    let pool = PgPoolOptions::new().connect_lazy_with(PgConnectOptions::new());
    let app = api_server::router(pool);
    let path = "/api/v1/catalog/sites/synthetic-site/api-connection";
    for (method, suffix, cookie, origin, fetch_site, status, code) in [
        (
            "GET",
            "",
            false,
            None,
            None,
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
        ),
        (
            "POST",
            "/test",
            false,
            None,
            None,
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
        ),
        (
            "PUT",
            "",
            true,
            None,
            None,
            StatusCode::FORBIDDEN,
            "forbidden",
        ),
        (
            "POST",
            "/test",
            true,
            Some("https://elsewhere.example"),
            None,
            StatusCode::FORBIDDEN,
            "forbidden",
        ),
        (
            "GET",
            "",
            true,
            None,
            Some("cross-site"),
            StatusCode::FORBIDDEN,
            "forbidden",
        ),
        (
            "PUT",
            "",
            true,
            Some("https://localhost"),
            Some("same-site"),
            StatusCode::FORBIDDEN,
            "forbidden",
        ),
    ] {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{path}{suffix}"))
            .header(header::AUTHORIZATION, "Bearer synthetic-fixture")
            .header(header::CONTENT_TYPE, "application/json");
        if cookie {
            request = request.header(
                header::COOKIE,
                format!("__Host-api_manger_session={}", "a".repeat(64)),
            );
        }
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        if let Some(fetch_site) = fetch_site {
            request = request.header("sec-fetch-site", fetch_site);
        }
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            app.clone()
                .oneshot(request.body(Body::from("invalid-json")).unwrap()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response.status(), status, "{method} {suffix}");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["error"]["code"], code);
    }
}
