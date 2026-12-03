//! 凭据轮换的受信组装入口；目前无正式用途启用、无 HTTP 解密路由。
use api_manger_access::{
    Secret,
    credentials::{
        CredentialStore, Credentials, Failure, KeyRing, Purpose, Reason, Receipt, Reference, Scope,
        Validator, Verdict, Verification,
    },
};
use std::time::Duration;
use std::{future::Future, pin::Pin, sync::Arc};

type Validation<'a> = Pin<Box<dyn Future<Output = Verification> + Send + 'a>>;
trait RegisteredValidator: Send + Sync {
    fn validate<'a>(
        &'a self,
        scope: Scope,
        purpose: Purpose,
        candidate: &'a Secret,
    ) -> Validation<'a>;
}
impl<V: Validator> RegisteredValidator for V {
    fn validate<'a>(
        &'a self,
        scope: Scope,
        purpose: Purpose,
        candidate: &'a Secret,
    ) -> Validation<'a> {
        Box::pin(Validator::verify(self, scope, purpose, candidate))
    }
}
/// 只由服务端受信组装持有；浏览器不能登记验证器、URL 或声明用途已启用。
#[derive(Default)]
pub struct TrustedValidators(Vec<(Purpose, Arc<dyn RegisteredValidator>)>);
impl TrustedValidators {
    pub fn register<V: Validator + 'static>(
        &mut self,
        purpose: Purpose,
        validator: V,
    ) -> Result<(), Reason> {
        if self.0.iter().any(|(p, _)| *p == purpose) {
            return Err(Reason::InvalidInput);
        }
        self.0.push((purpose, Arc::new(validator)));
        Ok(())
    }
}
impl Validator for TrustedValidators {
    async fn validate(&self, scope: Scope, purpose: Purpose, candidate: &Secret) -> Verdict {
        self.verify(scope, purpose, candidate).await.verdict
    }
    async fn verify(&self, scope: Scope, purpose: Purpose, candidate: &Secret) -> Verification {
        match self.0.iter().find(|(p, _)| *p == purpose) {
            Some((_, validator)) => validator.validate(scope, purpose, candidate).await,
            None => Verification {
                verdict: Verdict::Unproven,
                permit: None,
            },
        }
    }
}
pub struct CredentialCommands<S: CredentialStore, V: Validator> {
    service: Credentials<S, V>,
    enabled: Vec<Purpose>,
}
impl<S: CredentialStore, V: Validator> CredentialCommands<S, V> {
    pub fn enabled(&self, purpose: Purpose) -> bool {
        self.enabled.contains(&purpose)
    }
    pub async fn create(
        &self,
        token: &str,
        scope: Scope,
        purpose: Purpose,
        candidate: Secret,
    ) -> Result<Receipt, Failure> {
        if !self.enabled(purpose) {
            return Err(Reason::Unproven.into());
        }
        self.service.create(token, scope, purpose, candidate).await
    }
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

impl<S: CredentialStore> CredentialCommands<S, TrustedValidators> {
    pub fn registered(
        store: S,
        keys: KeyRing,
        validators: TrustedValidators,
    ) -> Result<Self, Reason> {
        let enabled = validators.0.iter().map(|(p, _)| *p).collect();
        Ok(Self {
            service: Credentials::new(store, keys, validators, Duration::from_secs(10))?,
            enabled,
        })
    }
}

impl<S: CredentialStore> CredentialCommands<S, TrustedValidators> {
    pub fn installed_upstream(
        store: S,
        keys: KeyRing,
        validator: api_manger_discovery::upstream_admin::InstalledPatValidator,
    ) -> Result<Self, Reason> {
        let mut validators = TrustedValidators::default();
        validators.register(Purpose::UpstreamAdmin, validator)?;
        Ok(Self {
            service: Credentials::new(store, keys, validators, Duration::from_secs(10))?
                .require_upstream_installation(),
            enabled: vec![Purpose::UpstreamAdmin],
        })
    }
}
