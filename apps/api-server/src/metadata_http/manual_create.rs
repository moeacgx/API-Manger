//! 手工新增挂在资料管理 Cookie 门禁内；请求体最多 4096 字节。
use super::*;
use api_manger_catalog::{ManualCreate, ManualCreated, ManualKind};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/catalog/sites/{id}/groups/manual",
            post(create_group),
        )
        .route(
            "/api/v1/catalog/groups/{id}/lines/manual",
            post(create_line),
        )
        .layer(DefaultBodyLimit::max(4096))
}

async fn create(
    state: AppState,
    id: String,
    kind: ManualKind,
    body: Result<Json<ManualCreate>, JsonRejection>,
) -> Result<(StatusCode, Json<ManualCreated>), HttpError> {
    let Json(input) = body.map_err(|_| HttpError(Error::Invalid))?;
    let result = state.catalog.create_manual(kind, &id, &input).await?;
    Ok((StatusCode::CREATED, Json(result)))
}

async fn create_group(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    body: Result<Json<ManualCreate>, JsonRejection>,
) -> Result<(StatusCode, Json<ManualCreated>), HttpError> {
    create(state, id, ManualKind::Group, body).await
}

async fn create_line(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    body: Result<Json<ManualCreate>, JsonRejection>,
) -> Result<(StatusCode, Json<ManualCreated>), HttpError> {
    create(state, id, ManualKind::Line, body).await
}
