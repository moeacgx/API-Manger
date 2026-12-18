//! 正式 Cookie/同源路由；所有写命令还会在业务事务中重验权限。
use super::*;
use api_manger_quality_jobs::postgres::PlanDefaults;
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
        .route(
            "/api/v1/quality/plan-defaults",
            get(defaults).put(save_defaults),
        )
        .route("/api/v1/quality/targets/{line}", get(target))
        .route("/api/v1/quality/targets", get(targets))
        .route(
            "/api/v1/quality/group-availability",
            get(group_availability),
        )
        .route("/api/v1/quality/plans", get(plans))
        .route("/api/v1/quality/plans/{key}", get(plan).put(save))
        .route("/api/v1/quality/plans/{key}/executions", post(enqueue))
        .route("/api/v1/quality/plans/{key}/evidence", get(history))
        .route(
            "/api/v1/quality/plans/{key}/channel-comparison",
            get(channel_comparison),
        )
        .route("/api/v1/quality/executions/{id}", get(operation))
        .route("/api/v1/quality/jobs/{id}", get(job))
        .route("/api/v1/quality/jobs/{id}/cancel", post(cancel))
        .route("/api/v1/quality/jobs/{id}/candidate", get(candidate))
        .route("/api/v1/quality/jobs/{id}/artifacts", get(artifacts))
        .route(
            "/api/v1/quality/jobs/{id}/artifacts/{reference}",
            get(download),
        )
        .route(
            "/api/v1/quality/jobs/{id}/drawing-preview",
            get(drawing_preview),
        )
        .layer(DefaultBodyLimit::max(65536))
}
async fn defaults(
    Extension(s): Extension<AppState>,
) -> Result<Json<PlanDefaults>, QualityHttpError> {
    Ok(Json(s.quality.plan_defaults().await?))
}

async fn target(
    Extension(s): Extension<AppState>,
    Path(line): Path<String>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok((
        [("cache-control", "no-store")],
        Json(s.quality.inspect_target(&line).await?),
    ))
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetQuery {
    q: Option<String>,
    page: Option<i64>,
}

async fn targets(
    Extension(s): Extension<AppState>,
    Query(q): Query<TargetQuery>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok((
        [("cache-control", "no-store")],
        Json(
            s.quality
                .search_targets(q.q.as_deref().unwrap_or(""), q.page.unwrap_or(1))
                .await?,
        ),
    ))
}

async fn save_defaults(
    Extension(s): Extension<AppState>,
    Json(input): Json<PlanDefaults>,
) -> Result<Json<PlanDefaults>, QualityHttpError> {
    Ok(Json(s.quality.save_plan_defaults(input).await?))
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanQuery {
    after: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupQuery {
    groups: String,
    model: Option<String>,
}

async fn group_availability(
    Extension(state): Extension<AppState>,
    Query(query): Query<GroupQuery>,
) -> Result<impl IntoResponse, QualityHttpError> {
    let groups: Vec<String> =
        serde_json::from_str(&query.groups).map_err(|_| QualityError::Invalid)?;
    let result = state
        .quality
        .group_availability(&groups, query.model.as_deref())
        .await?;
    Ok(([("cache-control", "no-store")], Json(result)))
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
async fn channel_comparison(
    Extension(s): Extension<AppState>,
    Path(key): Path<String>,
    Query(input): Query<api_manger_quality_jobs::comparison::ComparisonQuery>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok((
        [("cache-control", "no-store")],
        Json(s.quality.channel_comparison(&key, input).await?),
    ))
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
            "/api/v1/quality/plans/key/channel-comparison",
            "/api/v1/quality/jobs/id/artifacts",
            "/api/v1/quality/jobs/id/artifacts/qa-test",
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

async fn artifacts(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, QualityHttpError> {
    Ok((
        [("cache-control", "no-store")],
        Json(s.quality.artifacts(&id).await?),
    ))
}
async fn download(
    Extension(s): Extension<AppState>,
    Path((id, reference)): Path<(String, String)>,
) -> Result<Response, QualityHttpError> {
    let artifact = s.quality.download_artifact(&id, &reference).await?;
    Ok(artifact_response(artifact))
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DrawingPreviewQuery {
    round: i32,
    sample_id: String,
}
async fn drawing_preview(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Query(query): Query<DrawingPreviewQuery>,
) -> Result<Response, QualityHttpError> {
    let artifact = s
        .quality
        .drawing_preview(&id, query.round, &query.sample_id)
        .await?;
    Ok((
        [
            ("content-type", "image/png"),
            (
                "content-disposition",
                "inline; filename=drawing-preview.png",
            ),
            ("x-content-type-options", "nosniff"),
            ("content-security-policy", "default-src 'none'; sandbox"),
            ("cache-control", "no-store"),
            ("cross-origin-resource-policy", "same-origin"),
        ],
        artifact.content.to_vec(),
    )
        .into_response())
}
fn artifact_response(artifact: api_manger_quality_jobs::artifacts::ArtifactDownload) -> Response {
    // 强制不透明附件下载，禁止同源内联渲染。
    let disposition = if artifact.png {
        "attachment; filename=artifact.png"
    } else {
        "attachment; filename=artifact.html"
    };
    (
        [
            ("content-type", "application/octet-stream"),
            ("content-disposition", disposition),
            ("x-content-type-options", "nosniff"),
            (
                "content-security-policy",
                "sandbox; default-src 'none'; frame-ancestors 'none'",
            ),
            ("cache-control", "no-store"),
            ("cross-origin-resource-policy", "same-origin"),
        ],
        artifact.content.to_vec(),
    )
        .into_response()
}

#[cfg(test)]
mod artifact_http_tests {
    use super::*;
    #[tokio::test]
    async fn opaque_attachment_headers_and_body_prevent_inline_execution() {
        for png in [false, true] {
            let body = b"<script>fetch('https://never.invalid')</script>";
            let response =
                artifact_response(api_manger_quality_jobs::artifacts::ArtifactDownload {
                    content: body.to_vec().into(),
                    png,
                });
            assert_eq!(
                response.headers()["content-type"],
                "application/octet-stream"
            );
            assert!(
                response.headers()["content-disposition"]
                    .to_str()
                    .unwrap()
                    .starts_with("attachment;")
            );
            assert_eq!(response.headers()["x-content-type-options"], "nosniff");
            assert_eq!(response.headers()["cache-control"], "no-store");
            assert_eq!(
                response.headers()["content-security-policy"],
                "sandbox; default-src 'none'; frame-ancestors 'none'"
            );
            assert_eq!(
                axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap()
                    .as_ref(),
                body
            );
        }
    }
}
