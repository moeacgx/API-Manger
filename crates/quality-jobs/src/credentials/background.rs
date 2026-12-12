//! 显式受信安装适配器，由 trusted-model-test 显式编译开启。
//! 无 HTTP DTO、Cookie、后台全局密钥读取器；重启丢失委托并回到未配置。
mod durable;
pub use durable::{AuthorityId, TrustedInstallation};
mod scheduler;
pub use scheduler::{ApprovedRegistration, SchedulePermission, TrustedScheduler};

use crate::artifacts::ArtifactPolicy;
use crate::{
    Error, QualityJobs,
    domain::{Source, TargetSnapshot},
    postgres::transaction,
    worker::Claim,
};
use api_manger_access::credentials::{
    CredentialStore, Credentials, Purpose, Reference, Scope, TrustedModelTestJob, Validator,
};
use api_manger_quality::{
    ArtifactAdapters, AuthorizedTarget, AuthorizedTargetPort, Capabilities,
    FingerprintRegistration, HtmlAdapter, ImageAdapter, ModelBinding, Reason,
};
use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use std::sync::Arc;
#[cfg(feature = "postgres-integration")]
use tokio::sync::{RwLock, RwLockReadGuard};

/// URL 只允许安装适配器从自有登记表取得，不能从用户计划或 HTTP DTO 构造。
/// 必须同时声明完整线路绑定与内部目标 ID，验证器不把显示名或 URL 当作身份。
#[derive(Clone)]
pub struct RegisteredEndpoint {
    scope: Scope,
    binding: ModelBinding,
    registration_version: i64,
    source: Source,
    base: String,
    artifacts: Option<RegisteredArtifacts>,
    chat_streaming: Option<(bool, bool)>,
    fingerprint: Option<Arc<FingerprintRegistration>>,
}
#[derive(Clone)]
struct RegisteredArtifacts {
    adapters: ArtifactAdapters,
    policy: ArtifactPolicy,
}
impl RegisteredArtifacts {
    fn matches_policy(&self, policy: &ArtifactPolicy) -> bool {
        self.policy.fingerprint() == policy.fingerprint()
    }
}
impl RegisteredEndpoint {
    pub fn trusted(
        scope: Scope,
        binding: ModelBinding,
        registration_version: i64,
        source: Source,
        base: String,
    ) -> Result<Self, Error> {
        // 正式委托不接受合成来源；测试特性只增加显式隔离夹具分支。
        if !source_allowed(source) {
            return Err(Error::Invalid);
        }
        if source == Source::AuthorizedTrial {
            let url = url::Url::parse(&base).map_err(|_| Error::Invalid)?;
            let local = match url.host() {
                Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
                Some(url::Host::Ipv6(ip)) => {
                    ip.is_loopback()
                        || ip.is_unspecified()
                        || ip
                            .to_ipv4_mapped()
                            .is_some_and(|ip| ip.is_loopback() || ip.is_unspecified())
                }
                Some(url::Host::Domain(host)) => {
                    let host = host.trim_end_matches('.');
                    host.eq_ignore_ascii_case("localhost") || host.ends_with(".localhost")
                }
                None => true,
            };
            if local {
                return Err(Error::Invalid);
            }
        }
        let endpoint = Self {
            scope,
            binding,
            registration_version,
            source,
            base,
            artifacts: None,
            chat_streaming: None,
            fingerprint: None,
        };
        if scope.instance_id <= 0
            || scope.upstream_target_id.is_none_or(|id| id <= 0)
            || registration_version <= 0
        {
            return Err(Error::Invalid);
        }
        // 只做 URL/协议静态校验，不建立连接；验证占位串不进入存储或回执。
        endpoint
            .target("registration-check-only".into())
            .map_err(|_| Error::Invalid)?;
        Ok(endpoint)
    }
    /// 受信安装宿主可显式挂载唯一指纹登记；不从 Claim、计划 DTO 或 executor 继承。
    pub fn register_fingerprint(
        mut self,
        registration: FingerprintRegistration,
    ) -> Result<Self, Error> {
        if self.source != Source::AuthorizedTrial
            || self.fingerprint.is_some()
            || !registration.matches_registered_binding(&self.binding)
        {
            return Err(Error::Invalid);
        }
        self.fingerprint = Some(Arc::new(registration));
        Ok(self)
    }
    fn fingerprint_for_claim(
        &self,
        claim: &Claim,
        authority_expires: DateTime<Utc>,
        budget: Option<api_manger_quality::FingerprintRequestBudget>,
    ) -> Option<Arc<FingerprintRegistration>> {
        let registration = self.fingerprint.as_ref()?;
        let expires_ms = u64::try_from(authority_expires.timestamp_millis()).ok()?;
        let snapshot_expires_ms =
            u64::try_from(claim.snapshot.expires_at.timestamp_millis()).ok()?;
        let budget = budget?;
        (self.source == Source::AuthorizedTrial
            && self.matches(&claim.snapshot)
            && registration.matches_registered_plan(
                &claim.snapshot.binding,
                &claim.key,
                claim.version,
                claim.round,
            )
            && registration.matches_request_budget(&budget)
            && registration.expires_at_ms() <= snapshot_expires_ms
            && registration.within_approval_expiry(expires_ms))
        .then(|| registration.clone())
    }
    /// 仅安装方将独立 ModelTest 登记与封闭协议及有界存储策略一并登记。
    /// 必须在 issue 前调用；Worker、计划和 HTTP DTO 不接收此配置。
    pub fn register_artifacts(
        mut self,
        adapters: ArtifactAdapters,
        policy: ArtifactPolicy,
    ) -> Result<Self, Error> {
        if !source_allowed(self.source)
            || (adapters.html.is_none() && adapters.image.is_none())
            || !matches!(adapters.html, None | Some(HtmlAdapter::ChatCompletionsV1))
        {
            return Err(Error::Invalid);
        }
        self.artifacts = Some(RegisteredArtifacts { adapters, policy });
        Ok(self)
    }

