//! 显式构建目录挂载；仅发布入口与编译资产，不接管 API 或任意文件。
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
};

pub fn mount(app: Router, root: &Path) -> Result<Router, &'static str> {
    let root = root.canonicalize().map_err(|_| "静态构建目录不可用")?;
    if !root.join("index.html").is_file() {
        return Err("静态构建入口缺失");
    }
    let root = Arc::new(root);
    Ok(app.fallback(move |request: Request<Body>| serve(root.clone(), request)))
}
async fn serve(root: Arc<PathBuf>, request: Request<Body>) -> Response {
    let path = request.uri().path();
    if !matches!(request.method().as_str(), "GET" | "HEAD")
        || path.starts_with("/api/")
        || path == "/api"
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let relative = if path == "/" {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    if relative != "index.html" && relative != "favicon.svg" && !relative.starts_with("assets/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !relative
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
        || Path::new(relative)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mime = match Path::new(relative).extension().and_then(|e| e.to_str()) {
        Some("html") if relative == "index.html" => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let relative = relative.to_owned();
    let bytes = tokio::task::spawn_blocking(move || {
        let file = root.join(relative).canonicalize().ok()?;
        if !file.starts_with(root.as_path())
            || !file.is_file()
            || file.metadata().ok()?.len() > 8_388_608
        {
            return None;
        }
        std::fs::read(file).ok()
    })
    .await
    .ok()
    .flatten();
    let Some(bytes) = bytes else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut response = if request.method() == "HEAD" {
        Body::empty()
    } else {
        Body::from(bytes)
    }
    .into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, mime.parse().expect("固定 MIME"));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().expect("固定头"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        "nosniff".parse().expect("固定头"),
    );
    response
}
