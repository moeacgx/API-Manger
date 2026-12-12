use super::*;
use crate::traffic_collector::tests::{grant, id};
fn config() -> TargetConfig {
    TargetConfig {
        target: id("target"),
        instance_id: 1,
        expected: grant(1, 1).expected,
        origin: "https://fixture.invalid".into(),
        credential_ref: id("opaque-ref"),
        credential_version: 1,
    }
}
#[test]
fn target_limits_exact_origin_and_unique_registration() {
    assert_eq!(validate_targets(&[]), Err(Error::Invalid));
    assert!(validate_targets(&[config()]).is_ok());
    assert_eq!(validate_targets(&[config(), config()]), Err(Error::Invalid));
    for origin in [
        "http://fixture.invalid",
        "https://fixture.invalid/",
        "https://fixture.invalid/path",
        "https://user@fixture.invalid",
        "https://fixture.invalid?x=1",
    ] {
        let mut c = config();
        c.origin = origin.into();
        assert_eq!(validate_targets(&[c]), Err(Error::Invalid));
    }
    let configs: Vec<_> = (0..33)
        .map(|n| {
            let mut c = config();
            c.target = id(&format!("t-{n}"));
            c
        })
        .collect();
    assert_eq!(validate_targets(&configs), Err(Error::Invalid));
}
#[tokio::test]
async fn absent_service_and_credential_provider_fail_closed() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    assert_eq!(
        run_once(pool, None, &id("target"), &DenyCredentials)
            .await
            .err(),
        Some(Error::Disabled)
    );
    let request = CredentialRequest {
        service: id("service"),
        target: id("target"),
        reference: id("ref"),
        version: 1,
        origin: "https://fixture.invalid".into(),
        authority_version: 1,
        instance_id: 1,
        scope: exact(&config().expected),
    };
    assert!(matches!(
        DenyCredentials.read(&request).await,
        Err(Error::Disabled)
    ));
}
#[cfg(feature = "postgres-integration")]
mod postgres;