    pub fn register_chat_streaming(mut self, request_usage: bool, logprobs: bool) -> Self {
        self.chat_streaming = Some((request_usage, logprobs));
        self
    }

    fn target(&self, key: String) -> Result<AuthorizedTarget, Reason> {
        let capabilities = self.capabilities();
        let target = match self.source {
            Source::AuthorizedTrial => AuthorizedTarget::registered_https(
                self.binding.clone(),
                &self.base,
                key,
                capabilities,
            ),
            #[cfg(feature = "postgres-integration")]
            Source::ProtocolFixture => AuthorizedTarget::protocol_fixture(
                self.binding.clone(),
                &self.base,
                key,
                capabilities,
            ),
            #[cfg(not(feature = "postgres-integration"))]
            Source::ProtocolFixture => Err(Reason::AuthorizationDenied),
            Source::Simulation => Err(Reason::AuthorizationDenied),
        }?;
        self.apply_adapters(target)
    }

    fn capabilities(&self) -> Capabilities {
        let adapters = self.adapters();
        Capabilities {
            text: true,
            html_drawing: adapters.html.is_some(),
            image_generation: adapters.image.is_some(),
        }
    }

    fn adapters(&self) -> ArtifactAdapters {
        self.artifacts
            .as_ref()
            .map_or_else(ArtifactAdapters::default, |registered| registered.adapters)
    }

    fn apply_adapters(&self, target: AuthorizedTarget) -> Result<AuthorizedTarget, Reason> {
        let adapters = self.adapters();
        let target = if adapters.html.is_some() || adapters.image.is_some() {
            target.with_artifact_adapters(adapters)?
        } else {
            target
        };
        match self.chat_streaming {
            Some((request_usage, logprobs)) => target.with_chat_streaming(request_usage, logprobs),
            None => Ok(target),
        }
    }
    fn matches(&self, snapshot: &TargetSnapshot) -> bool {
        snapshot.instance_id == Some(self.scope.instance_id)
            && snapshot.upstream_target_id == self.scope.upstream_target_id
            && snapshot.binding == self.binding
            && snapshot.registration_version == self.registration_version
            && snapshot.source == self.source
    }
}

