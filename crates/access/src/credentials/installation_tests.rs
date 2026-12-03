//! 合成权限与围栏测试；带 PostgreSQL 特性的用例本机仅编译/列举。
use super::installation::*;
use super::*;

fn input(scope: Scope) -> PatInstallInput {
    PatInstallInput {
        scope,
        origin: "https://pat.fixture.net/".into(),
        protocol: PAT_PROTOCOL.into(),
        config_revision: "synthetic-v1".into(),
        expected_user_id: 42,
        proof_token_id: 9,
        expires_unix: 2_000_000_000,
        explicitly_permitted: true,
    }
}

#[test]
fn installation_inputs_reject_browser_shapes_and_noncanonical_origins() {
    let scope = Scope {
        instance_id: 1,
        upstream_target_id: Some(2),
    };
    for origin in [
        "http://pat.fixture.net/",
        "https://PAT.fixture.net/",
        "https://pat.fixture.net",
        "https://pat.fixture.net:443/",
        "https://pat.fixture.net/path",
        "https://127.0.0.1/",
        "https://127.1/",
        "https://0x7f.0.0.1/",
        "https://name:secret@pat.fixture.net/",
        "https://pat.fixture.net/?proof=yes",
        "https://[::1]/",
        "https://pat.local/",
        "https://pat.fixture.net./",
    ] {
        let mut i = input(scope);
        i.origin = origin.into();
        assert!(super::installation::validate_input(&i).is_err());
    }
    let mut i = input(scope);
    assert!(super::installation::validate_input(&i).is_ok());
    i.explicitly_permitted = false;
    assert!(super::installation::validate_input(&i).is_err());
    i.explicitly_permitted = true;
    i.protocol = "unreviewed".into();
    assert!(super::installation::validate_input(&i).is_err());
}

#[cfg(feature = "postgres-integration")]
mod pg {
    use super::*;
    use crate::postgres::PostgresStore;
    use sqlx::{PgPool, postgres::PgPoolOptions};
    use std::time::Duration;

