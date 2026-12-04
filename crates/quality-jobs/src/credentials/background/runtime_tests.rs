//! 正式特性也执行的纯形状回归；无测试 KeyRing、数据库连接、HTTP 或密钥文件。
use super::*;
use crate::artifacts::ArtifactPolicy;
use api_manger_quality::{ArtifactAdapters, HtmlAdapter, ImageAdapter};
fn binding() -> ModelBinding {
    ModelBinding {
        line_id: "line".into(),
        group_id: "group".into(),
        request_model: "alias".into(),
        expected_model: "canonical".into(),
        mapping_version: "v1".into(),
    }
}
fn snapshot() -> TargetSnapshot {
    TargetSnapshot {
        binding: binding(),
        site_id: "site".into(),
        site_version: 1,
        line_version: 1,
        classification_version: 1,
        authorization_version: 1,
        quote_id: "quote".into(),
        registration_version: 1,
        instance_id: Some(7),
        upstream_target_id: Some(8),
        credential_id: Some(9),
        credential_version: Some(10),
        source: Source::AuthorizedTrial,
        authorized: true,
        periodic_allowed: true,
        validator_configured: true,
        credential_ready: true,
        request_token_ceiling: 4096,
        request_cost_micros_cny: 1,
        billing_version: "v1".into(),
        expires_at: Utc::now() + chrono::Duration::minutes(10),
    }
}
pub(super) fn reference() -> Reference {
    Reference {
        id: 9,
        version: 10,
        purpose: Purpose::ModelTest,
        scope: Scope {
            instance_id: 7,
            upstream_target_id: Some(8),
        },
    }
}
pub(super) fn claim() -> Claim {
    let spec=serde_json::from_value(serde_json::json!({"name":"test","enabled":true,"selections":[{"line_id":"line","group_id":"group","checks":[{"kind":"availability","required":true,"samples":1,"minimum_samples":1}]}],"rounds":1,"interval_seconds":1,"minimum_observation_seconds":0,"sample_observation_ms":0,"periodic_seconds":null,"maximum_concurrency":1,"round_requests":1,"round_timeout_seconds":5,"request_timeout_seconds":1,"line_budget":{"requests":1,"tokens":4096,"cost_micros_cny":1},"plan_budget":{"requests":1,"tokens":4096,"cost_micros_cny":1},"cache_policy":null})).unwrap();
    Claim {
        id: "job".into(),
        key: "plan".into(),
        version: 1,
        round: 1,
        fence: 1,
        actor: 11,
        periodic: false,
        spec,
        snapshot: snapshot(),
    }
}

fn endpoint(base: &str, source: Source) -> Result<RegisteredEndpoint, Error> {
    RegisteredEndpoint::trusted(reference().scope, binding(), 1, source, base.into())
}
fn delegation() -> Delegation {
    Delegation {
        endpoint: endpoint("https://approved.invalid/v1", Source::AuthorizedTrial).unwrap(),
        reference: reference(),
        claim: claim(),
        stamp: (1, 1, 1),
        expires: Utc::now() + chrono::Duration::minutes(5),
        allow_periodic: false,
        #[cfg(feature = "postgres-integration")]
        active: Arc::new(RwLock::new(true)),
        durable_id: None,
    }
}
#[test]
fn trusted_https_registration_constructs_without_resolving_or_contacting_host() {
    let registered = endpoint("https://approved.invalid/v1", Source::AuthorizedTrial).unwrap();
    assert!(registered.matches(&snapshot()));
    assert!(endpoint("https://approved.invalid/v1", Source::Simulation).is_err());
}
#[test]
fn authorized_trial_rejects_loopback_http_and_untrusted_url_shapes() {
    for base in [
        "http://approved.invalid/v1",
        "http://127.0.0.1:1/v1",
        "https://127.0.0.1/v1",
        "https://127.1/v1",
        "https://2130706433/v1",
        "https://[::1]/v1",
        "https://[::ffff:127.0.0.1]/v1",
        "https://0.0.0.0/v1",
        "https://localhost/v1",
        "https://sub.localhost./v1",
        "https://user@approved.invalid/v1",
        "https://approved.invalid/v1?q=1",
        "https://approved.invalid/v1#fragment",
    ] {
        assert!(endpoint(base, Source::AuthorizedTrial).is_err(), "{base}");
    }
}
#[cfg(not(feature = "postgres-integration"))]
#[test]
fn production_feature_never_accepts_protocol_fixture_or_memory_authority() {
    assert!(endpoint("http://127.0.0.1:1/v1", Source::ProtocolFixture).is_err());
    assert!(endpoint("https://approved.invalid/v1", Source::ProtocolFixture).is_err());
    assert!(!fixture_allowed(Source::ProtocolFixture));
}
#[test]
fn trial_without_durable_permit_is_not_configured_and_cannot_match_claim() {
    let mut d = delegation();
    assert!(!d.configured());
    assert!(!d.matches(&d.claim));
    // 仅内部结构测试：赋值不是数据库许可，后续 gate 必须核对持久行。
    d.durable_id = Some(1);
    assert!(d.configured());
    assert!(d.matches(&d.claim));
    let mut stale = d.claim.clone();
    stale.fence += 1;
    assert!(!d.matches(&stale));
}