/// 不实现 Clone/Debug/Serialize；撤回句柄可共享，但不存在重新开启方法。
pub struct Delegation {
    endpoint: RegisteredEndpoint,
    reference: Reference,
    claim: Claim,
    stamp: (i64, i64, i64),
    expires: DateTime<Utc>,
    allow_periodic: bool,
    #[cfg(feature = "postgres-integration")]
    active: Arc<RwLock<bool>>,
    durable_id: Option<i64>,
}
#[cfg(feature = "postgres-integration")]
pub struct Withdrawal(Arc<RwLock<bool>>);
#[cfg(feature = "postgres-integration")]
impl Withdrawal {
    /// 等待已持读锁的短事务结束；返回后不再允许新的密钥访问或请求意图。
    pub async fn revoke(&self) {
        *self.0.write().await = false;
    }
}
impl Delegation {
    fn configured(&self) -> bool {
        source_allowed(self.endpoint.source)
            && (self.durable_id.is_some() || fixture_allowed(self.endpoint.source))
    }
    pub(crate) fn expires_at(&self) -> DateTime<Utc> {
        self.expires
    }
    pub(crate) fn requires_formal_finish_authority(&self) -> bool {
        self.durable_id.is_some() && self.endpoint.source == Source::AuthorizedTrial
    }