    async fn independent(pool: &PgPool) -> PgPool {
        PgPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(Duration::from_secs(3))
            .connect_with((*pool.connect_options()).clone())
            .await
            .unwrap()
    }
    async fn setup(pool: &PgPool) -> (Scope, String) {
        let actor: i64 = sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) VALUES('pat_fixture','inert-hash','administrator') RETURNING id")
            .fetch_one(pool).await.unwrap();
        let token = "d".repeat(64);
        let digest = crate::token_digest(&token).unwrap();
        sqlx::query(
            "INSERT INTO access_sessions(token_digest,actor_id,session_version) VALUES($1,$2,1)",
        )
        .bind(digest)
        .bind(actor)
        .execute(pool)
        .await
        .unwrap();
        let scope = target(pool).await;
        sqlx::query(
            "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')",
        )
        .bind(actor)
        .bind(scope.instance_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO access_credential_grants(actor_id,instance_id,target_id,purpose) VALUES($1,$2,$3,'upstream_admin')")
            .bind(actor).bind(scope.instance_id).bind(scope.upstream_target_id).execute(pool).await.unwrap();
        (scope, token)
    }
    async fn target(pool: &PgPool) -> Scope {
        let instance_id = sqlx::query_scalar(
            "INSERT INTO access_instances(display_name) VALUES('same synthetic name') RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        let id = sqlx::query_scalar(
            "INSERT INTO access_credential_targets(instance_id) VALUES($1) RETURNING id",
        )
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap();
        Scope {
            instance_id,
            upstream_target_id: Some(id),
        }
    }
    async fn install(authority: &PostgresPatAuthority, pool: &PgPool, scope: Scope) {
        let now: i64 =
            sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
                .fetch_one(pool)
                .await
                .unwrap();
        let mut i = input(scope);
        i.expires_unix = now + 600;
        authority.install(i).await.unwrap();
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn pg_installation_scope_generations_reissue_delete_and_deadline(pool: PgPool) {
        let other = independent(&pool).await;
        let writer = PostgresPatAuthority::new(other.clone());
        let reader = PostgresPatAuthority::new(pool.clone());
        let (scope, _) = setup(&pool).await;
        let same_name = target(&pool).await;
        assert!(reader.current(scope).await.is_err());
        install(&writer, &pool, scope).await;
        let original = reader.current(scope).await.unwrap();
        assert!(reader.current(same_name).await.is_err());
        assert!(
            reader
                .current(Scope {
                    instance_id: same_name.instance_id,
                    ..scope
                })
                .await
                .is_err()
        );
        writer.revoke(scope).await.unwrap();
        assert!(reader.revalidate(&original).await.is_err());
        install(&writer, &pool, scope).await;
        let reissued = reader.current(scope).await.unwrap();
        assert!(reissued.generation() > original.generation());
        assert!(reader.revalidate(&original).await.is_err());
        let mut changed = input(scope);
        changed.expires_unix = reissued.expires_unix();
        changed.origin = "https://other.fixture.net/".into();
        changed.expected_user_id = 43;
        writer.install(changed).await.unwrap();
        assert!(reader.revalidate(&reissued).await.is_err());
        let changed = reader.current(scope).await.unwrap();
        sqlx::query("DELETE FROM access_pat_installations WHERE instance_id=$1")
            .bind(scope.instance_id)
            .execute(&other)
            .await
            .unwrap();
        install(&writer, &pool, scope).await;
        assert!(reader.current(scope).await.unwrap().generation() > changed.generation());
        assert!(reader.revalidate(&changed).await.is_err());
        sqlx::query("UPDATE access_pat_installations SET expires_unix=floor(extract(epoch FROM clock_timestamp()))::bigint WHERE instance_id=$1").bind(scope.instance_id).execute(&other).await.unwrap();
        assert!(reader.current(scope).await.is_err());
        install(&writer, &pool, scope).await;
        sqlx::query("UPDATE access_credential_targets SET version=version+1 WHERE id=$1")
            .bind(scope.upstream_target_id)
            .execute(&other)
            .await
            .unwrap();
        assert!(reader.current(scope).await.is_err());
        other.close().await;
    }

    struct Proof(PatPermit);
    impl Validator for Proof {
        async fn validate(&self, _: Scope, _: Purpose, _: &Secret) -> Verdict {
            Verdict::Approved
        }
        async fn verify(&self, _: Scope, _: Purpose, _: &Secret) -> Verification {
            Verification {
                verdict: Verdict::Approved,
                permit: Some(self.0.clone()),
            }
        }
    }
    fn keys() -> KeyRing {
        KeyRing::from_test_config(Secret::new(format!("1;1:{}", "05".repeat(32)))).unwrap()
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn pg_commit_fence_preserves_ciphertext_and_fixed_failure_audit(pool: PgPool) {
        let other = independent(&pool).await;
        let authority = PostgresPatAuthority::new(other.clone());
        let (scope, token) = setup(&pool).await;
        install(&authority, &pool, scope).await;
        let proof = authority.current(scope).await.unwrap();
        let store = PostgresStore::new(pool.clone());
        let service = Credentials::new(
            store.clone(),
            keys(),
            Proof(proof.clone()),
            Duration::from_secs(2),
        )
        .unwrap()
        .require_upstream_installation();
        let first = service
            .create(
                &token,
                scope,
                Purpose::UpstreamAdmin,
                Secret::new("synthetic-inert".into()),
            )
            .await
            .unwrap();
        let before: (i64, Vec<u8>, Vec<u8>) =
            sqlx::query_as("SELECT version,nonce,ciphertext FROM access_credentials WHERE id=$1")
                .bind(first.reference.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let digest = crate::token_digest(&token).unwrap();
        // 网络已成功但还未入最终事务：另一个连接池撤销后必须拒绝提交。
        let mut pending = store
            .begin(Some(&digest), first.reference, false)
            .await
            .unwrap();
        pending.require_install_permit = true;
        let encrypted = keys().encrypt(
            pending.committed_reference,
            &Secret::new("synthetic-replacement".into()),
        );
        authority.revoke(scope).await.unwrap();
        let failure = store
            .finish_verified(&digest, pending, encrypted, Some(proof.clone()))
            .await
            .unwrap_err();
        assert_eq!(failure.reason, Reason::Unproven);
        let after: (i64, Vec<u8>, Vec<u8>) =
            sqlx::query_as("SELECT version,nonce,ciphertext FROM access_credentials WHERE id=$1")
                .bind(first.reference.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(before, after);
        let audit: (String, Option<i64>) = sqlx::query_as(
            "SELECT result,committed_version FROM access_credential_operations WHERE id=$1",
        )
        .bind(failure.operation_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audit, ("unproven".into(), None));
        install(&authority, &pool, scope).await;
        // 重发不能让旧 stamp 复活；无 stamp 的普通 Approved 也不允许严格提交。
        assert_eq!(
            service
                .rotate(
                    &token,
                    first.reference,
                    Secret::new("synthetic-again".into())
                )
                .await
                .unwrap_err()
                .reason,
            Reason::Unproven
        );
        let mut pending = store
            .begin(Some(&digest), first.reference, false)
            .await
            .unwrap();
        pending.require_install_permit = true;
        let encrypted = keys().encrypt(
            pending.committed_reference,
            &Secret::new("synthetic-no-stamp".into()),
        );
        assert_eq!(
            store
                .finish_verified(&digest, pending, encrypted, None)
                .await
                .unwrap_err()
                .reason,
            Reason::Unproven
        );
        let after: (i64, Vec<u8>, Vec<u8>) =
            sqlx::query_as("SELECT version,nonce,ciphertext FROM access_credentials WHERE id=$1")
                .bind(first.reference.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(before, after);
        let successful: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM access_credential_operations WHERE result='succeeded'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(successful, 1);
        other.close().await;
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn pg_permit_share_lock_serializes_independent_pool_revocation(pool: PgPool) {
        let other = independent(&pool).await;
        let authority = PostgresPatAuthority::new(other.clone());
        let (scope, _) = setup(&pool).await;
        install(&authority, &pool, scope).await;
        let stamp = authority.current(scope).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        super::super::installation::lock_matches(&mut tx, scope, Some(&stamp))
            .await
            .unwrap();
        let mut revoke = tokio::spawn(async move { authority.revoke(scope).await });
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut revoke)
                .await
                .is_err()
        );
        tx.commit().await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), revoke)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(
            PostgresPatAuthority::new(pool)
                .revalidate(&stamp)
                .await
                .is_err()
        );
        other.close().await;
    }
}
