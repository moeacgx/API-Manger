//! 仅显式隔离装配注册的管理员迁移 API；只返回脱敏预演和回执。
use super::*;
use api_manger_migration_apply::{
    Approval, Error as MigrationError, IsolatedMigration, PlannedItem,
};
use axum::extract::rejection::JsonRejection;

const BODY_LIMIT: usize = 1_600_000;

#[derive(Clone)]
struct MigrationState {
    pool: PgPool,
    auth: auth::AuthConfig,
    scope: String,
    identity: Option<api_manger_access::authorization::RequestIdentity>,
}

pub(super) fn router(pool: PgPool, auth: auth::AuthConfig, scope: String) -> Router {
    let state = MigrationState {
        pool,
        auth,
        scope,
        identity: None,
    };
    routes()
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            request_identity,
        ))
        .with_state(state)
}

/// 复用候选 Cookie 与精确 Origin 解析，权限锁定由服务事务完成。
/// 不调用会刷新会话的 installation(write)，拒绝和只读预演均无写入。
async fn request_identity(
    State(mut state): State<MigrationState>,
    headers: HeaderMap,
    mut request: axum::extract::Request,
    next: Next,
) -> Response {
    let identity = match state.auth.session(&headers).and_then(|token| {
        api_manger_access::authorization::RequestIdentity::from_cookie(&token)
            .map_err(auth::HttpError)
    }) {
        Ok(identity) => identity,
        Err(error) => return error.into_response(),
    };
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    ) && let Err(error) = state.auth.check_origin(&headers)
    {
        return error.into_response();
    }
    // 在解析请求正文前拒绝失效会话与非管理员；不刷新会话活动。
    let authorized = async {
        let mut tx = state
            .pool
            .begin()
            .await
            .map_err(|_| api_manger_access::Error::Unavailable)?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await
            .map_err(|_| api_manger_access::Error::Unavailable)?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await
            .map_err(|_| api_manger_access::Error::Unavailable)?;
        let actor = identity.lock(&mut tx).await?;
        if actor.role != api_manger_access::Role::Administrator {
            return Err(api_manger_access::Error::Forbidden);
        }
        tx.rollback()
            .await
            .map_err(|_| api_manger_access::Error::Unavailable)
    }
    .await;
    if let Err(error) = authorized {
        return auth::HttpError(error).into_response();
    }
    state.identity = Some(identity);
    request.extensions_mut().insert(state);
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputRequest {
    input: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalRequest {
    input: String,
    preview_id: String,
    approved_item_keys: Vec<String>,
    operation_key: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepRequest {
    limit: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RollbackRequest {
    preview_id: String,
    limit: usize,
}

#[derive(Serialize)]
struct PreviewItem {
    key: String,
    old_keys: Vec<String>,
    status: &'static str,
    applicable: bool,
    reason: Option<String>,
}
#[derive(Serialize)]
struct SafePreview {
    id: String,
    plan_id: String,
    control_version: i64,
    items: Vec<PreviewItem>,
}
#[derive(Serialize)]
struct SafeReceipt {
    key: String,
    outcome: String,
    reason: Option<String>,
    object_ref: Option<String>,
    before_version: Option<i64>,
    after_version: Option<i64>,
    old_keys: Vec<String>,
}
#[derive(Serialize)]
struct SafeRollbackItem {
    key: String,
    reason: Option<String>,
    object_ref: Option<String>,
}
#[derive(Serialize)]
struct SafeRollback {
    id: String,
    items: Vec<SafeRollbackItem>,
}
#[derive(Serialize)]
struct ApiError {
    error: ErrorDetail,
}

fn service(state: &MigrationState) -> Result<IsolatedMigration, MigrationError> {
    let identity = state.identity.clone().ok_or(MigrationError::Forbidden)?;
    Ok(
        IsolatedMigration::new(state.pool.clone(), identity, state.scope.clone())
            .with_registered_groups(Arc::new(
                api_manger_migration_apply::IsolatedFixtureRegisteredGroups,
            )),
    )
}
fn safe_item(item: PlannedItem) -> PreviewItem {
    let status = if item.evidence["status"] == "skipped" {
        "skipped"
    } else if (item.draft.is_some() || item.rule.is_some()) && item.reason.is_none() {
        "applicable"
    } else {
        "review"
    };
    PreviewItem {
        key: item.key,
        old_keys: item.old_keys,
        status,
        applicable: status == "applicable",
        reason: item.reason,
    }
}
fn safe_receipt(value: api_manger_migration_apply::Receipt) -> SafeReceipt {
    SafeReceipt {
        key: value.key,
        outcome: value.outcome,
        reason: value.reason,
        object_ref: value.object_ref,
        before_version: value.before_version,
        after_version: value.after_version,
        old_keys: value.old_keys,
    }
}
fn error(error: MigrationError) -> Response {
    let (status, code, message) = match error {
        MigrationError::Input | MigrationError::Plan | MigrationError::Approval => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_request",
            "迁移请求无效或批准范围不匹配",
        ),
        MigrationError::Limit => (
            StatusCode::PAYLOAD_TOO_LARGE,
            "request_limit",
            "请求或处理数量超出限制",
        ),
        MigrationError::Conflict => (
            StatusCode::CONFLICT,
            "version_conflict",
            "预演、范围或对象版本已变化",
        ),
        MigrationError::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "无权访问迁移作用域"),
        MigrationError::Disabled => (StatusCode::FORBIDDEN, "disabled", "隔离迁移入口未启用"),
        MigrationError::Database => (
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "隔离迁移暂不可用",
        ),
    };
    (
        status,
        Json(ApiError {
            error: ErrorDetail { code, message },
        }),
    )
        .into_response()
}
fn json_error(_: JsonRejection) -> Response {
    error(MigrationError::Input)
}

fn routes() -> Router<MigrationState> {
    Router::new()
        .route("/api/v1/legacy-migration/previews", post(preview))
        .route("/api/v1/legacy-migration/approvals", post(approve))
        .route(
            "/api/v1/legacy-migration/batches/{operation}/step",
            post(step),
        )
        .route(
            "/api/v1/legacy-migration/batches/{operation}/receipts",
            get(receipts),
        )
        .route(
            "/api/v1/legacy-migration/batches/{operation}/rollback-previews",
            post(rollback_preview),
        )
        .route(
            "/api/v1/legacy-migration/batches/{operation}/rollbacks",
            post(rollback),
        )
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
}

async fn preview(
    Extension(state): Extension<MigrationState>,
    body: Result<Json<InputRequest>, JsonRejection>,
) -> Response {
    let Json(body) = match body {
        Ok(v) => v,
        Err(e) => return json_error(e),
    };
    match service(&state) {
        Err(e) => error(e),
        Ok(service) => match service.preview(body.input.as_bytes()).await {
            Err(e) => error(e),
            Ok(value) => Json(SafePreview {
                id: value.id,
                plan_id: value.plan_id,
                control_version: value.control_version,
                items: value.items.into_iter().map(safe_item).collect(),
            })
            .into_response(),
        },
    }
}
async fn approve(
    Extension(state): Extension<MigrationState>,
    body: Result<Json<ApprovalRequest>, JsonRejection>,
) -> Response {
    let Json(body) = match body {
        Ok(v) => v,
        Err(e) => return json_error(e),
    };
    let request = Approval {
        operation_key: body.operation_key,
        preview_id: body.preview_id,
        approved_item_keys: body.approved_item_keys,
    };
    match service(&state) {
        Err(e) => error(e),
        Ok(service) => match service.approve(body.input.as_bytes(), request).await {
            Err(e) => error(e),
            Ok(rows) => {
                Json(rows.into_iter().map(safe_receipt).collect::<Vec<_>>()).into_response()
            }
        },
    }
}
async fn step(
    Extension(state): Extension<MigrationState>,
    Path(operation): Path<String>,
    body: Result<Json<StepRequest>, JsonRejection>,
) -> Response {
    let Json(body) = match body {
        Ok(v) => v,
        Err(e) => return json_error(e),
    };
    match service(&state) {
        Err(e) => error(e),
        Ok(service) => match service.step(&operation, body.limit).await {
            Err(e) => error(e),
            Ok(rows) => {
                Json(rows.into_iter().map(safe_receipt).collect::<Vec<_>>()).into_response()
            }
        },
    }
}
async fn receipts(
    Extension(state): Extension<MigrationState>,
    Path(operation): Path<String>,
) -> Response {
    match service(&state) {
        Err(e) => error(e),
        Ok(service) => match service.receipts(&operation).await {
            Err(e) => error(e),
            Ok(rows) => {
                Json(rows.into_iter().map(safe_receipt).collect::<Vec<_>>()).into_response()
            }
        },
    }
}
async fn rollback_preview(
    Extension(state): Extension<MigrationState>,
    Path(operation): Path<String>,
) -> Response {
    match service(&state) {
        Err(e) => error(e),
        Ok(service) => match service.rollback_preview(&operation).await {
            Err(e) => error(e),
            Ok(value) => Json(SafeRollback {
                id: value.id,
                items: value
                    .items
                    .into_iter()
                    .map(|i| SafeRollbackItem {
                        key: i.key,
                        reason: i.reason,
                        object_ref: i.object_ref,
                    })
                    .collect(),
            })
            .into_response(),
        },
    }
}
async fn rollback(
    Extension(state): Extension<MigrationState>,
    Path(operation): Path<String>,
    body: Result<Json<RollbackRequest>, JsonRejection>,
) -> Response {
    let Json(body) = match body {
        Ok(v) => v,
        Err(e) => return json_error(e),
    };
    match service(&state) {
        Err(e) => error(e),
        Ok(service) => match service
            .rollback(&operation, &body.preview_id, body.limit)
            .await
        {
            Err(e) => error(e),
            Ok(rows) => Json(
                rows.into_iter()
                    .map(|i| SafeRollbackItem {
                        key: i.key,
                        reason: i.reason,
                        object_ref: i.object_ref,
                    })
                    .collect::<Vec<_>>(),
            )
            .into_response(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewed_disabled_rule_is_exposed_only_when_proof_has_no_reason() {
        let plan = api_manger_migration_apply::prepare(
            include_bytes!("../../../crates/migration-apply/fixtures/reviewed-rule.json"),
            "legacy_fixture",
        )
        .unwrap();
        let mut item = plan.items.into_iter().find(|i| i.rule.is_some()).unwrap();
        assert!(safe_item(item.clone()).applicable);
        item.reason = Some("registered_group_missing".into());
        let blocked = safe_item(item);
        assert!(!blocked.applicable);
        assert_eq!(blocked.status, "review");
        assert_eq!(blocked.reason.as_deref(), Some("registered_group_missing"));
    }
}
