//! 仅编译/列举的隔离 PostgreSQL 合成传输合同，没有 DNS 或实际 HTTP。
use super::*;
use api_manger_access::credentials::installation::{PAT_PROTOCOL, PatInstallInput};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct RevokingNetwork {
    authority: PostgresPatAuthority,
    scope: Scope,
    revoke_at: u8,
    dns: Arc<AtomicUsize>,
    requests: Arc<AtomicUsize>,
}
impl Network for RevokingNetwork {
    fn resolve<'a>(&'a self, _: &'a str) -> IoFuture<'a, Vec<SocketAddr>> {
        Box::pin(async {
            self.dns.fetch_add(1, Ordering::SeqCst);
            if self.revoke_at == 1 {
                self.authority
                    .revoke(self.scope)
                    .await
                    .map_err(|_| WireFailure::Network)?;
            }
            Ok(vec!["93.184.216.34:443".parse().unwrap()])
        })
    }
    fn get<'a>(
        &'a self,
        url: &'a Url,
        _: &'a [SocketAddr],
        candidate: &'a Secret,
    ) -> IoFuture<'a, WireResponse> {
        Box::pin(async move {
            assert_eq!(url.path(), "/api/token/9");
            assert!(is_native_pat(candidate.as_str()));
            self.requests.fetch_add(1, Ordering::SeqCst);
            if self.revoke_at == 2 {
                self.authority
                    .revoke(self.scope)
                    .await
                    .map_err(|_| WireFailure::Network)?;
            }
            Ok(WireResponse {
                peer: "93.184.216.34:443".parse().unwrap(),
                body: br#"{"success":true,"data":{"id":9,"user_id":42,"key":"discard-this-inert-field"}}"#.to_vec(),
            })
        })
    }
}
async fn target(pool: &PgPool) -> Scope {
    let instance_id = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('same synthetic name') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let target_id = sqlx::query_scalar(
        "INSERT INTO access_credential_targets(instance_id) VALUES($1) RETURNING id",
    )
    .bind(instance_id)
    .fetch_one(pool)
    .await
    .unwrap();
    Scope {
        instance_id,
        upstream_target_id: Some(target_id),
    }
}
async fn install(authority: &PostgresPatAuthority, pool: &PgPool, scope: Scope) {
    let now: i64 =
        sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
            .fetch_one(pool)
            .await
            .unwrap();
    authority
        .install(PatInstallInput {
            scope,
            origin: "https://pat.fixture.net/".into(),
            protocol: PAT_PROTOCOL.into(),
            config_revision: "synthetic-v1".into(),
            expected_user_id: 42,
            proof_token_id: 9,
            expires_unix: now + 600,
            explicitly_permitted: true,
        })
        .await
        .unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn pg_durable_verifier_scopes_success_and_independent_pool_revocation(pool: PgPool) {
    let other = PgPoolOptions::new()
        .max_connections(2)
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    let writer = PostgresPatAuthority::new(other.clone());
    let reader = PostgresPatAuthority::new(pool.clone());
    let scope = target(&pool).await;
    let same_name = target(&pool).await;
    let candidate = Secret::new("AAAAAAAAAAAAAAAAAAAAAAAAAAAA".into());
    let requests = Arc::new(AtomicUsize::new(0));
    let dns = Arc::new(AtomicUsize::new(0));
    let validator = InstalledPatValidator {
        authority: reader.clone(),
        network: Arc::new(RevokingNetwork {
            authority: writer.clone(),
            scope,
            revoke_at: 0,
            dns: dns.clone(),
            requests: requests.clone(),
        }),
    };
    install(&writer, &pool, scope).await;
    assert!(matches!(
        validator
            .verify(same_name, Purpose::UpstreamAdmin, &candidate)
            .await
            .verdict,
        Verdict::Unproven
    ));
    assert_eq!(dns.load(Ordering::SeqCst), 0);
    assert_eq!(requests.load(Ordering::SeqCst), 0);
    let successful = validator
        .verify(scope, Purpose::UpstreamAdmin, &candidate)
        .await;
    assert!(matches!(successful.verdict, Verdict::Approved));
    assert!(successful.permit.unwrap() == reader.current(scope).await.unwrap());
    // 同名但不同内部 ID 的另一个安装必须单独登记，均不依赖可变站点名称。
    install(&writer, &pool, same_name).await;
    assert!(matches!(
        validator
            .verify(same_name, Purpose::UpstreamAdmin, &candidate)
            .await
            .verdict,
        Verdict::Approved
    ));
    for revoke_at in [1, 2] {
        install(&writer, &pool, scope).await;
        requests.store(0, Ordering::SeqCst);
        let validator = InstalledPatValidator {
            authority: reader.clone(),
            network: Arc::new(RevokingNetwork {
                authority: writer.clone(),
                scope,
                revoke_at,
                dns: dns.clone(),
                requests: requests.clone(),
            }),
        };
        let result = validator
            .verify(scope, Purpose::UpstreamAdmin, &candidate)
            .await;
        assert!(matches!(result.verdict, Verdict::Unproven));
        assert!(result.permit.is_none());
        assert_eq!(
            requests.load(Ordering::SeqCst),
            if revoke_at == 1 { 0 } else { 1 }
        );
    }
    other.close().await;
}