#[test]
fn no_fingerprint_preserves_legacy_endpoint_digest_and_fingerprint_is_separate() {
    use sha2::{Digest, Sha256};
    let mut delegation = delegation();
    let mut legacy = Sha256::new();
    legacy.update(b"quality-model-test-endpoint-v2\0");
    legacy.update(delegation.endpoint.base.as_bytes());
    legacy.update(b"no-artifact-registration\0");
    assert_eq!(
        delegation.endpoint_digest(),
        legacy.clone().finalize().to_vec()
    );

    // 作品登记仍保留自身字段，指纹许可承诺另用独立域追加。
    delegation.endpoint.artifacts = Some(RegisteredArtifacts {
        adapters: ArtifactAdapters {
            html: None,
            image: Some(ImageAdapter::ImagesGenerateBase64PngV1),
        },
        policy: ArtifactPolicy::bounded(65536, 65536, 65536, 60).unwrap(),
    });
    let mut legacy_with_artifacts = Sha256::new();
    legacy_with_artifacts.update(b"quality-model-test-endpoint-v2\0");
    legacy_with_artifacts.update(delegation.endpoint.base.as_bytes());
    legacy_with_artifacts.update(b"registered-artifacts\0");
    legacy_with_artifacts.update(b"html:none\0");
    legacy_with_artifacts.update(b"image:generate-base64-png-v1\0");
    for value in [65536i64, 65536, 65536, 60] {
        legacy_with_artifacts.update(value.to_be_bytes());
    }
    assert_eq!(
        delegation.endpoint_digest(),
        legacy_with_artifacts.finalize().to_vec()
    );

    let base = Sha256::digest(b"quality-model-test-endpoint-v2\0https://x\0");
    let append = |commitment| {
        let mut hash = Sha256::new();
        hash.update(b"quality-model-test-endpoint-v2\0https://x\0");
        super::durable::append_fingerprint_commitment(&mut hash, commitment);
        hash.finalize().to_vec()
    };
    assert_eq!(append(None), base.to_vec());
    assert_ne!(append(Some([1; 32])), append(None));
    assert_ne!(append(Some([1; 32])), append(Some([2; 32])));
}

#[test]
fn registered_artifacts_default_closed_and_single_media_registration_is_exact() {
    let base = "https://approved.invalid/v1";
    let closed = endpoint(base, Source::AuthorizedTrial).unwrap();
    closed.target("opaque-test-key".into()).unwrap();
    assert!(closed.artifacts.is_none());

    let html = endpoint(base, Source::AuthorizedTrial)
        .unwrap()
        .register_artifacts(
            ArtifactAdapters {
                html: Some(HtmlAdapter::ChatCompletionsV1),
                image: None,
            },
            ArtifactPolicy::bounded(65536, 65536, 65536, 60).unwrap(),
        )
        .unwrap();
    html.target("opaque-test-key".into()).unwrap();
    let registered = html.artifacts.as_ref().unwrap();
    assert!(matches!(
        registered.adapters.html,
        Some(HtmlAdapter::ChatCompletionsV1)
    ));
    assert!(registered.adapters.image.is_none());
    assert_eq!(registered.policy.fingerprint(), [65536, 65536, 65536, 60]);

    let image = endpoint(base, Source::AuthorizedTrial)
        .unwrap()
        .register_artifacts(
            ArtifactAdapters {
                html: None,
                image: Some(ImageAdapter::ImagesGenerateBase64PngV1),
            },
            ArtifactPolicy::bounded(4194304, 4194304, 4194304, 120).unwrap(),
        )
        .unwrap();
    image.target("opaque-test-key".into()).unwrap();
    let registered = image.artifacts.as_ref().unwrap();
    assert!(registered.adapters.html.is_none());
    assert!(matches!(
        registered.adapters.image,
        Some(ImageAdapter::ImagesGenerateBase64PngV1)
    ));
    assert_eq!(
        registered.policy.fingerprint(),
        [4194304, 4194304, 4194304, 120]
    );
    assert!(endpoint(base, Source::Simulation).is_err());
}
#[tokio::test]
async fn default_worker_and_absent_database_authority_cannot_activate_trial() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    pool.close().await;
    let jobs = QualityJobs::worker(pool.clone());
    assert!(jobs.delegation.is_none());
    assert!(matches!(
        crate::worker::Unconfigured.authorize(&binding()).await,
        Err(Reason::CheckNotConfigured)
    ));
    let installer = TrustedInstallation::new(pool);
    let c = claim();
    assert!(
        installer
            .issue(
                &c,
                reference(),
                endpoint("https://approved.invalid/v1", Source::AuthorizedTrial).unwrap(),
                Utc::now() + chrono::Duration::minutes(5),
                false
            )
            .await
            .is_err()
    );
    assert!(jobs.delegation.is_none());
}
#[tokio::test]
async fn runtime_delegated_handle_never_invokes_alternate_generic_port() {
    struct Alternate;
    impl AuthorizedTargetPort for Alternate {
        async fn authorize(&self, _: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
            panic!("替代端口不得被调用")
        }
    }
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    pool.close().await;
    let mut jobs = QualityJobs::worker(pool);
    let d = delegation();
    let c = d.claim.clone();
    jobs.delegation = Some(Arc::new(d));
    assert_eq!(
        jobs.execute(
            &c,
            &api_manger_quality::QualityExecutor::new(1).unwrap(),
            &Alternate
        )
        .await,
        Err(Error::Forbidden)
    );
}
