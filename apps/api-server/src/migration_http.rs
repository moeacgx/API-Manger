//! 仅显式隔离装配注册的管理员迁移 API；只返回脱敏预演和回执。
use super::*;
use api_manger_migration_apply::{
    Approval, Error as MigrationError, IsolatedMigration, PlannedItem,
};
use axum::extract::rejection::JsonRejection;

const BODY_LIMIT: usize = 1_600_000;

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

fn service(state: &AppState) -> Result<&IsolatedMigration, MigrationError> {
    state.migration.as_ref().ok_or(MigrationError::Disabled)
}
fn safe_item(item: PlannedItem) -> PreviewItem {
    let status = if item.evidence["status"] == "skipped" {
        "skipped"
    } else if item.draft.is_some() && item.reason.is_none() {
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

pub(super) fn routes() -> Router<AppState> {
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
    Extension(state): Extension<AppState>,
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
    Extension(state): Extension<AppState>,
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
    Extension(state): Extension<AppState>,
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
    Extension(state): Extension<AppState>,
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
    Extension(state): Extension<AppState>,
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
    Extension(state): Extension<AppState>,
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
