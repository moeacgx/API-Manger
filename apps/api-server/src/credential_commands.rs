//! 凭据轮换的受信组装入口；目前无正式用途启用、无 HTTP 解密路由。
use api_manger_access::{
    Secret,
    credentials::{
        CredentialStore, Credentials, Failure, KeyRing, Purpose, Reason, Receipt, Reference, Scope,
        Validator,
    },
};
use std::time::Duration;
pub struct CredentialCommands<S: CredentialStore, V: Validator> {
    service: Credentials<S, V>,
    enabled: Vec<Purpose>,
}
impl<S: CredentialStore, V: Validator> CredentialCommands<S, V> {
    pub fn closed(store: S, keys: KeyRing, validator: V) -> Result<Self, Reason> {
        Ok(Self {
            service: Credentials::new(store, keys, validator, Duration::from_secs(10))?,
            enabled: Vec::new(),
        })
    }
    #[cfg(feature = "postgres-integration")]
    pub fn isolated(
        store: S,
        keys: KeyRing,
        validator: V,
        purpose: Purpose,
    ) -> Result<Self, Reason> {
        let mut commands = Self::closed(store, keys, validator)?;
        commands.enabled.push(purpose);
        Ok(commands)
    }
    pub async fn rotate(
        &self,
        token: &str,
        reference: Reference,
        actual_scope: Scope,
        actual_purpose: Purpose,
        candidate: Secret,
    ) -> Result<Receipt, Failure> {
        if !self.enabled.contains(&actual_purpose)
            || reference.scope != actual_scope
            || reference.purpose != actual_purpose
        {
            return Err(Reason::Forbidden.into());
        }
        self.service.rotate(token, reference, candidate).await
    }
}
