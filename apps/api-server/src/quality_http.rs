//! 正式 Cookie/同源路由；所有写命令还会在业务事务中重验权限。
use super::*;
use api_manger_quality_jobs::{Error as QualityError, domain::*};

struct QualityHttpError(QualityError);
impl From<QualityError> for QualityHttpError {
    fn from(e: QualityError) -> Self {
        Self(e)
    }
}
impl IntoResponse for QualityHttpError {
    fn into_response(self) -> Response {
        let (status, code) = match self.0 {
            QualityError::Invalid => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_input"),
            QualityError::Unauthenticated => (StatusCode::UNAUTHORIZED, "unauthenticated"),
            QualityError::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            QualityError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            QualityError::Conflict => (StatusCode::CONFLICT, "version_conflict"),
            QualityError::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
        auth_error(
            status,
            code,
            "质量操作未完成，请按原因码核对会话、范围或版本",
        )
    }
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/quality/plans", get(plans))
        .route("/api/v1/quality/plans/{key}", get(plan).put(save))
        .route("/api/v1/quality/plans/{key}/executions", post(enqueue))
        .route("/api/v1/quality/plans/{key}/evidence", get(history))
        .route("/api/v1/quality/executions/{id}", get(operation))
        .route("/api/v1/quality/jobs/{id}", get(job))
        .route("/api/v1/quality/jobs/{id}/cancel", post(cancel))
        .route("/api/v1/quality/jobs/{id}/candidate", get(candidate))
        .layer(DefaultBodyLimit::max(65536))
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanQuery {
    after: Option<String>,
}
async fn plans(
    Extension(s): Extension<AppState>,
    Query(q): Query<PlanQuery>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok(Json(
        s.quality.plans(q.after.as_deref().unwrap_or("")).await?,
    ))
}
async fn plan(
    Extension(s): Extension<AppState>,
    Path(key): Path<String>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok(Json(s.quality.plan(&key).await?))
}
async fn save(
    Extension(s): Extension<AppState>,
    Path(key): Path<String>,
    Json(input): Json<SavePlan>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok(Json(s.quality.save(&key, input).await?))
}
async fn enqueue(
    Extension(s): Extension<AppState>,
    Path(key): Path<String>,
    Json(input): Json<Enqueue>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok((
        StatusCode::ACCEPTED,
        Json(s.quality.enqueue(&key, input).await?),
    ))
}
async fn history(
    Extension(s): Extension<AppState>,
    Path(key): Path<String>,
    Query(input): Query<History>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok(Json(s.quality.history(&key, input).await?))
}
async fn operation(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok(Json(s.quality.operation(&id).await?))
}
async fn job(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok(Json(s.quality.job(&id).await?))
}
async fn cancel(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<Cancel>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok(Json(s.quality.cancel(&id, input).await?))
}
async fn candidate(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok(Json(s.quality.candidate(&id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use tower::ServiceExt;

    #[tokio::test]
    async fn quality_routes_require_cookie_and_same_origin_before_database_work() {
        let pool = api_manger_runtime::DatabaseConfig::parse(
            "postgres://synthetic:synthetic@127.0.0.1/unused",
        )
        .unwrap()
        .pool();
        pool.close().await;
        for path in [
            "/api/v1/quality/plans",
            "/api/v1/quality/jobs/id",
            "/api/v1/quality/jobs/id/candidate",
            "/api/v1/quality/plans/key/evidence",
        ] {
            let request = Request::builder()
                .uri(path)
                .header("authorization", "Bearer obsolete-m1-fixture")
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                router(pool.clone())
                    .oneshot(request)
                    .await
                    .unwrap()
                    .status(),
                StatusCode::UNAUTHORIZED
            );
        }
        let config = auth::AuthConfig::parse(
            "http://127.0.0.1:8080",
            true,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap();
        for origin in [None, Some("https://untrusted.invalid")] {
            let mut request = Request::builder()
                .method("PUT")
                .uri("/api/v1/quality/plans/key")
                .header(
                    "cookie",
                    format!("api_manger_local_session={}", "a".repeat(64)),
                )
                .header("content-type", "application/json");
            if let Some(origin) = origin {
                request = request.header("origin", origin);
            }
            assert_eq!(
                router_with_auth(pool.clone(), config.clone())
                    .oneshot(request.body(Body::from("{}")).unwrap())
                    .await
                    .unwrap()
                    .status(),
                StatusCode::FORBIDDEN
            );
        }
    }
}
