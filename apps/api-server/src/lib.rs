use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use serde::Serialize;
use sqlx::PgPool;

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

pub fn router(pool: PgPool) -> Router {
    Router::new()
        .route("/api/v1/health/live", get(live))
        .route("/api/v1/health/ready", get(ready))
        .with_state(pool)
}

async fn live() -> Json<Health> {
    Json(Health { status: "live" })
}

async fn ready(State(pool): State<PgPool>) -> (StatusCode, Json<Health>) {
    if api_manger_runtime::database_ready(&pool).await {
        (StatusCode::OK, Json(Health { status: "ready" }))
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(Health {
                status: "not_ready",
            }),
        )
    }
}
