#![cfg(feature = "trusted-model-test")]
use api_manger_access::credentials::{CredentialStore, Credentials, Reference, Validator};
use api_manger_quality::QualityExecutor;
use api_manger_quality_jobs::{
    Error,
    credentials::background::{RegisteredEndpoint, TrustedInstallation},
    worker::Claim,
};
use chrono::{DateTime, Utc};

// 编译真实产品调用形状；测试不调用它，所以不会发放许可、解密或发网络请求。
#[allow(dead_code)]
async fn trusted_installation_to_registered_execution<S: CredentialStore, V: Validator>(
    installation: &TrustedInstallation,
    claim: &Claim,
    reference: Reference,
    registered: RegisteredEndpoint,
    vault: &Credentials<S, V>,
    expires: DateTime<Utc>,
) -> Result<(), Error> {
    let (jobs, id) = installation
        .issue(claim, reference, registered, expires, false)
        .await?;
    let outcome = jobs
        .background_trial(claim, vault)
        .execute(&QualityExecutor::new(1).map_err(|_| Error::Invalid)?)
        .await;
    installation.revoke(id).await?;
    outcome
}
#[test]
fn product_entry_is_available_without_installing_or_executing_a_provider() {
    assert!(
        api_manger_quality_jobs::credentials::background::AuthorityId::for_revocation(0).is_err()
    );
}
