//! Cookie 与精确来源门禁下的运营助手 API。
use crate::{auth::AuthConfig, knowledge_http::identity};
use api_manger_intake::agent::{AgentError, PreviewCommand, SettingCommand, Transition};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Serialize;
use sqlx::PgPool;

#[derive(Clone)]
struct StateAgent {
    pool: PgPool,
    auth: AuthConfig,
}
#[derive(Serialize)]
struct ErrorBody {
    error: ErrorDetail,
}
#[derive(Serialize)]
struct ErrorDetail {
    code: &'static str,
    message: &'static str,
}
struct HttpError(AgentError);
impl From<AgentError> for HttpError {
    fn from(e: AgentError) -> Self {
        Self(e)
    }
}
impl IntoResponse for HttpError {
    fn into_response(self) -> Response<Body> {
        let (status, code, message) = match self.0 {
            AgentError::Unauthenticated => {
                (StatusCode::UNAUTHORIZED, "unauthenticated", "需要有效会话")
            }
            AgentError::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "无权访问"),
            AgentError::Invalid => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_input",
                "请求内容无效",
            ),
            AgentError::Changed => (
                StatusCode::CONFLICT,
                "context_changed",
                "审批事实或版本已变化",
            ),
            AgentError::Expired => (StatusCode::CONFLICT, "expired", "审批预览已过期"),
            AgentError::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "agent_unavailable",
                "运营助手暂不可用",
            ),
        };
        let mut response = (
            status,
            Json(ErrorBody {
                error: ErrorDetail { code, message },
            }),
        )
            .into_response();
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
        response.headers_mut().insert(
            header::VARY,
            header::HeaderValue::from_static("Cookie, Origin, Sec-Fetch-Site"),
        );
        response
    }
}
fn identity_for(
    state: &StateAgent,
    headers: &HeaderMap,
    write: bool,
) -> Result<api_manger_access::authorization::RequestIdentity, Response<Body>> {
    if headers.contains_key(header::AUTHORIZATION) {
        let mut response = (
            StatusCode::UNAUTHORIZED,
            Json(ErrorBody {
                error: ErrorDetail {
                    code: "unauthenticated",
                    message: "需要有效会话",
                },
            }),
        )
            .into_response();
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
        response.headers_mut().insert(
            header::VARY,
            header::HeaderValue::from_static("Cookie, Origin, Sec-Fetch-Site"),
        );
        return Err(response);
    }
    identity(&state.auth, headers, write)
}
fn no_store<T: Serialize>(value: T, status: StatusCode) -> Response<Body> {
    let mut response = (status, Json(value)).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response.headers_mut().insert(
        header::VARY,
        header::HeaderValue::from_static("Cookie, Origin, Sec-Fetch-Site"),
    );
    response
}
pub fn router(pool: PgPool, auth: AuthConfig) -> Router {
    Router::new()
        .route("/api/v1/ops/agent/candidates", get(candidates))
        .route("/api/v1/ops/agent/previews", post(preview))
        .route("/api/v1/ops/agent/runs", get(runs))
        .route("/api/v1/ops/agent/runs/{id}/transition", post(transition))
        .route("/api/v1/ops/agent/settings", get(settings))
        .route(
            "/api/v1/ops/agent/settings/{instance_id}",
            put(update_setting),
        )
        .layer(DefaultBodyLimit::max(32768))
        .with_state(StateAgent { pool, auth })
}
async fn candidates(
    State(s): State<StateAgent>,
    headers: HeaderMap,
) -> Result<Response<Body>, Response<Body>> {
    let identity = identity_for(&s, &headers, false)?;
    let page = api_manger_intake::Intake::authorized(s.pool, identity)
        .agent_candidates()
        .await
        .map_err(|e| HttpError(e).into_response())?;
    Ok(no_store(page, StatusCode::OK))
}
async fn preview(
    State(s): State<StateAgent>,
    headers: HeaderMap,
    body: Result<Json<PreviewCommand>, JsonRejection>,
) -> Result<Response<Body>, Response<Body>> {
    let identity = identity_for(&s, &headers, true)?;
    let Json(input) = body.map_err(|_| HttpError(AgentError::Invalid).into_response())?;
    let run = api_manger_intake::Intake::authorized(s.pool, identity)
        .agent_preview(input)
        .await
        .map_err(|e| HttpError(e).into_response())?;
    Ok(no_store(run, StatusCode::CREATED))
}
async fn runs(
    State(s): State<StateAgent>,
    headers: HeaderMap,
) -> Result<Response<Body>, Response<Body>> {
    let identity = identity_for(&s, &headers, false)?;
    let page = api_manger_intake::Intake::authorized(s.pool, identity)
        .agent_runs()
        .await
        .map_err(|e| HttpError(e).into_response())?;
    Ok(no_store(page, StatusCode::OK))
}
async fn transition(
    State(s): State<StateAgent>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<Transition>, JsonRejection>,
) -> Result<Response<Body>, Response<Body>> {
    let identity = identity_for(&s, &headers, true)?;
    let Json(input) = body.map_err(|_| HttpError(AgentError::Invalid).into_response())?;
    let run = api_manger_intake::Intake::authorized(s.pool, identity)
        .agent_transition(&id, input)
        .await
        .map_err(|e| HttpError(e).into_response())?;
    Ok(no_store(run, StatusCode::OK))
}
async fn settings(
    State(s): State<StateAgent>,
    headers: HeaderMap,
) -> Result<Response<Body>, Response<Body>> {
    let identity = identity_for(&s, &headers, false)?;
    let page = api_manger_intake::Intake::authorized(s.pool, identity)
        .agent_settings()
        .await
        .map_err(|e| HttpError(e).into_response())?;
    Ok(no_store(page, StatusCode::OK))
}
async fn update_setting(
    State(s): State<StateAgent>,
    Path(instance): Path<i64>,
    headers: HeaderMap,
    body: Result<Json<SettingCommand>, JsonRejection>,
) -> Result<Response<Body>, Response<Body>> {
    let identity = identity_for(&s, &headers, true)?;
    let Json(input) = body.map_err(|_| HttpError(AgentError::Invalid).into_response())?;
    let setting = api_manger_intake::Intake::authorized(s.pool, identity)
        .agent_update_setting(instance, input)
        .await
        .map_err(|e| HttpError(e).into_response())?;
    Ok(no_store(setting, StatusCode::OK))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use std::time::Duration;
    use tower::ServiceExt;

    fn app() -> Router {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy_with(sqlx::postgres::PgConnectOptions::new());
        router(
            pool,
            AuthConfig::parse(
                "https://localhost",
                false,
                "127.0.0.1:8080".parse().unwrap(),
            )
            .unwrap(),
        )
    }
    async fn call(
        app: Router,
        method: &str,
        path: &str,
        cookie: bool,
        origin: Option<&str>,
        body: &str,
    ) -> Response<Body> {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json");
        if cookie {
            req = req.header(
                "cookie",
                format!("__Host-api_manger_session={}", "a".repeat(64)),
            );
        }
        if let Some(origin) = origin {
            req = req.header("origin", origin);
        }
        tokio::time::timeout(
            Duration::from_secs(2),
            app.oneshot(req.body(Body::from(body.to_owned())).unwrap()),
        )
        .await
        .unwrap()
        .unwrap()
    }
    #[tokio::test]
    async fn first_versioned_routes_enforce_cookie_origin_strict_json_and_no_store() {
        for (cookie, origin, body, expected) in [
            (
                false,
                Some("https://localhost"),
                r#"{"job_id":"j"}"#,
                StatusCode::UNAUTHORIZED,
            ),
            (
                true,
                Some("https://elsewhere.invalid"),
                r#"{"job_id":"j"}"#,
                StatusCode::FORBIDDEN,
            ),
            (
                true,
                Some("https://localhost"),
                r#"{"job_id":"j","scope":"all"}"#,
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
        ] {
            let response = call(
                app(),
                "POST",
                "/api/v1/ops/agent/previews",
                cookie,
                origin,
                body,
            )
            .await;
            assert_eq!(response.status(), expected);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
    }
}
