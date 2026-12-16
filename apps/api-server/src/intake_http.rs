//! HTTP 只解析输入；管理员校验由父路由统一执行。
use super::*;
use api_manger_intake::{
    Error as IntakeError,
    domain::RuleSpec,
    executions::EnqueueRequest,
    postgres::{ExpectedVersion, JobSearch, Manual, Pagination, UpdateRule},
};

mod preflight;
mod trials;
struct IntakeHttpError(IntakeError);
impl From<IntakeError> for IntakeHttpError {
    fn from(error: IntakeError) -> Self {
        Self(error)
    }
}
impl IntoResponse for IntakeHttpError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self.0 {
            IntakeError::Unauthenticated => {
                (StatusCode::UNAUTHORIZED, "unauthenticated", "需要有效会话")
            }
            IntakeError::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "无权访问"),
            IntakeError::Invalid => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_input",
                "入库参数无效；仅支持明确标记的模拟方案，新建规则须停用",
            ),
            IntakeError::NotFound => (StatusCode::NOT_FOUND, "not_found", "入库规则或任务不存在"),
            IntakeError::Conflict => (
                StatusCode::CONFLICT,
                "version_conflict",
                "规则预期版本已变化，或同一方案版本内容不一致；请刷新后重试",
            ),
            IntakeError::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                "入库服务暂不可用",
            ),
        };
        auth_error(status, code, message)
    }
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/intake/trials",
            get(trials::list).post(trials::start),
        )
        .route("/api/v1/intake/preflight", get(preflight::list))
        .route("/api/v1/intake/trials/batch", post(trials::batch))
        .route("/api/v1/intake/trials/{id}/stop", post(trials::stop))
        .route("/api/v1/intake/trials/{id}/decision", post(trials::decide))
        .route("/api/v1/intake/rules", get(rules).post(create))
        .route(
            "/api/v1/intake/rules/{id}",
            get(rule).put(update).delete(delete),
        )
        .route("/api/v1/intake/rules/{id}/preview", post(preview))
        .route("/api/v1/intake/rules/{id}/enqueue", post(enqueue))
        .route("/api/v1/intake/executions/{id}", get(execution))
        .route("/api/v1/intake/executions/{id}/items", get(execution_items))
        .route("/api/v1/intake/jobs/manual", post(manual))
        .route("/api/v1/intake/jobs", get(jobs))
        .route("/api/v1/intake/jobs/{id}", get(job))
        .route(
            "/api/v1/intake/jobs/{id}/approval",
            get(approval).post(decide),
        )
}
async fn rules(Extension(s): Extension<AppState>) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok(Json(serde_json::json!({"items":s.intake.rules().await?})))
}
async fn rule(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok(Json(s.intake.rule(&id).await?))
}
async fn create(
    Extension(s): Extension<AppState>,
    Json(input): Json<RuleSpec>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok((StatusCode::CREATED, Json(s.intake.create(input).await?)))
}
async fn update(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<UpdateRule>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok(Json(s.intake.update(&id, input).await?))
}
async fn delete(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Query(input): Query<ExpectedVersion>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    s.intake.delete(&id, input.expected_version).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn preview(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Query(query): Query<Pagination>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok(Json(s.intake.preview(&id, &query).await?))
}
async fn enqueue(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<EnqueueRequest>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok((
        StatusCode::ACCEPTED,
        Json(s.intake.enqueue(&id, input).await?),
    ))
}
async fn manual(
    Extension(s): Extension<AppState>,
    Json(input): Json<Manual>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok(Json(s.intake.manual(input).await?))
}
async fn jobs(
    Extension(s): Extension<AppState>,
    Query(input): Query<JobSearch>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok(Json(s.intake.jobs(&input).await?))
}
async fn job(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok(Json(s.intake.job(&id).await?))
}

async fn approval(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok(Json(s.intake.approval(&id).await?))
}

async fn decide(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<api_manger_intake::approvals::ApprovalCommand>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok(Json(s.intake.decide(&id, input).await?))
}

async fn execution(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok(Json(s.intake.execution(&id).await?))
}
async fn execution_items(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Query(query): Query<Pagination>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    Ok(Json(s.intake.execution_items(&id, &query).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::to_bytes, http::Request};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    async fn request(
        app: Router,
        method: &str,
        path: &str,
        body: Value,
        auth: bool,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json");
        if auth {
            builder = builder.header("authorization", "Bearer intake-test-token");
        }
        let response = app
            .oneshot(builder.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let value = serde_json::from_slice(&bytes)
            .unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        (status, value)
    }
    fn spec(key: &str) -> Value {
        json!({"name":"模拟规则","tag_keys":["codex_plus"],"match_mode":"any","max_multiplier":"0.25",
            "plan":{"key":key,"version":1,"executor":"deterministic_simulation","rounds":2,"checks":["availability"]},
            "target":{"instance_id":"fixture","group_id":"target"}})
    }
    #[tokio::test]
    async fn all_intake_routes_require_admin_and_strict_requests() {
        let pool =
            api_manger_runtime::DatabaseConfig::parse("postgres://dev:unreachable@127.0.0.1/dev")
                .unwrap()
                .pool();
        pool.close().await;
        let app = router_with_admin(pool, Some(Arc::from("intake-test-token")));
        for (method, path) in [
            ("GET", "/api/v1/intake/rules"),
            ("POST", "/api/v1/intake/rules"),
            ("GET", "/api/v1/intake/rules/x"),
            ("PUT", "/api/v1/intake/rules/x"),
            ("DELETE", "/api/v1/intake/rules/x?expected_version=1"),
            ("POST", "/api/v1/intake/rules/x/preview"),
            ("POST", "/api/v1/intake/rules/x/enqueue"),
            ("POST", "/api/v1/intake/jobs/manual"),
            ("GET", "/api/v1/intake/jobs"),
            ("GET", "/api/v1/intake/jobs/x"),
            ("GET", "/api/v1/intake/jobs/x/approval"),
            ("POST", "/api/v1/intake/jobs/x/approval"),
        ] {
            assert_eq!(
                request(app.clone(), method, path, json!({}), false).await.0,
                StatusCode::UNAUTHORIZED
            );
        }
        assert_eq!(
            request(
                app.clone(),
                "GET",
                "/api/v1/intake/jobs?status=real_passed",
                Value::Null,
                true
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            request(
                app.clone(),
                "GET",
                "/api/v1/intake/jobs?hidden_category=codex",
                Value::Null,
                true
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            request(
                app.clone(),
                "PUT",
                "/api/v1/intake/rules/x",
                json!({"rule":spec("test")}),
                true
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let mut real = spec("test");
        real["plan"]["executor"] = json!("real");
        assert_eq!(
            request(app.clone(), "POST", "/api/v1/intake/rules", real, true)
                .await
                .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let mut enabled = spec("test");
        enabled["enabled"] = json!(true);
        assert_eq!(
            request(app.clone(), "POST", "/api/v1/intake/rules", enabled, true)
                .await
                .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let (status, error) = request(app, "GET", "/api/v1/intake/rules", Value::Null, true).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(error["error"]["code"], "unavailable");
        assert!(!error.to_string().contains("postgres"));
    }

    #[cfg(feature = "postgres-integration")]
    #[tokio::test]
    async fn http_rule_lifecycle_preview_and_queue_contract() {
        let pool = api_manger_runtime::DatabaseConfig::from_env()
            .expect("CI 隔离 PostgreSQL")
            .pool();
        let app = router_with_admin(pool.clone(), Some(Arc::from("intake-test-token")));
        let key = format!(
            "httptest{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        );
        let (status, rule) = request(
            app.clone(),
            "POST",
            "/api/v1/intake/rules",
            spec(&key),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(rule["version"], 1);
        assert_eq!(rule["enabled"], false);
        let id = rule["id"].as_str().unwrap();
        let path = format!("/api/v1/intake/rules/{id}");
        let mut updated = spec(&key);
        updated["enabled"] = json!(true);
        let body = json!({"expected_version":1,"rule":updated});
        let (status, result) = request(app.clone(), "PUT", &path, body.clone(), true).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["version"], 2);
        assert_eq!(
            request(app.clone(), "PUT", &path, body, true).await.0,
            StatusCode::CONFLICT
        );
        let (status, preview) = request(
            app.clone(),
            "POST",
            &format!("{path}/preview"),
            Value::Null,
            true,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(preview["rule_version"], 2);
        assert_eq!(preview["simulated"], true);
        assert!(preview["items"].is_array());
        assert_eq!(
            request(
                app.clone(),
                "POST",
                &format!("{path}/enqueue"),
                json!({"expected_version":1}),
                true
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
        let (status, jobs) = request(
            app.clone(),
            "POST",
            &format!("{path}/enqueue"),
            json!({"expected_version":2}),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(jobs["execution"]["status"], "queued");
        assert_eq!(jobs["execution"]["processed"], 0);
        assert_eq!(jobs["replayed"], false);
        let execution_id = jobs["execution"]["id"].as_str().unwrap();
        let (status, progress) = request(
            app.clone(),
            "GET",
            &format!("/api/v1/intake/executions/{execution_id}"),
            Value::Null,
            true,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(progress["id"], execution_id);
        let (status, items) = request(
            app.clone(),
            "GET",
            &format!("/api/v1/intake/executions/{execution_id}/items?limit=1"),
            Value::Null,
            true,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(items["limit"], 1);
        let (status, manual) = request(
            app.clone(),
            "POST",
            "/api/v1/intake/jobs/manual",
            json!({"line_ids":["missing-line"],"max_multiplier":"0.25","plan":spec(&key)["plan"]}),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(manual["excluded"][0]["reasons"][0], "line_not_found");
        let (status, list) = request(
            app.clone(),
            "GET",
            &format!("/api/v1/intake/jobs?rule_id={id}&source=rule&status=queued&page=1&limit=1"),
            Value::Null,
            true,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list["page"], 1);
        assert_eq!(list["limit"], 1);
        assert_eq!(
            request(
                app.clone(),
                "DELETE",
                &format!("{path}?expected_version=2"),
                Value::Null,
                true
            )
            .await
            .0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            request(app, "GET", &path, Value::Null, true).await.0,
            StatusCode::NOT_FOUND
        );
        api_manger_runtime::close_pool(&pool).await.unwrap();
    }
}
