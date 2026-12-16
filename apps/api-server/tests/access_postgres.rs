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
    credential_rotation::exercise(pool.clone(), token.as_str(), actor.id, instance_a).await;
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
    // 个人安装绑定阻止直接删除；解除绑定后永久初始化标记仍须有效。
    let blocked = sqlx::query("DELETE FROM access_users WHERE id=$1")
        .bind(actor.id)
        .execute(&pool)
        .await
        .unwrap_err();
    assert_eq!(
        blocked.as_database_error().and_then(|e| e.constraint()),
        Some("access_personal_installation_actor_id_fkey")
    );
    sqlx::query("DELETE FROM access_personal_installation WHERE actor_id=$1")
        .bind(actor.id)
        .execute(&pool)
        .await
        .unwrap();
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
/// 凭据轮换只用合成密钥与合成候选，沿用本测试的隔离 PostgreSQL 会话。
mod credential_rotation {
    use api_manger_access::{
        Secret,
        credentials::{
            Credentials, KeyRing, Purpose, Reason, Reference, Scope, Validator, Verdict,
        },
        postgres::PostgresStore,
    };
    use std::time::Duration;

    struct FixedValidator(Verdict);
    impl Validator for FixedValidator {
        async fn validate(&self, _scope: Scope, _purpose: Purpose, _candidate: &Secret) -> Verdict {
            self.0
        }
    }

    struct SlowValidator;
    impl Validator for SlowValidator {
        async fn validate(&self, _scope: Scope, _purpose: Purpose, _candidate: &Secret) -> Verdict {
            tokio::time::sleep(Duration::from_secs(3)).await;
            Verdict::Approved
        }
    }

