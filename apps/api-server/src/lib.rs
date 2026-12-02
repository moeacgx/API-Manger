use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use serde::Serialize;
use sqlx::PgPool;
pub mod auth;

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

pub fn router(pool: PgPool) -> Router {
    router_with_auth(
        pool,
        auth::AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().expect("固定回环地址"),
        )
        .expect("固定安全 origin"),
    )
}

pub fn router_with_auth(pool: PgPool, auth: auth::AuthConfig) -> Router {
    Router::new()
        .route("/api/v1/health/live", get(live))
        .route("/api/v1/health/ready", get(ready))
        .with_state(pool.clone())
        .merge(auth::router(pool, auth))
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
