#![cfg(feature = "postgres-integration")]

use api_manger_access::{Access, Error, Permission, Secret, Store, postgres::PostgresStore};
use api_manger_runtime::DatabaseConfig;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use tower::ServiceExt;

// 仅 CI 独立数据库运行；不跳过缺配置，不启动本机数据库。
#[tokio::test]
async fn installation_sessions_and_instance_boundaries() {
    let pool = DatabaseConfig::from_env()
        .expect("必须配置 CI 隔离数据库")
        .pool();
    let access = Access::new(PostgresStore::new(pool.clone()));
    let secret = || Secret::new("ci-only-long-password".into());
    let (first, second) = tokio::join!(
        access.initialize("admin", secret()),
        access.initialize("admin", secret())
    );
    assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
    assert!(matches!(
        first.err().or(second.err()),
        Some(Error::AlreadyInitialized)
    ));
    assert!(matches!(
        access
            .login("admin", Secret::new("incorrect-password".into()))
            .await,
        Err(Error::Unauthenticated)
    ));
    assert!(matches!(
        access.login("missing", secret()).await,
        Err(Error::Unauthenticated)
    ));
    let token = access.login("admin", secret()).await.unwrap();
    let actor = access.current(token.as_str()).await.unwrap();
    assert!(matches!(
        access
            .authorize(token.as_str(), 9999, Permission::Read)
            .await,
        Err(Error::Forbidden)
    ));
    let instance_a: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances (display_name) VALUES ('同名实例') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let instance_b: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances (display_name) VALUES ('同名实例') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO access_grants (actor_id, instance_id, permission) VALUES ($1,$2,'read')",
    )
    .bind(actor.id)
    .bind(instance_a)
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        access
            .authorize(token.as_str(), instance_a, Permission::Read)
            .await
            .is_ok()
    );
    assert!(matches!(
        access
            .authorize(token.as_str(), instance_b, Permission::Read)
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        access
            .authorize(token.as_str(), instance_a, Permission::Configure)
            .await,
        Err(Error::Forbidden)
    ));
    sqlx::query(
        "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES ($1,$2,'configure')",
    )
    .bind(actor.id)
    .bind(instance_a)
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        access
            .authorize(token.as_str(), instance_a, Permission::Configure)
            .await
            .is_ok()
    );
    sqlx::query("UPDATE access_users SET role='reader' WHERE id=$1")
        .bind(actor.id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        access
            .authorize(token.as_str(), instance_a, Permission::Configure)
            .await,
        Err(Error::Forbidden)
    ));
    assert!(
        access
            .authorize(token.as_str(), instance_a, Permission::Read)
            .await
            .is_ok()
    );
    sqlx::query("UPDATE access_instances SET enabled=false WHERE id=$1")
        .bind(instance_a)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        access
            .authorize(token.as_str(), instance_a, Permission::Read)
            .await,
        Err(Error::Forbidden)
    ));
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1")
        .bind(actor.id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        access
            .authorize(token.as_str(), instance_a, Permission::Read)
            .await,
        Err(Error::Forbidden)
    ));
    let stored: String = sqlx::query_scalar("SELECT password_hash FROM access_users WHERE id=$1")
        .bind(actor.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(stored.starts_with("$argon2id$"));
    assert!(!stored.contains("ci-only-long-password"));
    let digest: String = sqlx::query_scalar("SELECT token_digest FROM access_sessions LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_ne!(digest, token.as_str());
    assert_eq!(digest.len(), 64);
    let app = api_server::router(pool.clone());
    let mut failures = Vec::new();
    for login in ["admin", "missing"] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/auth/login")
                    .header("origin", "https://localhost")
                    .header("content-type", "application/json")
                    .body(Body::from(format!(
                        r#"{{"login":"{login}","password":"wrong-input-never-log"}}"#
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        failures.push(to_bytes(response.into_body(), 1024).await.unwrap());
    }
    assert_eq!(failures[0], failures[1]);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", "https://localhost")
                .header("content-type", "application/json")
                .header(
                    "cookie",
                    format!("__Host-api_manger_session={}", token.as_str()),
                )
                .body(Body::from(
                    r#"{"login":"admin","password":"ci-only-long-password"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(cookie.contains("Secure; HttpOnly; SameSite=Strict"));
    assert!(cookie.starts_with("__Host-api_manger_session="));
    assert!(!cookie.contains(token.as_str()));
    let body = to_bytes(response.into_body(), 1024).await.unwrap();
    assert_eq!(&body[..], b"{\"status\":\"authenticated\"}");
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/logout")
                .header("origin", "https://localhost")
                .header(
                    "cookie",
                    format!("__Host-api_manger_session={}", token.as_str()),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(
        response.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert!(matches!(
        access.current(token.as_str()).await,
        Err(Error::Unauthenticated)
    ));
    let new_token = cookie.split(';').next().unwrap().split_once('=').unwrap().1;
    sqlx::query("UPDATE access_users SET session_version=session_version+1 WHERE id=$1")
        .bind(actor.id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        access.current(new_token).await,
        Err(Error::Unauthenticated)
    ));
    let disabled = access.login("admin", secret()).await.unwrap();
    sqlx::query("UPDATE access_users SET enabled=false WHERE id=$1")
        .bind(actor.id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        access.current(disabled.as_str()).await,
        Err(Error::Unauthenticated)
    ));
    sqlx::query(
        "UPDATE access_users SET enabled=true, session_version=session_version+1 WHERE id=$1",
    )
    .bind(actor.id)
    .execute(&pool)
    .await
    .unwrap();
    let idle = access.login("admin", secret()).await.unwrap();
    sqlx::query(
        "UPDATE access_sessions SET last_seen_at=now()-interval '31 minutes' WHERE actor_id=$1",
    )
    .bind(actor.id)
    .execute(&pool)
    .await
    .unwrap();
    assert!(matches!(
        access.current(idle.as_str()).await,
        Err(Error::Unauthenticated)
    ));
    let absolute = access.login("admin", secret()).await.unwrap();
    sqlx::query(
        "UPDATE access_sessions SET created_at=now()-interval '13 hours' WHERE actor_id=$1",
    )
    .bind(actor.id)
    .execute(&pool)
    .await
    .unwrap();
    assert!(matches!(
        access.current(absolute.as_str()).await,
        Err(Error::Unauthenticated)
    ));
    let store = PostgresStore::new(pool.clone());
    let stale_credential = store.credential("admin").await.unwrap().unwrap();
    sqlx::query("UPDATE access_users SET session_version=session_version+1 WHERE id=$1")
        .bind(actor.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store
            .create_session(&stale_credential, &"b".repeat(64))
            .await,
        Err(Error::Unauthenticated)
    );
    // 独立计数场景通过数据库重置测试夹具，不依赖墙钟等待。
    sqlx::query("UPDATE access_login_budget SET attempts=0,window_started_at=now()")
        .execute(&pool)
        .await
        .unwrap();
    let mut attempts = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let store = store.clone();
        attempts.spawn(async move { store.claim_login_attempt().await });
    }
    let mut admitted = 0;
    while let Some(result) = attempts.join_next().await {
        match result.unwrap() {
            Ok(()) => admitted += 1,
            Err(Error::RateLimited) => {}
            other => panic!("意外的预算结果：{other:?}"),
        }
    }
    assert_eq!(admitted, 10);
    let limited = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", "https://localhost")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"login":"admin","password":"ci-only-long-password"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.headers()["retry-after"], "60");
    sqlx::query("UPDATE access_login_budget SET window_started_at=now()-interval '61 seconds'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(store.claim_login_attempt().await, Ok(()));
    let audit: String =
        sqlx::query_scalar("SELECT coalesce(json_agg(a)::text,'[]') FROM access_audit a")
            .fetch_one(&pool)
            .await
            .unwrap();
    for sensitive in [
        "ci-only-long-password",
        token.as_str(),
        new_token,
        &stored,
        &digest,
    ] {
        assert!(!audit.contains(sensitive));
    }
    assert!(
        audit.contains("initialized") && audit.contains("login_failed") && audit.contains("logout")
    );
    // 删除账号也不能重新初始化，永久标记独立于账号生命周期。
    sqlx::query("DELETE FROM access_users WHERE id=$1")
        .bind(actor.id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        access.initialize("replacement", secret()).await,
        Err(Error::AlreadyInitialized)
    ));
    pool.close().await;
}
