//! 即时命令与显式编译的后台受信适配器；后台不保存 Cookie。
#[cfg(feature = "postgres-integration")]
pub mod background;
use crate::domain::{Source, TargetSnapshot};
use api_manger_access::{
    Secret,
    credentials::{CredentialStore, Credentials, Purpose, Reference, Scope, Validator},
};
use api_manger_quality::{
    AuthorizedTarget, AuthorizedTargetPort, Capabilities, ModelBinding, Reason,
};

/// 不实现 Serialize/Debug；URL、Cookie 与实际密钥均不进入计划和证据。
pub struct CommandTargetPort<'a, S: CredentialStore, V: Validator> {
    credentials: &'a Credentials<S, V>,
    session: &'a Secret,
    reference: Reference,
    scope: Scope,
    snapshot: &'a TargetSnapshot,
    base: &'a str,
}
impl<'a, S: CredentialStore, V: Validator> CommandTargetPort<'a, S, V> {
    /// scope/reference/base 仅来自受信登记器，绝非 HTTP DTO。
    pub fn registered(
        credentials: &'a Credentials<S, V>,
        session: &'a Secret,
        reference: Reference,
        scope: Scope,
        snapshot: &'a TargetSnapshot,
        base: &'a str,
    ) -> Result<Self, Reason> {
        if reference.purpose != Purpose::ModelTest
            || reference.scope != scope
            || snapshot.instance_id != Some(scope.instance_id)
            || snapshot.upstream_target_id != scope.upstream_target_id
            || snapshot.credential_id != Some(reference.id)
            || snapshot.credential_version != Some(reference.version)
            || snapshot.source != Source::AuthorizedTrial
            || scope.upstream_target_id.is_none()
        {
            return Err(Reason::AuthorizationDenied);
        }
        Ok(Self {
            credentials,
            session,
            reference,
            scope,
            snapshot,
            base,
        })
    }
}
impl<S: CredentialStore + Sync, V: Validator> AuthorizedTargetPort for CommandTargetPort<'_, S, V> {
    async fn authorize(&self, binding: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
        if binding != &self.snapshot.binding
            || self.snapshot.blocked(false, chrono::Utc::now()).is_some()
        {
            return Err(Reason::AuthorizationDenied);
        }
        let key = self
            .credentials
            .read_for_command(self.session, self.reference, self.scope, Purpose::ModelTest)
            .await
            .map_err(|_| Reason::CredentialUnavailable)?;
        AuthorizedTarget::registered_https(
            binding.clone(),
            self.base,
            key.as_str().to_owned(),
            Capabilities {
                text: true,
                html_drawing: false,
                image_generation: false,
            },
        )
    }
}