    pub async fn exercise(pool: sqlx::PgPool, token: &str, actor_id: i64, instance_id: i64) {
        legacy_lock_upgrade_is_rejected(&pool, actor_id).await;
        let keys =
            || KeyRing::from_test_config(Secret::new(format!("1;1:{}", "02".repeat(32)))).unwrap();
        let credentials = Credentials::new(
            PostgresStore::new(pool.clone()),
            keys(),
            FixedValidator(Verdict::Approved),
            Duration::from_secs(2),
        )
        .unwrap();
        // 应用服务负责令牌转摘要；存储端口绝不接收原始令牌。
        let target = credentials
            .register_upstream_target(token, instance_id)
            .await
            .unwrap();
        let scope = Scope {
            instance_id,
            upstream_target_id: Some(target),
        };
        let denied = credentials
            .create(
                token,
                scope,
                Purpose::ModelTest,
                Secret::new("synthetic-unauthorized-candidate".into()),
            )
            .await
            .unwrap_err();
        assert_eq!(denied.reason, Reason::Forbidden);
        let stored_before_grant: i64 =
            sqlx::query_scalar("SELECT count(*) FROM access_credentials")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored_before_grant, 0);
        credentials
            .set_grant(token, actor_id, scope, Purpose::ModelTest, true)
            .await
            .unwrap();
        let first = credentials
            .create(
                token,
                scope,
                Purpose::ModelTest,
                Secret::new("synthetic-first-candidate".into()),
            )
            .await
            .unwrap();
        assert_eq!(first.reference.version, 1);
        concurrent_reads(&pool, token, first.reference).await;
        let closed = api_server::credential_commands::CredentialCommands::closed(
            PostgresStore::new(pool.clone()),
            keys(),
            FixedValidator(Verdict::Approved),
        )
        .unwrap();
        assert_eq!(
            closed
                .rotate(
                    token,
                    first.reference,
                    scope,
                    Purpose::ModelTest,
                    Secret::new("synthetic-closed".into())
                )
                .await
                .unwrap_err()
                .reason,
            Reason::Forbidden
        );
        let rejected = api_server::credential_commands::CredentialCommands::isolated(
            PostgresStore::new(pool.clone()),
            keys(),
            FixedValidator(Verdict::Rejected),
            Purpose::ModelTest,
        )
        .unwrap();
        // 真实凭据读取与业务事务同会话并发，使用统一用户/会话锁顺序。
        let identity =
            api_manger_access::authorization::RequestIdentity::from_cookie(token).unwrap();
        let (read, business) = tokio::join!(
            credentials.read_for_command(token, first.reference, scope, Purpose::ModelTest),
            async {
                let mut tx = pool.begin().await.unwrap();
                identity.installation(&mut tx, true).await.unwrap();
                tx.commit().await.unwrap();
            }
        );
        assert!(read.is_ok());
        let () = business;
        let error = rejected
            .rotate(
                token,
                first.reference,
                scope,
                Purpose::ModelTest,
                Secret::new("synthetic-rejected-candidate".into()),
            )
            .await
            .unwrap_err();
        assert_eq!(error.reason, Reason::Rejected);
        assert!(error.operation_id.is_some());
        assert!(
            credentials
                .read_for_command(token, first.reference, scope, Purpose::ModelTest)
                .await
                .unwrap()
                .as_str()
                == "synthetic-first-candidate"
        );
        assert!(matches!(
            credentials
                .read_for_command(token, first.reference, scope, Purpose::UpstreamAdmin)
                .await,
            Err(Reason::Forbidden)
        ));
        assert!(matches!(
            credentials
                .read_for_command(
                    token,
                    first.reference,
                    Scope {
                        instance_id: instance_id + 1,
                        ..scope
                    },
                    Purpose::ModelTest
                )
                .await,
            Err(Reason::Forbidden)
        ));
        let ciphertext: Vec<u8> =
            sqlx::query_scalar("SELECT ciphertext FROM access_credentials WHERE id=$1")
                .bind(first.reference.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            !ciphertext
                .windows(b"synthetic-first-candidate".len())
                .any(|window| window == b"synthetic-first-candidate")
        );
        let audit: String = sqlx::query_scalar("SELECT json_agg(row_to_json(op))::text FROM access_credential_operations op WHERE credential_id=$1").bind(first.reference.id).fetch_one(&pool).await.unwrap();
        assert!(!audit.contains("synthetic-first-candidate"));
        let rejected_row: String =
            sqlx::query_scalar("SELECT result FROM access_credential_operations WHERE id=$1")
                .bind(error.operation_id.unwrap())
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rejected_row, "rejected");

        let slow = Credentials::new(
            PostgresStore::new(pool.clone()),
            keys(),
            SlowValidator,
            Duration::from_millis(20),
        )
        .unwrap();
        let timeout = slow
            .rotate(
                token,
                first.reference,
                Secret::new("synthetic-timeout-candidate".into()),
            )
            .await
            .unwrap_err();
        assert_eq!(timeout.reason, Reason::TimedOut);
        assert!(
            credentials
                .read_for_command(token, first.reference, scope, Purpose::ModelTest,)
                .await
                .unwrap()
                .as_str()
                == "synthetic-first-candidate"
        );

        let commands = api_server::credential_commands::CredentialCommands::isolated(
            PostgresStore::new(pool.clone()),
            keys(),
            FixedValidator(Verdict::Approved),
            Purpose::ModelTest,
        )
        .unwrap();
        let race_a = commands.rotate(
            token,
            first.reference,
            scope,
            Purpose::ModelTest,
            Secret::new("synthetic-race-a".into()),
        );
        let race_b = commands.rotate(
            token,
            first.reference,
            scope,
            Purpose::ModelTest,
            Secret::new("synthetic-race-b".into()),
        );
        let (race_a, race_b) = tokio::join!(race_a, race_b);
        assert_eq!(usize::from(race_a.is_ok()) + usize::from(race_b.is_ok()), 1);
        let (winner, loser, expected) = match (race_a, race_b) {
            (Ok(winner), Err(loser)) => (winner, loser, "synthetic-race-a"),
            (Err(loser), Ok(winner)) => (winner, loser, "synthetic-race-b"),
            _ => panic!("并发轮换必须恰好一次成功"),
        };
        assert_eq!(loser.reason, Reason::StaleVersion);
        assert!(matches!(
            credentials
                .read_for_command(token, first.reference, scope, Purpose::ModelTest)
                .await,
            Err(Reason::StaleVersion)
        ));
        let current = winner.reference;
        assert_eq!(current.version, first.reference.version + 1);
        assert!(
            credentials
                .read_for_command(token, current, scope, Purpose::ModelTest)
                .await
                .unwrap()
                .as_str()
                == expected
        );
        credentials
            .set_grant(token, actor_id, scope, Purpose::ModelTest, false)
            .await
            .unwrap();
        assert!(matches!(
            credentials
                .read_for_command(token, current, scope, Purpose::ModelTest)
                .await,
            Err(Reason::Forbidden)
        ));
        credentials
            .set_grant(token, actor_id, scope, Purpose::ModelTest, true)
            .await
            .unwrap();
        // 只有用途授权也不够：必须保留真实 access 实例 configure 授权。
        sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='configure'")
            .bind(actor_id).bind(instance_id).execute(&pool).await.unwrap();
        assert!(matches!(
            credentials
                .read_for_command(token, current, scope, Purpose::ModelTest)
                .await,
            Err(Reason::Forbidden)
        ));
        sqlx::query(
            "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES ($1,$2,'configure')",
        )
        .bind(actor_id)
        .bind(instance_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE access_users SET role='agent' WHERE id=$1")
            .bind(actor_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(matches!(
            credentials
                .read_for_command(token, current, scope, Purpose::ModelTest)
                .await,
            Err(Reason::Forbidden)
        ));
        sqlx::query("UPDATE access_users SET role='administrator' WHERE id=$1")
            .bind(actor_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '31 minutes' WHERE actor_id=$1")
            .bind(actor_id).execute(&pool).await.unwrap();
        assert!(matches!(
            credentials
                .read_for_command(token, current, scope, Purpose::ModelTest)
                .await,
            Err(Reason::Unauthenticated)
        ));
        let still_expired: bool = sqlx::query_scalar("SELECT bool_and(last_seen_at<clock_timestamp()-interval '30 minutes') FROM access_sessions WHERE actor_id=$1")
            .bind(actor_id).fetch_one(&pool).await.unwrap();
        assert!(still_expired, "失败读取不得续期过期会话");
        sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp() WHERE actor_id=$1")
            .bind(actor_id)
            .execute(&pool)
            .await
            .unwrap();
    }

    async fn legacy_lock_upgrade_is_rejected(pool: &sqlx::PgPool, actor_id: i64) {
        // 两个事务都先拿到同一会话的共享锁，再并发升级，稳定复现旧策略。
        // 只在 CI 使用合成会话；两事务最后都回滚，不保留测试续期。
        let mut first = pool.begin().await.unwrap();
        let mut second = pool.begin().await.unwrap();
        for tx in [&mut first, &mut second] {
            sqlx::query("SET LOCAL lock_timeout='2s'")
                .execute(&mut **tx)
                .await
                .unwrap();
            sqlx::query("SELECT actor_id FROM access_sessions WHERE actor_id=$1 FOR SHARE")
                .bind(actor_id)
                .execute(&mut **tx)
                .await
                .unwrap();
        }
        let (a, b) = tokio::join!(
            sqlx::query(
                "UPDATE access_sessions SET last_seen_at=clock_timestamp() WHERE actor_id=$1"
            )
            .bind(actor_id)
            .execute(&mut *first),
            sqlx::query(
                "UPDATE access_sessions SET last_seen_at=clock_timestamp() WHERE actor_id=$1"
            )
            .bind(actor_id)
            .execute(&mut *second),
        );
        first.rollback().await.unwrap();
        second.rollback().await.unwrap();
        assert!(
            [a, b].iter().any(|result| {
                result
                    .as_ref()
                    .err()
                    .and_then(sqlx::Error::as_database_error)
                    .and_then(|error| error.code())
                    .is_some_and(|code| code == "40P01" || code == "55P03")
            }),
            "旧共享锁升级必须出现死锁或锁超时"
        );
    }

    async fn concurrent_reads(pool: &sqlx::PgPool, token: &str, reference: Reference) {
        // 独立双连接池只用于标识本用例，观察计数不输出查询、会话或凭据内容。
        let readers = sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(Duration::from_secs(2))
            .connect_with(
                pool.connect_options()
                    .as_ref()
                    .clone()
                    .application_name("credential-read-regression"),
            )
            .await
            .unwrap();
        let credentials = Credentials::new(
            PostgresStore::new(readers.clone()),
            KeyRing::from_test_config(Secret::new(format!("1;1:{}", "02".repeat(32)))).unwrap(),
            FixedValidator(Verdict::Approved),
            Duration::from_secs(2),
        )
        .unwrap();
        let mut blocker = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM access_credentials WHERE id=$1 FOR UPDATE")
            .bind(reference.id)
            .execute(&mut *blocker)
            .await
            .unwrap();
        let release = async {
            // 旧实现两者在凭据行等待，均已持有会话共享锁；新实现一个等待
            // 凭据行、另一个等待会话更新锁。等两者到位再释放，稳定覆盖锁升级。
            let observed = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE application_name='credential-read-regression' AND state='active' AND wait_event_type='Lock'")
                        .fetch_one(pool).await.unwrap();
                    if waiting == 2 { break; }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await;
            blocker.rollback().await.unwrap();
            observed
        };
        let (first, second, observed) = tokio::join!(
            credentials.read_for_command(token, reference, reference.scope, reference.purpose),
            credentials.read_for_command(token, reference, reference.scope, reference.purpose),
            release,
        );
        readers.close().await;
        assert!(observed.is_ok(), "两个读取必须实际重叠等待");
        // 不使用 assert_eq!，断言失败时也不输出候选正文。
        assert!(first.is_ok(), "第一个同会话读取失败");
        assert!(second.is_ok(), "第二个同会话读取失败");
        assert!(first.unwrap().as_str() == "synthetic-first-candidate");
        assert!(second.unwrap().as_str() == "synthetic-first-candidate");
    }
}
