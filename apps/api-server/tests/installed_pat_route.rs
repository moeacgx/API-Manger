#![cfg(feature = "postgres-integration")]
//! 隔离 PostgreSQL 组装合同，本机仅编译和列举；缺许可路径不会联网。
use api_manger_access::{Secret, credentials::KeyRing};
use api_server::auth::AuthConfig;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;

#[sqlx::test(migrations = "../../migrations")]
async fn pg_installed_route_rejects_missing_permission_without_saving_candidate(pool: PgPool) {
    let actor: i64 = sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) VALUES('installed_pat','inert-hash','administrator') RETURNING id").fetch_one(&pool).await.unwrap();
    let instance: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('synthetic') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let target: i64 = sqlx::query_scalar(
        "INSERT INTO access_credential_targets(instance_id) VALUES($1) RETURNING id",
    )
    .bind(instance)
    .fetch_one(&pool)
    .await
    .unwrap();
    let token = "e".repeat(64);
    let digest = format!("{:x}", Sha256::digest(token.as_bytes()));
    sqlx::query(
        "INSERT INTO access_sessions(token_digest,actor_id,session_version) VALUES($1,$2,1)",
    )
    .bind(digest)
    .bind(actor)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')",
    )
    .bind(actor)
    .bind(instance)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO access_credential_grants(actor_id,instance_id,target_id,purpose) VALUES($1,$2,$3,'upstream_admin')").bind(actor).bind(instance).bind(target).execute(&pool).await.unwrap();
    let auth = AuthConfig::parse(
        "https://localhost",
        false,
        "127.0.0.1:8080".parse().unwrap(),
    )
    .unwrap();
    let keys = KeyRing::from_test_config(Secret::new(format!("1;1:{}", "06".repeat(32)))).unwrap();
    let app = api_server::router_with_installed_upstream_pat(pool.clone(), auth, keys).unwrap();
    let candidate = "AAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let body = serde_json::json!({"command":"create","scope":{"instance_id":instance,"upstream_target_id":target},"purpose":"upstream_admin","expected_version":0,"candidate":candidate});
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/access/credentials")
                .header("origin", "https://localhost")
                .header("content-type", "application/json")
                .header("cookie", format!("__Host-api_manger_session={token}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(!text.contains(candidate));
    let result: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["status"], "unproven");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM access_credentials")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let result: String = sqlx::query_scalar(
        "SELECT result FROM access_credential_operations ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(result, "unproven");
}
