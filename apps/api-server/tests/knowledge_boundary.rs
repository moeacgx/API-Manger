//! 合成知识服务回归；数据库执行仅允许后续 Linux 隔离 CI，不能代表生产证据。
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use tower::ServiceExt;

#[tokio::test]
async fn knowledge_routes_are_installed_and_disabled_without_trusted_assembly() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1/unused")
        .unwrap();
    pool.close().await;
    let response = api_server::router(pool)
        .oneshot(
            Request::builder()
                .uri("/api/v1/ops/knowledge/target/entry/history")
                .header("origin", "https://localhost")
                .header(
                    "cookie",
                    format!("__Host-api_manger_session={}", "a".repeat(64)),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["error"]["code"],
        "knowledge_not_configured"
    );
}

fn path(action: &str) -> String {
    format!("/api/v1/ops/knowledge/target/entry/{action}")
}

#[tokio::test]
async fn entry_index_rejects_invalid_queries_bodies_paths_and_headers_before_database() {
    let app = closed_app(true).await;
    let base = "/api/v1/ops/knowledge/target/entries";
    let cookie = format!("__Host-api_manger_session={}", "a".repeat(64));
    for query in [
        "limit=0",
        "limit=11",
        "limit=01",
        "limit=+1",
        "limit=1&limit=1",
        "after=",
        "after=a&after=b",
        "after=%",
        "after=%2",
        "after=%GG",
        "after=%FF",
        "after=%C0%AF",
        "after=%00",
        "after=%252F",
        "after=a+b",
        "after=a=b",
        "limit=%31",
        "target=never-echo-input",
        "limit=1&",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain([format!("after={}", "a".repeat(97)), "x".repeat(321)])
    {
        check(
            &app,
            Request::builder()
                .uri(format!("{base}?{query}"))
                .header("origin", "https://localhost")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    for body in ["x", "never-echo-input"] {
        check(
            &app,
            Request::builder()
                .uri(base)
                .header("origin", "https://localhost")
                .header("cookie", &cookie)
                .body(Body::from(body))
                .unwrap(),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    for selector in ["%FF".to_owned(), "%252F".to_owned(), "a".repeat(97)] {
        check(
            &app,
            Request::builder()
                .uri(format!("/api/v1/ops/knowledge/{selector}/entries"))
                .header("origin", "https://localhost")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    for origin in [None, Some("null"), Some("https://foreign.invalid")] {
        let mut req = Request::builder().uri(base).header("cookie", &cookie);
        if let Some(origin) = origin {
            req = req.header("origin", origin);
        }
        check(
            &app,
            req.body(Body::empty()).unwrap(),
            StatusCode::FORBIDDEN,
        )
        .await;
    }
    for (header, value, status) in [
        ("origin", "https://localhost", StatusCode::FORBIDDEN),
        ("sec-fetch-site", "cross-site", StatusCode::FORBIDDEN),
        (
            "authorization",
            "Bearer never-echo-input",
            StatusCode::UNAUTHORIZED,
        ),
        (
            "cookie",
            "__Host-api_manger_session=malformed",
            StatusCode::UNAUTHORIZED,
        ),
    ] {
        check(
            &app,
            Request::builder()
                .uri(base)
                .header("origin", "https://localhost")
                .header("cookie", &cookie)
                .header(header, value)
                .body(Body::empty())
                .unwrap(),
            status,
        )
        .await;
    }
    check(
        &app,
        Request::builder()
            .uri(base)
            .header("origin", "https://localhost")
            .body(Body::empty())
            .unwrap(),
        StatusCode::UNAUTHORIZED,
    )
    .await;
    check(
        &app,
        Request::builder()
            .method("POST")
            .uri(base)
            .body(Body::empty())
            .unwrap(),
        StatusCode::METHOD_NOT_ALLOWED,
    )
    .await;
    let disabled = closed_app(false).await;
    let response = disabled
        .oneshot(
            Request::builder()
                .uri(base)
                .header("origin", "https://localhost")
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["vary"], "Cookie, Origin, Sec-Fetch-Site");
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["error"]["code"],
        "knowledge_not_configured"
    );
}
async fn closed_app(enabled: bool) -> axum::Router {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1/unused")
        .unwrap();
    pool.close().await;
    let app = api_server::router(pool.clone());
    if enabled {
        api_server::knowledge_http::TrustedKnowledge::new(
            pool,
            api_manger_ops_assistant::store::Unconfigured,
            api_manger_ops_assistant::store::Unconfigured,
        )
        .install(app)
    } else {
        app
    }
}
async fn check(app: &axum::Router, request: Request<Body>, expected: StatusCode) {
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), expected);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["vary"], "Cookie, Origin, Sec-Fetch-Site");
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    let body = std::str::from_utf8(&body).unwrap();
    assert!(!body.contains("never-echo-input"));
    assert!(serde_json::from_str::<serde_json::Value>(body).unwrap()["error"]["code"].is_string());
}
#[tokio::test]
async fn cookies_and_strict_origins_precede_database_and_commands() {
    let app = closed_app(true).await;
    for action in ["revisions", "rollback"] {
        for origin in [None, Some("null"), Some("https://foreign.invalid")] {
            let mut req = Request::builder().method("POST").uri(path(action)).header(
                "cookie",
                format!("__Host-api_manger_session={}", "a".repeat(64)),
            );
            if let Some(origin) = origin {
                req = req.header("origin", origin);
            }
            check(
                &app,
                req.body(Body::from("never-echo-input")).unwrap(),
                StatusCode::FORBIDDEN,
            )
            .await;
        }
        check(
            &app,
            Request::builder()
                .method("POST")
                .uri(path(action))
                .header("origin", "https://localhost")
                .header("authorization", "Bearer never-echo-input")
                .body(Body::empty())
                .unwrap(),
            StatusCode::UNAUTHORIZED,
        )
        .await;
        check(
            &app,
            Request::builder()
                .method("POST")
                .uri(path(action))
                .header("origin", "https://localhost")
                .header(
                    "cookie",
                    "__Host-api_manger_session=a; __Host-api_manger_session=b",
                )
                .body(Body::empty())
                .unwrap(),
            StatusCode::UNAUTHORIZED,
        )
        .await;
        check(
            &app,
            Request::builder()
                .method("POST")
                .uri(path(action))
                .header("origin", "https://localhost")
                .header("origin", "https://localhost")
                .body(Body::empty())
                .unwrap(),
            StatusCode::FORBIDDEN,
        )
        .await;
    }
    check(
        &app,
        Request::builder()
            .uri(path("history"))
            .header(
                "cookie",
                format!("__Host-api_manger_session={}", "a".repeat(64)),
            )
            .body(Body::empty())
            .unwrap(),
        StatusCode::FORBIDDEN,
    )
    .await;
}
#[tokio::test]
async fn command_dtos_reject_authority_claims_and_bound_body_before_database() {
    let app = closed_app(true).await;
    let valid = serde_json::json!({"expected_head":0,"lesson":"CheckTraffic","status":"Reviewed","reason":"UserConfirmation"});
    for field in [
        "evidence",
        "actor",
        "authorization",
        "instance",
        "target",
        "ownership",
        "expected_business_version",
        "expected_evidence_version",
        "now",
        "prompt",
    ] {
        let mut body = valid.clone();
        body[field] = "never-echo-input".into();
        let req = Request::builder()
            .method("POST")
            .uri(path("revisions"))
            .header("origin", "https://localhost")
            .header(
                "cookie",
                format!("__Host-api_manger_session={}", "a".repeat(64)),
            )
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        check(&app, req, StatusCode::UNPROCESSABLE_ENTITY).await;
    }
    for (action,body,status) in [
        ("rollback",r#"{"expected_head":1,"source":2}"#.to_owned(),StatusCode::UNPROCESSABLE_ENTITY),
        ("revisions",r#"{"expected_head":0,"lesson":"Unknown","status":"Hypothesis","reason":"AgentSuggestion"}"#.to_owned(),StatusCode::FORBIDDEN),
        ("revisions","x".repeat(2049),StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        check(&app,Request::builder().method("POST").uri(path(action)).header("origin","https://localhost")
            .header("cookie",format!("__Host-api_manger_session={}","a".repeat(64))).header("content-type","application/json")
            .body(Body::from(body)).unwrap(),status).await;
    }
}
#[tokio::test]
async fn history_is_bounded_and_requires_a_fixed_cursor_on_followup_pages() {
    let app = closed_app(true).await;
    for query in [
        "limit=0",
        "limit=11",
        "limit=1&limit=1",
        "after=1",
        "through=-1",
        "instance=1",
        "evidence=true",
        "after=01",
    ] {
        check(
            &app,
            Request::builder()
                .uri(format!("{}?{query}", path("history")))
                .header("origin", "https://localhost")
                .header(
                    "cookie",
                    format!("__Host-api_manger_session={}", "a".repeat(64)),
                )
                .body(Body::empty())
                .unwrap(),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    let disabled = closed_app(false).await;
    for action in ["revisions", "rollback"] {
        check(
            &disabled,
            Request::builder()
                .method("POST")
                .uri(path(action))
                .header("origin", "https://localhost")
                .header(
                    "cookie",
                    format!("__Host-api_manger_session={}", "a".repeat(64)),
                )
                .body(Body::empty())
                .unwrap(),
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await;
    }
    assert_eq!(
        disabled
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health/live")
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn unusable_cookie_shape_is_401_for_all_configured_knowledge_routes() {
    let app = closed_app(true).await;
    for (method, action) in [
        ("GET", "history"),
        ("POST", "revisions"),
        ("POST", "rollback"),
    ] {
        for cookie in [None, Some("__Host-api_manger_session=malformed")] {
            let mut request = Request::builder()
                .method(method)
                .uri(path(action))
                .header("origin", "https://localhost")
                .header("content-type", "application/json");
            if let Some(cookie) = cookie {
                request = request.header("cookie", cookie);
            }
            let response = app
                .clone()
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(response.headers()["cache-control"], "no-store");
            let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["error"]["code"], "unauthenticated");
            assert!(!body.to_string().contains("malformed"));
        }
    }
}