    fn matches(&self, claim: &Claim) -> bool {
        self.configured()
            && claim.actor == self.claim.actor
            && claim.id == self.claim.id
            && claim.round == self.claim.round
            && claim.fence == self.claim.fence
            && claim.key == self.claim.key
            && claim.version == self.claim.version
            && claim.snapshot == self.claim.snapshot
            && claim.periodic == self.claim.periodic
            && (!claim.periodic || self.allow_periodic)
            && self.endpoint.matches(&claim.snapshot)
            && reference_matches(self.reference, &claim.snapshot)
    }
    #[cfg(feature = "postgres-integration")]
    pub(crate) async fn lease(&self) -> Result<RwLockReadGuard<'_, bool>, Error> {
        let guard = self.active.read().await;
        if !*guard {
            return Err(Error::Forbidden);
        }
        Ok(guard)
    }
    pub(crate) async fn current(
        &self,
        conn: &mut PgConnection,
        claim: &Claim,
    ) -> Result<bool, Error> {
        if !self.matches(claim) || !model_test_authority(conn, claim, self.reference).await? {
            return Ok(false);
        }
        let live: bool = sqlx::query_scalar("SELECT clock_timestamp()<$1")
            .bind(self.expires)
            .fetch_one(&mut *conn)
            .await?;
        if !live || stamp(conn, claim, self.reference.scope).await? != self.stamp {
            return Ok(false);
        }
        match self.durable_id {
            Some(id) => self.durable_current(conn, id).await,
            // 内存委托永远不能充当真实试运行的持久权威。
            None => Ok(fixture_allowed(self.endpoint.source)),
        }
    }
    #[cfg(feature = "trusted-model-test")]
    pub(crate) async fn artifact_current(
        &self,
        conn: &mut PgConnection,
        claim: &Claim,
    ) -> Result<bool, Error> {
        if self.durable_id.is_none() || self.endpoint.artifacts.is_none() || !self.matches(claim) {
            return Ok(false);
        }
        let Some(id) = self.durable_id else {
            return Ok(false);
        };
        self.durable_current(conn, id).await
    }
    pub(crate) fn artifact_policy_matches(&self, policy: &ArtifactPolicy) -> bool {
        self.endpoint
            .artifacts
            .as_ref()
            .is_some_and(|registered| registered.matches_policy(policy))
    }
    pub(crate) fn artifact_allows(&self, media_type: &str) -> bool {
        self.endpoint
            .artifacts
            .as_ref()
            .is_some_and(|registered| match media_type {
                "text/html" => registered.adapters.html.is_some(),
                "image/png" => registered.adapters.image.is_some(),
                _ => false,
            })
    }
}
fn reference_matches(reference: Reference, snapshot: &TargetSnapshot) -> bool {
    reference.purpose == Purpose::ModelTest
        && reference.id > 0
        && reference.version > 0
        && snapshot.instance_id == Some(reference.scope.instance_id)
        && snapshot.upstream_target_id == reference.scope.upstream_target_id
        && reference.scope.upstream_target_id.is_some_and(|id| id > 0)
        && snapshot.credential_id == Some(reference.id)
        && snapshot.credential_version == Some(reference.version)
}
async fn stamp(
    conn: &mut PgConnection,
    claim: &Claim,
    scope: Scope,
) -> Result<(i64, i64, i64), Error> {
    Ok(sqlx::query_as("SELECT u.management_version,i.version,t.version FROM access_users u CROSS JOIN access_instances i JOIN access_credential_targets t ON t.instance_id=i.id WHERE u.id=$1 AND i.id=$2 AND t.id=$3")
        .bind(claim.actor).bind(scope.instance_id).bind(scope.upstream_target_id).fetch_one(conn).await?)
}
/// 合成来源也不能绕开委托用途授权；普通旧夹具仍走原执行路径。
async fn model_test_authority(
    conn: &mut PgConnection,
    claim: &Claim,
    reference: Reference,
) -> Result<bool, Error> {
    if !reference_matches(reference, &claim.snapshot) {
        return Ok(false);
    }
    if !crate::worker::worker_authority(conn, claim.actor, claim.snapshot.instance_id).await? {
        return Ok(false);
    }
    let target:Option<i64>=sqlx::query_scalar("SELECT id FROM access_credential_targets WHERE id=$1 AND instance_id=$2 AND enabled FOR SHARE")
        .bind(reference.scope.upstream_target_id).bind(reference.scope.instance_id).fetch_optional(&mut *conn).await?;
    let grant:Option<i64>=sqlx::query_scalar("SELECT actor_id FROM access_credential_grants WHERE actor_id=$1 AND instance_id=$2 AND target_id=$3 AND purpose='model_test' FOR SHARE")
        .bind(claim.actor).bind(reference.scope.instance_id).bind(reference.scope.upstream_target_id).fetch_optional(&mut *conn).await?;
    let credential:Option<i64>=sqlx::query_scalar("SELECT version FROM access_credentials WHERE id=$1 AND instance_id=$2 AND target_id=$3 AND purpose='model_test' AND NOT revoked FOR SHARE")
        .bind(reference.id).bind(reference.scope.instance_id).bind(reference.scope.upstream_target_id).fetch_optional(conn).await?;
    Ok(target.is_some() && grant.is_some() && credential == Some(reference.version))
}
impl QualityJobs {
    /// 仅既有隔离协议夹具可调用；真实试运行必须经过 TrustedInstallation。
    /// 委托限定这一次活租约；恢复、换轮、换凭据或重启均需重新显式登记。
    #[cfg(feature = "postgres-integration")]
    pub async fn delegate_background_trial(
        &self,
        claim: &Claim,
        reference: Reference,
        endpoint: RegisteredEndpoint,
        expires: DateTime<Utc>,
        allow_periodic: bool,
    ) -> Result<(Self, Withdrawal), Error> {
        if endpoint.source != Source::ProtocolFixture
            || self.identity.is_some()
            || self.delegation.is_some()
            || !endpoint.matches(&claim.snapshot)
            || !reference_matches(reference, &claim.snapshot)
            || (claim.periodic && !allow_periodic)
            || expires > claim.snapshot.expires_at
        {
            return Err(Error::Forbidden);
        }
        let mut tx = transaction(&self.pool).await?;
        let bounded: bool = sqlx::query_scalar(
            "SELECT $1>clock_timestamp() AND $1<=clock_timestamp()+interval '1 hour'",
        )
        .bind(expires)
        .fetch_one(&mut *tx)
        .await?;
        if !bounded
            || !model_test_authority(&mut tx, claim, reference).await?
            || !self.gate_on(&mut tx, claim, None).await?
        {
            return Err(Error::Forbidden);
        }
        if crate::postgres::delegated_unresolved_on(&mut tx, claim).await? {
            return Err(Error::Forbidden);
        }
        let stamp = stamp(&mut tx, claim, reference.scope).await?;
        tx.commit().await?;
        let active = Arc::new(RwLock::new(true));
        let delegation = Delegation {
            endpoint,
            reference,
            claim: claim.clone(),
            stamp,
            expires,
            allow_periodic,
            active: active.clone(),
            durable_id: None,
        };
        let mut jobs = self.clone();
        jobs.delegation = Some(Arc::new(delegation));
        Ok((jobs, Withdrawal(active)))
    }
    /// 返回绑定本排程器的操作句柄，不能作为 AuthorizedTargetPort 混接到无委托排程器。
    pub fn background_trial<'a, S: CredentialStore, V: Validator>(
        &'a self,
        claim: &'a Claim,
        credentials: &'a Credentials<S, V>,
    ) -> BackgroundTrial<'a, S, V> {
        BackgroundTrial {
            port: BackgroundPort {
                jobs: self,
                claim,
                credentials,
            },
        }
    }
}
/// 仅显式编译适配器可用；不暴露密钥、原始目标或可被错误重装配的域端口。
pub struct BackgroundTrial<'a, S: CredentialStore, V: Validator> {
    port: BackgroundPort<'a, S, V>,
}
impl<S: CredentialStore, V: Validator> BackgroundTrial<'_, S, V> {
    /// 合成回归探测只返回安全来源，不返回 AuthorizedTarget 或密钥。
    pub async fn check_authorization(
        &self,
        binding: &ModelBinding,
    ) -> Result<api_manger_quality::EvidenceSource, Reason> {
        Ok(self.port.authorize(binding).await?.source())
    }
    /// 服务端合成回归可单独验证意图边界；已经提交即保守计费，不可自动重试。
    pub async fn reserve_sample(&self, binding: &ModelBinding, sample: &str) -> Result<(), Reason> {
        self.port.before_request(binding, sample).await
    }
    pub async fn execute(
        &self,
        executor: &api_manger_quality::QualityExecutor,
    ) -> Result<(), Error> {
        let delegation = self.port.jobs.delegation.as_ref();
        let fingerprint = delegation.and_then(|delegation| {
            delegation.endpoint.fingerprint_for_claim(
                self.port.claim,
                delegation.expires,
                self.port
                    .fingerprint_budget(&self.port.claim.snapshot.binding),
            )
        });
        let scoped = executor.scoped_registered_fingerprint(fingerprint);
        self.port
            .jobs
            .execute_registered(self.port.claim, &scoped, &self.port)
            .await
    }
}
struct BackgroundPort<'a, S: CredentialStore, V: Validator> {
    jobs: &'a QualityJobs,
    claim: &'a Claim,
    credentials: &'a Credentials<S, V>,
}
struct JobProof<'a> {
    jobs: &'a QualityJobs,
    claim: &'a Claim,
}
impl TrustedModelTestJob for JobProof<'_> {
    async fn authorize(
        &self,
        conn: &mut PgConnection,
    ) -> Result<(i64, Reference), api_manger_access::credentials::Reason> {
        let denied = api_manger_access::credentials::Reason::Forbidden;
        let delegation = self.jobs.delegation.as_ref().ok_or(denied)?;
        if !self
            .jobs
            .gate_on(conn, self.claim, None)
            .await
            .map_err(|_| denied)?
        {
            return Err(denied);
        }
        Ok((self.claim.actor, delegation.reference))
    }
}
impl<S: CredentialStore, V: Validator> AuthorizedTargetPort for BackgroundPort<'_, S, V> {
    async fn authorize(&self, binding: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
        let delegation = self
            .jobs
            .delegation
            .as_ref()
            .ok_or(Reason::CheckNotConfigured)?;
        if !delegation.configured() || binding != &self.claim.snapshot.binding {
            return Err(Reason::AuthorizationDenied);
        }
        #[cfg(feature = "postgres-integration")]
        let _permit = delegation
            .lease()
            .await
            .map_err(|_| Reason::AuthorizationDenied)?;
        let mut tx = transaction(&self.jobs.pool)
            .await
            .map_err(|_| Reason::AuthorizationDenied)?;
        let key = self
            .credentials
            .read_for_delegated_model_test(
                &mut tx,
                &JobProof {
                    jobs: self.jobs,
                    claim: self.claim,
                },
            )
            .await
            .map_err(|_| Reason::AuthorizationDenied)?;
        tx.commit().await.map_err(|_| Reason::AuthorizationDenied)?;
        // 短事务已提交，密钥只送入这份服务端登记的精确目标。
        delegation.endpoint.target(key.as_str().to_owned())
    }
    async fn before_request(&self, binding: &ModelBinding, sample: &str) -> Result<(), Reason> {
        let Some(delegation) = self.jobs.delegation.as_ref().filter(|d| d.configured()) else {
            return Err(Reason::CheckNotConfigured);
        };
        if crate::artifacts::artifact_sample(sample).is_some()
            && (delegation.durable_id.is_none()
                || crate::artifacts::artifact_sample(sample)
                    .is_none_or(|media| !delegation.artifact_allows(media))
                || self
                    .jobs
                    .artifact_policy
                    .as_ref()
                    .is_none_or(|policy| !delegation.artifact_policy_matches(policy)))
        {
            return Err(Reason::CheckNotConfigured);
        }
        if binding != &self.claim.snapshot.binding
            || !self
                .jobs
                .gate(self.claim, Some(sample))
                .await
                .map_err(|_| Reason::AuthorizationDenied)?
        {
            return Err(Reason::AuthorizationDenied);
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "postgres-integration"))]
mod tests {
    use super::*;
    use api_manger_access::{
        Secret,
        credentials::{KeyRing, Verdict},
        postgres::PostgresStore,
    };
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
            source: Source::ProtocolFixture,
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
    fn reference() -> Reference {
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
    fn claim() -> Claim {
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
    pub(super) fn delegation() -> Delegation {
        Delegation {
            endpoint: RegisteredEndpoint::trusted(
                reference().scope,
                binding(),
                1,
                Source::ProtocolFixture,
                "http://127.0.0.1:1/v1".into(),
            )
            .unwrap(),
            reference: reference(),
            claim: claim(),
            stamp: (1, 1, 1),
            expires: Utc::now() + chrono::Duration::minutes(5),
            allow_periodic: false,
            active: Arc::new(RwLock::new(true)),
            durable_id: None,
        }
    }
    #[test]
    fn complete_registration_and_job_identity_are_not_interchangeable() {
        let d = delegation();
        assert!(d.matches(&d.claim));
        for field in 0..16 {
            let mut c = d.claim.clone();
            match field {
                0 => c.actor += 1,
                1 => c.snapshot.instance_id = Some(6),
                2 => c.snapshot.upstream_target_id = Some(6),
                3 => c.snapshot.binding.line_id = "other".into(),
                4 => c.snapshot.binding.group_id = "other".into(),
                5 => c.snapshot.binding.request_model = "other".into(),
                6 => c.snapshot.binding.expected_model = "other".into(),
                7 => c.snapshot.binding.mapping_version = "other".into(),
                8 => c.snapshot.registration_version += 1,
                9 => c.snapshot.credential_id = Some(6),
                10 => c.snapshot.credential_version = Some(6),
                11 => c.version += 1,
                12 => c.key = "other".into(),
                13 => c.round += 1,
                14 => c.fence += 1,
                _ => c.periodic = true,
            }
            assert!(!d.matches(&c), "field {field}");
        }
        for purpose in [Purpose::UpstreamAdmin, Purpose::DownstreamAdmin] {
            assert!(!reference_matches(
                Reference {
                    purpose,
                    ..reference()
                },
                &d.claim.snapshot
            ));
        }
    }
    #[test]
    fn fixture_registration_rejects_external_destinations_and_source_upgrade() {
        for url in [
            "http://example.invalid/v1",
            "https://127.0.0.1/v1",
            "http://user@127.0.0.1/v1",
            "http://127.0.0.1/v1?target=evil",
            "http://127.0.0.1/v1#fragment",
        ] {
            assert!(
                RegisteredEndpoint::trusted(
                    reference().scope,
                    binding(),
                    1,
                    Source::ProtocolFixture,
                    url.into()
                )
                .is_err()
            );
        }
        let d = delegation();
        let mut s = d.claim.snapshot.clone();
        s.source = Source::AuthorizedTrial;
        assert!(!d.endpoint.matches(&s));
        assert!(
            RegisteredEndpoint::trusted(
                reference().scope,
                binding(),
                1,
                Source::Simulation,
                "http://127.0.0.1:1".into()
            )
            .is_err()
        );
    }
    #[tokio::test]
    async fn withdrawal_waits_for_committed_boundary_and_never_reenables() {
        let d = delegation();
        let permit = d.lease().await.unwrap();
        let handle = Withdrawal(d.active.clone());
        let mut withdrawal = Box::pin(handle.revoke());
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut withdrawal)
                .await
                .is_err()
        );
        drop(permit);
        withdrawal.await;
        assert!(d.lease().await.is_err());
        handle.revoke().await;
        assert!(d.lease().await.is_err());
    }
    #[tokio::test]
    async fn delegated_handle_rejects_inverse_port_mixup_without_database_access() {
        struct Alternate;
        impl AuthorizedTargetPort for Alternate {
            async fn authorize(&self, _: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
                panic!("不应调用替代目标端口")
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
    struct DisabledValidator;
    impl Validator for DisabledValidator {
        async fn validate(&self, _: Scope, _: Purpose, _: &Secret) -> Verdict {
            Verdict::Unproven
        }
    }
    #[tokio::test]
    async fn absent_delegation_never_touches_closed_database_or_credentials() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .unwrap();
        pool.close().await;
        let jobs = QualityJobs::worker(pool.clone());
        let vault = Credentials::new(
            PostgresStore::new(pool),
            KeyRing::from_test_config(Secret::new(format!("1;1:{}", "ab".repeat(32)))).unwrap(),
            DisabledValidator,
            std::time::Duration::from_secs(1),
        )
        .unwrap();
        let c = claim();
        let port = jobs.background_trial(&c, &vault);
        assert!(matches!(
            port.check_authorization(&c.snapshot.binding).await,
            Err(Reason::CheckNotConfigured)
        ));
        assert!(matches!(
            port.reserve_sample(&c.snapshot.binding, "Availability-1")
                .await,
            Err(Reason::CheckNotConfigured)
        ));
    }
}

fn fixture_allowed(source: Source) -> bool {
    #[cfg(feature = "postgres-integration")]
    {
        source == Source::ProtocolFixture
    }
    #[cfg(not(feature = "postgres-integration"))]
    {
        let _ = source;
        false
    }
}
fn source_allowed(source: Source) -> bool {
    source == Source::AuthorizedTrial || fixture_allowed(source)
}

#[cfg(test)]
mod runtime_tests;
