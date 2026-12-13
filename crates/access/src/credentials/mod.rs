//! 服务端凭据应用边界。Secret、密钥和信封均不实现 Debug/Serialize。
mod crypto;
#[cfg(feature = "trusted-model-test")]
mod delegated;
#[cfg(feature = "trusted-model-test")]
pub use delegated::TrustedModelTestJob;
pub mod installation;
#[cfg(test)]
mod installation_tests;
mod postgres;
use installation::PatPermit;

use crate::{Secret, token_digest};
pub use crypto::{AgentEnvelope, KeyRing};
use std::{future::Future, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    UpstreamAdmin,
    ModelTest,
    DownstreamAdmin,
}
impl Purpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UpstreamAdmin => "upstream_admin",
            Self::ModelTest => "model_test",
            Self::DownstreamAdmin => "downstream_admin",
        }
    }
}

/// 实例和上游内部 ID；URL 与显示名称不属于身份。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub instance_id: i64,
    pub upstream_target_id: Option<i64>,
}
impl Scope {
    pub(crate) fn valid(self, purpose: Purpose) -> bool {
        self.instance_id > 0
            && self.upstream_target_id.is_none_or(|id| id > 0)
            && (purpose == Purpose::DownstreamAdmin) == self.upstream_target_id.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub id: i64,
    pub purpose: Purpose,
    pub scope: Scope,
    pub version: i64,
}
impl Reference {
    fn valid(self) -> bool {
        self.id > 0 && self.version >= 0 && self.scope.valid(self.purpose)
    }
    fn next(self) -> Result<Self, Reason> {
        Ok(Self {
            version: self.version.checked_add(1).ok_or(Reason::StaleVersion)?,
            ..self
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Unauthenticated,
    Forbidden,
    StaleVersion,
    Rejected,
    TimedOut,
    Unproven,
    Unavailable,
    InvalidInput,
    CryptoFailed,
}
impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unauthenticated => "unauthenticated",
            Self::Forbidden => "forbidden",
            Self::StaleVersion => "stale_version",
            Self::Rejected => "rejected",
            Self::TimedOut => "timed_out",
            Self::Unproven => "unproven",
            Self::Unavailable => "unavailable",
            Self::InvalidInput => "invalid_input",
            Self::CryptoFailed => "crypto_failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    pub operation_id: Option<i64>,
    pub reason: Reason,
}
impl From<Reason> for Failure {
    fn from(reason: Reason) -> Self {
        Self {
            operation_id: None,
            reason,
        }
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Receipt {
    pub operation_id: i64,
    pub reference: Reference,
}

#[derive(serde::Serialize)]
pub struct Metadata {
    pub status: &'static str,
    pub reference: Option<Reference>,
}

/// 验证器由受信服务端装配，只返回固定结论；禁止返回原始响应或错误文本。
#[derive(Clone, Copy, Debug)]
pub enum Verdict {
    Approved,
    Rejected,
    Unproven,
}
pub struct Verification {
    pub verdict: Verdict,
    pub permit: Option<PatPermit>,
}
pub trait Validator: Send + Sync {
    fn verify(
        &self,
        scope: Scope,
        purpose: Purpose,
        candidate: &Secret,
    ) -> impl Future<Output = Verification> + Send {
        async move {
            Verification {
                verdict: self.validate(scope, purpose, candidate).await,
                permit: None,
            }
        }
    }
    fn validate(
        &self,
        scope: Scope,
        purpose: Purpose,
        candidate: &Secret,
    ) -> impl Future<Output = Verdict> + Send;
}

/// 存储端口的信封只能由 KeyRing 构造，不暴露密文或密钥。
pub struct Envelope {
    key_version: i32,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}
#[derive(Clone, Copy)]
pub struct Pending {
    id: i64,
    actor_id: i64,
    reference: Reference,
    // 经预期版本检查后只计算一次；加密、存储和回执共用同一提交引用。
    committed_reference: Reference,
    authorization_stamp: (i64, i64, i64),
    require_install_permit: bool,
}

/// 仅供受信适配器实现；必须使用真实 access 会话及授权行，不能信任 Actor 快照。
pub trait CredentialStore: Clone + Send + Sync {
    fn finish_verified(
        &self,
        digest: &str,
        pending: Pending,
        outcome: Result<Envelope, Reason>,
        permit: Option<PatPermit>,
    ) -> impl Future<Output = Result<Receipt, Failure>> + Send {
        async move {
            // 未实现持久围栏的存储端口不允许严格安装路径写入。
            let outcome = if pending.require_install_permit || permit.is_some() {
                Err(Reason::Unproven)
            } else {
                outcome
            };
            self.finish(digest, pending, outcome).await
        }
    }
    fn begin(
        &self,
        digest: Option<&str>,
        reference: Reference,
        create: bool,
    ) -> impl Future<Output = Result<Pending, Failure>> + Send;
    fn finish(
        &self,
        digest: &str,
        pending: Pending,
        outcome: Result<Envelope, Reason>,
    ) -> impl Future<Output = Result<Receipt, Failure>> + Send;
    fn load(
        &self,
        digest: &str,
        reference: Reference,
    ) -> impl Future<Output = Result<Envelope, Reason>> + Send;
    fn register_upstream_target(
        &self,
        digest: &str,
        instance_id: i64,
    ) -> impl Future<Output = Result<i64, Reason>> + Send;
    fn set_grant(
        &self,
        digest: &str,
        grantee_id: i64,
        scope: Scope,
        purpose: Purpose,
        granted: bool,
    ) -> impl Future<Output = Result<(), Reason>> + Send;
}

pub struct Credentials<S: CredentialStore, V: Validator> {
    store: S,
    keys: KeyRing,
    validator: V,
    validation_timeout: Duration,
    require_install_permit: bool,
}
impl<S: CredentialStore, V: Validator> Credentials<S, V> {
    pub fn new(
        store: S,
        keys: KeyRing,
        validator: V,
        validation_timeout: Duration,
    ) -> Result<Self, Reason> {
        if validation_timeout.is_zero() || validation_timeout > Duration::from_secs(30) {
            return Err(Reason::InvalidInput);
        }
        Ok(Self {
            store,
            keys,
            validator,
            validation_timeout,
            require_install_permit: false,
        })
    }

    /// 可信安装 PAT 专用；普通用途与旧测试端口保持原合同。
    pub fn require_upstream_installation(mut self) -> Self {
        self.require_install_permit = true;
        self
    }

    /// 内部目标登记，不写渠道目录或外部系统；后续目录需保存返回的内部 ID。
    pub async fn register_upstream_target(
        &self,
        token: &str,
        instance_id: i64,
    ) -> Result<i64, Reason> {
        if instance_id <= 0 {
            return Err(Reason::InvalidInput);
        }
        self.store
            .register_upstream_target(&digest(token)?, instance_id)
            .await
    }

    /// 仅实例已授权的管理员可管理本模块的用途/对象授权，不修改 access 基础角色或授权。
    pub async fn set_grant(
        &self,
        token: &str,
        grantee_id: i64,
        scope: Scope,
        purpose: Purpose,
        granted: bool,
    ) -> Result<(), Reason> {
        if grantee_id <= 0 || !scope.valid(purpose) {
            return Err(Reason::InvalidInput);
        }
        self.store
            .set_grant(&digest(token)?, grantee_id, scope, purpose, granted)
            .await
    }

    pub async fn create(
        &self,
        token: &str,
        scope: Scope,
        purpose: Purpose,
        candidate: Secret,
    ) -> Result<Receipt, Failure> {
        self.replace(
            token,
            Reference {
                id: 1,
                purpose,
                scope,
                version: 0,
            },
            true,
            candidate,
        )
        .await
    }

    pub async fn rotate(
        &self,
        token: &str,
        reference: Reference,
        candidate: Secret,
    ) -> Result<Receipt, Failure> {
        if reference.version == 0 {
            return Err(Reason::InvalidInput.into());
        }
        self.replace(token, reference, false, candidate).await
    }

    async fn replace(
        &self,
        token: &str,
        reference: Reference,
        create: bool,
        candidate: Secret,
    ) -> Result<Receipt, Failure> {
        if !reference.valid() {
            return Err(Reason::InvalidInput.into());
        }
        let token_digest = digest(token).ok();
        // 先提交不含正文的操作号；任何网络验证均在此事务结束后进行。
        let mut pending = self
            .store
            .begin(token_digest.as_deref(), reference, create)
            .await?;
        pending.require_install_permit =
            self.require_install_permit && reference.purpose == Purpose::UpstreamAdmin;
        let mut permit = None;
        let outcome = if candidate.is_empty() || candidate.len() > 16384 {
            Err(Reason::InvalidInput)
        } else {
            match tokio::time::timeout(
                self.validation_timeout,
                self.validator
                    .verify(reference.scope, reference.purpose, &candidate),
            )
            .await
            {
                Ok(Verification {
                    verdict: Verdict::Approved,
                    permit: verified,
                }) => {
                    permit = verified;
                    if pending.require_install_permit && permit.is_none() {
                        Err(Reason::Unproven)
                    } else {
                        self.keys.encrypt(pending.committed_reference, &candidate)
                    }
                }
                Ok(Verification {
                    verdict: Verdict::Rejected,
                    ..
                }) => Err(Reason::Rejected),
                Ok(Verification {
                    verdict: Verdict::Unproven,
                    ..
                }) => Err(Reason::Unproven),
                Err(_) => Err(Reason::TimedOut),
            }
        };
        self.store
            .finish_verified(
                token_digest.as_deref().ok_or(Reason::Unauthenticated)?,
                pending,
                outcome,
                permit,
            )
            .await
    }

    /// 仅在后续业务命令内部调用，实际用途和作用域由该命令确定，不采用客户端引用自证。
    /// 返回的正文只能交给受信适配器；HTTP、Agent、日志与证据不得序列化正文。
    pub async fn read_for_command(
        &self,
        token: &str,
        reference: Reference,
        actual_scope: Scope,
        actual_purpose: Purpose,
    ) -> Result<Secret, Reason> {
        if !reference.valid() || reference.version == 0 {
            return Err(Reason::InvalidInput);
        }
        if reference.scope != actual_scope || reference.purpose != actual_purpose {
            return Err(Reason::Forbidden);
        }
        let envelope = self.store.load(&digest(token)?, reference).await?;
        self.keys.decrypt(reference, &envelope)
    }
}
fn digest(token: &str) -> Result<String, Reason> {
    token_digest(token).map_err(|_| Reason::Unauthenticated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    // 仅模拟版本持久化，用实际应用命令与真实 AEAD 验证版本契约；授权由隔离数据库覆盖。
    #[derive(Clone, Default)]
    struct MemoryStore(Arc<Mutex<Option<(Reference, Envelope)>>>);
    impl CredentialStore for MemoryStore {
        async fn begin(
            &self,
            _: Option<&str>,
            mut reference: Reference,
            create: bool,
        ) -> Result<Pending, Failure> {
            let state = self.0.lock().unwrap();
            if create {
                if state.is_some() {
                    return Err(Reason::StaleVersion.into());
                }
                reference.id = 42;
            } else if state.as_ref().map(|(stored, _)| *stored) != Some(reference) {
                return Err(Reason::StaleVersion.into());
            }
            Ok(Pending {
                id: 1,
                actor_id: 1,
                reference,
                committed_reference: reference.next()?,
                authorization_stamp: (0, 0, 0),
                require_install_permit: false,
            })
        }
        async fn finish(
            &self,
            _: &str,
            pending: Pending,
            outcome: Result<Envelope, Reason>,
        ) -> Result<Receipt, Failure> {
            *self.0.lock().unwrap() = Some((pending.committed_reference, outcome?));
            Ok(Receipt {
                operation_id: pending.id,
                reference: pending.committed_reference,
            })
        }
        async fn load(&self, _: &str, reference: Reference) -> Result<Envelope, Reason> {
            let state = self.0.lock().unwrap();
            let (stored, envelope) = state.as_ref().ok_or(Reason::StaleVersion)?;
            if *stored != reference {
                return Err(Reason::StaleVersion);
            }
            Ok(Envelope {
                key_version: envelope.key_version,
                nonce: envelope.nonce.clone(),
                ciphertext: envelope.ciphertext.clone(),
            })
        }
        async fn register_upstream_target(&self, _: &str, _: i64) -> Result<i64, Reason> {
            Err(Reason::Forbidden)
        }
        async fn set_grant(
            &self,
            _: &str,
            _: i64,
            _: Scope,
            _: Purpose,
            _: bool,
        ) -> Result<(), Reason> {
            Err(Reason::Forbidden)
        }
    }
    struct Approved;
    impl Validator for Approved {
        async fn validate(&self, _: Scope, _: Purpose, _: &Secret) -> Verdict {
            Verdict::Approved
        }
    }
    fn keys() -> KeyRing {
        KeyRing::from_test_config(Secret::new(format!("1;1:{}", "03".repeat(32)))).unwrap()
    }

    #[tokio::test]
    async fn creation_and_rotations_bind_the_committed_version() {
        let store = MemoryStore::default();
        let service =
            Credentials::new(store.clone(), keys(), Approved, Duration::from_secs(1)).unwrap();
        let token = Secret::new("c".repeat(64));
        let scope = Scope {
            instance_id: 7,
            upstream_target_id: Some(11),
        };
        let first = service
            .create(
                &token,
                scope,
                Purpose::ModelTest,
                Secret::new("synthetic-created".into()),
            )
            .await
            .unwrap();
        assert_eq!(first.reference.id, 42);
        assert_eq!(first.reference.version, 1);
        assert!(
            service
                .read_for_command(&token, first.reference, scope, Purpose::ModelTest)
                .await
                .unwrap()
                .as_str()
                == "synthetic-created"
        );
        let mut reference = first.reference;
        for expected_version in [2, 3] {
            let receipt = service
                .rotate(&token, reference, Secret::new("synthetic-rotated".into()))
                .await
                .unwrap();
            assert_eq!(receipt.reference.version, expected_version);
            assert!(
                service
                    .read_for_command(&token, receipt.reference, scope, Purpose::ModelTest)
                    .await
                    .unwrap()
                    .as_str()
                    == "synthetic-rotated"
            );
            assert!(matches!(
                service
                    .read_for_command(&token, reference, scope, Purpose::ModelTest)
                    .await,
                Err(Reason::StaleVersion)
            ));
            reference = receipt.reference;
        }
        let state = store.0.lock().unwrap();
        let (stored, envelope) = state.as_ref().unwrap();
        for version in [0, 1, 2, 4] {
            assert!(matches!(
                keys().decrypt(Reference { version, ..*stored }, envelope),
                Err(Reason::CryptoFailed)
            ));
        }
        assert_eq!(
            Reference {
                version: i64::MAX,
                ..reference
            }
            .next(),
            Err(Reason::StaleVersion)
        );
    }
    #[tokio::test]
    async fn strict_installation_path_rejects_boolean_approval_without_a_stamp() {
        let store = MemoryStore::default();
        let service = Credentials::new(store.clone(), keys(), Approved, Duration::from_secs(1))
            .unwrap()
            .require_upstream_installation();
        let failure = service
            .create(
                &"c".repeat(64),
                Scope {
                    instance_id: 7,
                    upstream_target_id: Some(11),
                },
                Purpose::UpstreamAdmin,
                Secret::new("synthetic-inert".into()),
            )
            .await
            .unwrap_err();
        assert_eq!(failure.reason, Reason::Unproven);
        assert!(store.0.lock().unwrap().is_none());
    }
}
