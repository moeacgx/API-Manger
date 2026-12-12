use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use tower::ServiceExt;
#[tokio::test]
async fn static_assets_never_serve_source_config_or_unknown_api() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/static-contract");
    std::fs::create_dir_all(root.join("assets")).unwrap();
    std::fs::write(
        root.join("index.html"),
        "<!doctype html><main>fixture</main>",
    )
    .unwrap();
    std::fs::write(root.join("assets/app.js"), "export const fixture=true").unwrap();
    std::fs::write(root.join("assets/config.env"), "not-public").unwrap();
    let app = api_server::static_assets::mount(Router::new(), &root).unwrap();
    for (path, status) in [
        ("/", StatusCode::OK),
        ("/assets/app.js", StatusCode::OK),
        ("/api/v1/unknown", StatusCode::NOT_FOUND),
        ("/api", StatusCode::NOT_FOUND),
        ("/.env", StatusCode::NOT_FOUND),
        ("/src/main.ts", StatusCode::NOT_FOUND),
        ("/assets/../index.html", StatusCode::NOT_FOUND),
        ("/assets/%2e%2e/index.html", StatusCode::NOT_FOUND),
        ("/assets/config.env", StatusCode::NOT_FOUND),
    ] {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{path}");
        if status == StatusCode::OK {
            assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        }
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        assert!(!body.windows(10).any(|w| w == b"not-public"));
    }
    std::fs::remove_dir_all(root).unwrap();
}
