//! 固定 New API 管理 PAT 的只读核验器；配置只能由受信服务端装配。
use api_manger_access::{
    Secret,
    credentials::{
        Purpose, Scope, Validator, Verdict, Verification,
        installation::{PatAuthority, PatPermit, PostgresPatAuthority},
    },
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    future::Future,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    time::Duration,
};
use url::Url;

const MAX_RESPONSE: usize = 16 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const SESSION_TIMEOUT: Duration = Duration::from_secs(8);
const TOKEN_PATH_PREFIX: &str = "/api/token/";

pub(crate) fn is_native_pat(candidate: &str) -> bool {
    if !matches!(candidate.len(), 28 | 32) {
        return false;
    }
    let Ok(decoded) = STANDARD.decode(candidate).map(zeroize::Zeroizing::new) else {
        return false;
    };
    (21..=24).contains(&decoded.len())
        && zeroize::Zeroizing::new(STANDARD.encode(decoded.as_slice())).as_str() == candidate
}

type IoFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, WireFailure>> + Send + 'a>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WireFailure {
    Destination,
    Timeout,
    Network,
    TooLarge,
    Redirect,
    Http(u16),
    Invalid,
    Expired,
}
struct WireResponse {
    peer: SocketAddr,
    body: Vec<u8>,
}
trait Network: Send + Sync {
    fn resolve<'a>(&'a self, host: &'a str) -> IoFuture<'a, Vec<SocketAddr>>;
    fn get<'a>(
        &'a self,
        url: &'a Url,
        addresses: &'a [SocketAddr],
        bearer: &'a Secret,
    ) -> IoFuture<'a, WireResponse>;
}

trait Clock: Send + Sync {
    fn unix_time(&self) -> i64;
}
struct SystemClock;
impl Clock for SystemClock {
    fn unix_time(&self) -> i64 {
        chrono::Utc::now().timestamp()
    }
}

struct Https;
impl Network for Https {
    fn resolve<'a>(&'a self, host: &'a str) -> IoFuture<'a, Vec<SocketAddr>> {
        Box::pin(async move {
            let resolved = tokio::net::lookup_host((host, 443))
                .await
                .map_err(|_| WireFailure::Network)?;
            let mut addresses = Vec::new();
            for address in resolved {
                if addresses.len() == 16 {
                    return Err(WireFailure::Destination);
                }
                if !crate::fetch::public_address(address.ip()) {
                    return Err(WireFailure::Destination);
                }
                addresses.push(address);
            }
            if addresses.is_empty() {
                return Err(WireFailure::Destination);
            }
            Ok(addresses)
        })
    }
    fn get<'a>(
        &'a self,
        url: &'a Url,
        addresses: &'a [SocketAddr],
        bearer: &'a Secret,
    ) -> IoFuture<'a, WireResponse> {
        Box::pin(async move {
            let client = reqwest::Client::builder()
                .https_only(true)
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(3))
                .timeout(REQUEST_TIMEOUT)
                .pool_max_idle_per_host(0)
                .referer(false)
                .resolve_to_addrs(url.host_str().ok_or(WireFailure::Destination)?, addresses)
                .build()
                .map_err(|_| WireFailure::Network)?;
            let mut response = client
                .get(url.clone())
                .bearer_auth(bearer.as_str())
                .header("Accept", "application/json")
                .header("Accept-Encoding", "identity")
                .send()
                .await
                .map_err(|error| {
                    if error.is_timeout() {
                        WireFailure::Timeout
                    } else {
                        WireFailure::Network
                    }
                })?;
            let peer = response.remote_addr().ok_or(WireFailure::Destination)?;
            if !addresses.contains(&peer) || !crate::fetch::public_address(peer.ip()) {
                return Err(WireFailure::Destination);
            }
            let status = response.status().as_u16();
            if (300..400).contains(&status) {
                return Err(WireFailure::Redirect);
            }
            if status != 200 {
                return Err(WireFailure::Http(status));
            }
            if response.headers().contains_key("content-encoding") {
                return Err(WireFailure::Invalid);
            }
            if response
                .content_length()
                .is_some_and(|n| n > MAX_RESPONSE as u64)
            {
                return Err(WireFailure::TooLarge);
            }
            if !response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| {
                    v.split(';')
                        .next()
                        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
                })
            {
                return Err(WireFailure::Invalid);
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|error| {
                if error.is_timeout() {
                    WireFailure::Timeout
                } else {
                    WireFailure::Network
                }
            })? {
                if chunk.len() > MAX_RESPONSE.saturating_sub(body.len()) {
                    return Err(WireFailure::TooLarge);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(WireResponse { peer, body })
        })
    }
}

/// 此值不可反序列化。只能从部署侧安装登记构造，浏览器输入不得进入构造链。
pub struct UpstreamAdminPatValidator {
    enabled: bool,
    permission_explicit: bool,
    permission_expires_unix: Option<i64>,
    config_version: String,
    scope: Scope,
    expected_user_id: i64,
    proof_token_id: i64,
    origin: Url,
    network: std::sync::Arc<dyn Network>,
    clock: std::sync::Arc<dyn Clock>,
    installation: Option<std::sync::Arc<dyn PermitGuard>>,
}
impl UpstreamAdminPatValidator {
    /// 部署代码必须传入固定官网 origin、当前许可登记和非秘密 token ID。
    /// 未明确启用、许可未核实或版本缺失时构造器失败关闭。
    #[allow(clippy::too_many_arguments)]
    pub fn from_trusted_install(
        scope: Scope,
        expected_user_id: i64,
        proof_token_id: i64,
        origin: &str,
        config_version: &str,
        enabled: bool,
        explicit_permission: bool,
        permission_expires_unix: Option<i64>,
    ) -> Result<Self, Verdict> {
        Self::build(
            scope,
            expected_user_id,
            proof_token_id,
            origin,
            config_version,
            enabled,
            explicit_permission,
            permission_expires_unix,
            Https,
        )
    }
}
impl UpstreamAdminPatValidator {
    #[allow(clippy::too_many_arguments)]
    fn build(
        scope: Scope,
        expected_user_id: i64,
        proof_token_id: i64,
        origin: &str,
        config_version: &str,
        enabled: bool,
        explicit_permission: bool,
        permission_expires_unix: Option<i64>,
        network: impl Network + 'static,
    ) -> Result<Self, Verdict> {
        Self::build_with_clock(
            scope,
            expected_user_id,
            proof_token_id,
            origin,
            config_version,
            enabled,
            explicit_permission,
            permission_expires_unix,
            std::sync::Arc::new(network),
            std::sync::Arc::new(SystemClock),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn build_with_clock(
        scope: Scope,
        expected_user_id: i64,
        proof_token_id: i64,
        origin: &str,
        config_version: &str,
        enabled: bool,
        explicit_permission: bool,
        permission_expires_unix: Option<i64>,
        network: std::sync::Arc<dyn Network>,
        clock: std::sync::Arc<dyn Clock>,
    ) -> Result<Self, Verdict> {
        let url = Url::parse(origin).map_err(|_| Verdict::Unproven)?;
        let host = url.host_str().ok_or(Verdict::Unproven)?;
        if scope.instance_id <= 0
            || scope.upstream_target_id.is_none_or(|id| id <= 0)
            || expected_user_id <= 0
            || proof_token_id <= 0
            || config_version.is_empty()
            || config_version.len() > 128
            || origin.len() > 300
            || url.scheme() != "https"
            || url.port_or_known_default() != Some(443)
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || host.ends_with('.')
            || !host.contains('.')
            || host.parse::<IpAddr>().is_ok()
            || host.starts_with('[')
            || host == "localhost"
            || [
                ".localhost",
                ".local",
                ".internal",
                ".invalid",
                ".test",
                ".example",
                ".onion",
            ]
            .iter()
            .any(|suffix| host.ends_with(suffix))
            || !enabled
            || !explicit_permission
        {
            return Err(Verdict::Unproven);
        }
        Ok(Self {
            enabled,
            permission_explicit: explicit_permission,
            permission_expires_unix,
            config_version: config_version.to_owned(),
            scope,
            expected_user_id,
            proof_token_id,
            origin: url,
            network,
            clock,
            installation: None,
        })
    }
    fn active(&self) -> bool {
        self.enabled
            && self.permission_explicit
            && self
                .permission_expires_unix
                .is_none_or(|expires| expires > self.clock.unix_time())
            && !self.config_version.is_empty()
    }
    async fn permission_current(&self) -> bool {
        self.active()
            && match &self.installation {
                Some(guard) => guard.check().await,
                None => true,
            }
    }
    async fn validate_inner(&self, scope: Scope, purpose: Purpose, candidate: &Secret) -> Verdict {
        if !self.permission_current().await
            || purpose != Purpose::UpstreamAdmin
            || scope != self.scope
        {
            return Verdict::Unproven;
        }
        if !is_native_pat(candidate.as_str()) {
            return Verdict::Rejected;
        }
        let path = format!("{TOKEN_PATH_PREFIX}{}", self.proof_token_id);
        let mut url = self.origin.clone();
        url.set_path(&path);
        if url.path() != path || url.origin() != self.origin.origin() {
            return Verdict::Unproven;
        }
        let result = tokio::time::timeout(SESSION_TIMEOUT, async {
            let host = self.origin.host_str().ok_or(WireFailure::Destination)?;
            let addresses = self.network.resolve(host).await?;
            if addresses.is_empty()
                || addresses.len() > 16
                || addresses
                    .iter()
                    .any(|a| !crate::fetch::public_address(a.ip()))
            {
                return Err(WireFailure::Destination);
            }
            if !self.permission_current().await {
                return Err(WireFailure::Expired);
            }
            let response = self.network.get(&url, &addresses, candidate).await;
            if !self.permission_current().await {
                return Err(WireFailure::Expired);
            }
            let response = response?;
            if !addresses.contains(&response.peer)
                || !crate::fetch::public_address(response.peer.ip())
            {
                return Err(WireFailure::Destination);
            }
            Ok(response)
        })
        .await;
        let response = match result {
            Err(_) => return Verdict::Unproven,
            Ok(Err(WireFailure::Http(401 | 403))) => return Verdict::Rejected,
            Ok(Err(_)) => return Verdict::Unproven,
            Ok(Ok(response)) => response,
        };
        #[derive(serde::Deserialize)]
        struct ProofResponse {
            success: bool,
            data: Option<ProofData>,
        }
        #[derive(serde::Deserialize)]
        struct ProofData {
            id: i64,
            user_id: i64,
        }
        let Ok(proof) = serde_json::from_slice::<ProofResponse>(&response.body) else {
            return Verdict::Unproven;
        };
        if !proof.success {
            return Verdict::Rejected;
        }
        let Some(data) = proof.data else {
            return Verdict::Unproven;
        };
        if data.id <= 0 || data.user_id <= 0 {
            return Verdict::Rejected;
        }
        if data.id == self.proof_token_id && data.user_id == self.expected_user_id {
            if self.permission_current().await {
                Verdict::Approved
            } else {
                Verdict::Unproven
            }
        } else {
            Verdict::Rejected
        }
    }
}
impl Validator for UpstreamAdminPatValidator {
    async fn validate(&self, scope: Scope, purpose: Purpose, candidate: &Secret) -> Verdict {
        tokio::time::timeout(
            SESSION_TIMEOUT,
            self.validate_inner(scope, purpose, candidate),
        )
        .await
        .unwrap_or(Verdict::Unproven)
    }
}

trait PermitGuard: Send + Sync {
    fn check(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>>;
}
struct DurableGuard<A: PatAuthority> {
    authority: A,
    permit: PatPermit,
}
impl<A: PatAuthority> PermitGuard for DurableGuard<A> {
    fn check(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async { self.authority.revalidate(&self.permit).await.is_ok() })
    }
}

/// 多目标持久安装许可入口；不接受浏览器 URL 或许可声明，也不缓存许可。
pub struct InstalledPatValidator<A: PatAuthority = PostgresPatAuthority> {
    authority: A,
    network: std::sync::Arc<dyn Network>,
}
impl InstalledPatValidator<PostgresPatAuthority> {
    pub fn new(authority: PostgresPatAuthority) -> Self {
        Self {
            authority,
            network: std::sync::Arc::new(Https),
        }
    }
}
impl<A: PatAuthority> InstalledPatValidator<A> {
    async fn verify_installation(
        &self,
        scope: Scope,
        purpose: Purpose,
        candidate: &Secret,
    ) -> Verification {
        let denied = || Verification {
            verdict: Verdict::Unproven,
            permit: None,
        };
        if purpose != Purpose::UpstreamAdmin {
            return denied();
        }
        // 在 DNS 前读取固定安装身份；此读取无事务锁，不向外发送候选。
        let Ok(permit) = self.authority.current(scope).await else {
            return denied();
        };
        if permit.scope() != scope {
            return denied();
        }
        let Ok(mut verifier) = UpstreamAdminPatValidator::build_with_clock(
            scope,
            permit.expected_user_id(),
            permit.proof_token_id(),
            permit.origin(),
            permit.config_revision(),
            true,
            true,
            Some(permit.expires_unix()),
            self.network.clone(),
            std::sync::Arc::new(SystemClock),
        ) else {
            return denied();
        };
        verifier.installation = Some(std::sync::Arc::new(DurableGuard {
            authority: self.authority.clone(),
            permit: permit.clone(),
        }));
        let verdict = verifier.validate_inner(scope, purpose, candidate).await;
        let stamp = if matches!(verdict, Verdict::Approved) {
            Some(permit)
        } else {
            None
        };
        Verification {
            verdict,
            permit: stamp,
        }
    }
}
impl<A: PatAuthority> Validator for InstalledPatValidator<A> {
    async fn validate(&self, scope: Scope, purpose: Purpose, candidate: &Secret) -> Verdict {
        self.verify(scope, purpose, candidate).await.verdict
    }
    async fn verify(&self, scope: Scope, purpose: Purpose, candidate: &Secret) -> Verification {
        tokio::time::timeout(
            SESSION_TIMEOUT,
            self.verify_installation(scope, purpose, candidate),
        )
        .await
        .unwrap_or(Verification {
            verdict: Verdict::Unproven,
            permit: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicI64, AtomicUsize, Ordering},
    };
    struct ManualClock(AtomicI64);
    impl ManualClock {
        fn set(&self, timestamp: i64) {
            self.0.store(timestamp, Ordering::SeqCst);
        }
    }
    impl Clock for ManualClock {
        fn unix_time(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct GatedNetwork {
        dns_gate: tokio::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
        response_gate: tokio::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
        dns_started: tokio::sync::Notify,
        response_started: tokio::sync::Notify,
        requests: AtomicUsize,
    }
    impl Network for GatedNetwork {
        fn resolve<'a>(&'a self, _host: &'a str) -> IoFuture<'a, Vec<SocketAddr>> {
            Box::pin(async move {
                self.dns_started.notify_one();
                if let Some(gate) = self.dns_gate.lock().await.take() {
                    gate.await.map_err(|_| WireFailure::Network)?;
                }
                Ok(vec!["93.184.216.34:443".parse().unwrap()])
            })
        }
        fn get<'a>(
            &'a self,
            _url: &'a Url,
            _addresses: &'a [SocketAddr],
            _bearer: &'a Secret,
        ) -> IoFuture<'a, WireResponse> {
            Box::pin(async move {
                self.requests.fetch_add(1, Ordering::SeqCst);
                self.response_started.notify_one();
                if let Some(gate) = self.response_gate.lock().await.take() {
                    gate.await.map_err(|_| WireFailure::Network)?;
                }
                Ok(WireResponse {
                    peer: "93.184.216.34:443".parse().unwrap(),
                    body: br#"{"success":true,"data":{"id":9,"user_id":42}}"#.to_vec(),
                })
            })
        }
    }

    struct Fixture {
        status: u16,
        body: Vec<u8>,
        redirect: bool,
        calls: Arc<AtomicUsize>,
        dns_calls: Arc<AtomicUsize>,
    }
    impl Network for Fixture {
        fn resolve<'a>(&'a self, _host: &'a str) -> IoFuture<'a, Vec<SocketAddr>> {
            self.dns_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(vec!["93.184.216.34:443".parse().unwrap()]) })
        }
        fn get<'a>(
            &'a self,
            _url: &'a Url,
            _addresses: &'a [SocketAddr],
            _bearer: &'a Secret,
        ) -> IoFuture<'a, WireResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if self.redirect {
                    return Err(WireFailure::Redirect);
                }
                if self.body.len() > MAX_RESPONSE {
                    return Err(WireFailure::TooLarge);
                }
                if self.status != 200 {
                    return Err(WireFailure::Http(self.status));
                }
                Ok(WireResponse {
                    peer: "93.184.216.34:443".parse().unwrap(),
                    body: self.body.clone(),
                })
            })
        }
    }
    fn validator(
        body: &str,
        status: u16,
    ) -> (
        UpstreamAdminPatValidator,
        Arc<AtomicUsize>,
        Arc<AtomicUsize>,
    ) {
        let calls = Arc::new(AtomicUsize::new(0));
        let dns_calls = Arc::new(AtomicUsize::new(0));
        let fixture = Fixture {
            status,
            body: body.as_bytes().to_vec(),
            redirect: false,
            calls: calls.clone(),
            dns_calls: dns_calls.clone(),
        };
        let scope = Scope {
            instance_id: 7,
            upstream_target_id: Some(11),
        };
        let v = UpstreamAdminPatValidator::build(
            scope,
            42,
            9,
            "https://newapi.org/",
            "installed-v1",
            true,
            true,
            None,
            fixture,
        )
        .unwrap();
        (v, calls, dns_calls)
    }
    #[tokio::test]
    async fn accepts_only_exact_positive_ids_and_discards_other_fields() {
        let (v, calls, _) = validator(
            r#"{"success":true,"data":{"id":9,"user_id":42,"key":"never-retained","name":"masked"}}"#,
            200,
        );
        let verdict = v
            .validate(
                v.scope,
                Purpose::UpstreamAdmin,
                &Secret::new("AAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
            )
            .await;
        assert!(matches!(verdict, Verdict::Approved));
        assert!(!format!("{verdict:?}").contains("AAAAAAAAAAAAAAAAAAAAAAAAAAAA"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
    #[tokio::test]
    async fn native_pat_accepts_all_four_official_random_byte_lengths() {
        let (v, _, _) = validator(r#"{"success":true,"data":{"id":9,"user_id":42}}"#, 200);
        let canonical_candidates = [
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ];
        for candidate in canonical_candidates {
            assert!(matches!(
                v.validate(
                    v.scope,
                    Purpose::UpstreamAdmin,
                    &Secret::new(candidate.into())
                )
                .await,
                Verdict::Approved
            ));
        }
    }

    #[tokio::test]
    async fn non_native_credentials_are_rejected_before_dns_or_http() {
        let (v, requests, dns) = validator(r#"{"success":true,"data":{"id":9,"user_id":42}}"#, 200);
        for candidate in [
            "not-a-token",
            "sk-example",
            "segment.one.two",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        ] {
            assert!(matches!(
                v.validate(
                    v.scope,
                    Purpose::UpstreamAdmin,
                    &Secret::new(candidate.into())
                )
                .await,
                Verdict::Rejected
            ));
        }
        assert_eq!(dns.load(Ordering::SeqCst), 0);
        assert_eq!(requests.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn wrong_scope_purpose_account_and_token_fail_closed() {
        let (v, _, _) = validator(r#"{"success":true,"data":{"id":9,"user_id":42}}"#, 200);
        let secret = Secret::new("AAAAAAAAAAAAAAAAAAAAAAAAAAAA".into());
        assert!(matches!(
            v.validate(
                Scope {
                    instance_id: 8,
                    upstream_target_id: Some(11)
                },
                Purpose::UpstreamAdmin,
                &secret
            )
            .await,
            Verdict::Unproven
        ));
        assert!(matches!(
            v.validate(v.scope, Purpose::ModelTest, &secret).await,
            Verdict::Unproven
        ));
        assert!(matches!(
            v.validate(
                Scope {
                    instance_id: 7,
                    upstream_target_id: Some(12)
                },
                Purpose::UpstreamAdmin,
                &secret
            )
            .await,
            Verdict::Unproven
        ));
        let (wrong_user, _, _) = validator(r#"{"success":true,"data":{"id":9,"user_id":41}}"#, 200);
        assert!(matches!(
            wrong_user
                .validate(wrong_user.scope, Purpose::UpstreamAdmin, &secret)
                .await,
            Verdict::Rejected
        ));
        let (wrong_id, _, _) = validator(r#"{"success":true,"data":{"id":8,"user_id":42}}"#, 200);
        assert!(matches!(
            wrong_id
                .validate(wrong_id.scope, Purpose::UpstreamAdmin, &secret)
                .await,
            Verdict::Rejected
        ));
    }
    #[tokio::test]
    async fn expiry_at_deadline_after_dns_prevents_bearer_request() {
        let (release_dns, dns_gate) = tokio::sync::oneshot::channel();
        let network = Arc::new(GatedNetwork {
            dns_gate: tokio::sync::Mutex::new(Some(dns_gate)),
            response_gate: tokio::sync::Mutex::new(None),
            dns_started: tokio::sync::Notify::new(),
            response_started: tokio::sync::Notify::new(),
            requests: AtomicUsize::new(0),
        });
        let clock = Arc::new(ManualClock(AtomicI64::new(99)));
        let validator = Arc::new(
            UpstreamAdminPatValidator::build_with_clock(
                Scope {
                    instance_id: 7,
                    upstream_target_id: Some(11),
                },
                42,
                9,
                "https://newapi.org/",
                "v1",
                true,
                true,
                Some(100),
                network.clone(),
                clock.clone(),
            )
            .unwrap(),
        );
        let entered_dns = network.dns_started.notified();
        let task = tokio::spawn(async move {
            validator
                .validate(
                    Scope {
                        instance_id: 7,
                        upstream_target_id: Some(11),
                    },
                    Purpose::UpstreamAdmin,
                    &Secret::new("AAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
                )
                .await
        });
        entered_dns.await;
        clock.set(100);
        release_dns.send(()).unwrap();
        assert!(matches!(task.await.unwrap(), Verdict::Unproven));
        assert_eq!(network.requests.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn expiry_at_deadline_after_response_prevents_approval() {
        let (release_response, response_gate) = tokio::sync::oneshot::channel();
        let network = Arc::new(GatedNetwork {
            dns_gate: tokio::sync::Mutex::new(None),
            response_gate: tokio::sync::Mutex::new(Some(response_gate)),
            dns_started: tokio::sync::Notify::new(),
            response_started: tokio::sync::Notify::new(),
            requests: AtomicUsize::new(0),
        });
        let clock = Arc::new(ManualClock(AtomicI64::new(99)));
        let validator = Arc::new(
            UpstreamAdminPatValidator::build_with_clock(
                Scope {
                    instance_id: 7,
                    upstream_target_id: Some(11),
                },
                42,
                9,
                "https://newapi.org/",
                "v1",
                true,
                true,
                Some(100),
                network.clone(),
                clock.clone(),
            )
            .unwrap(),
        );
        let response_started = network.response_started.notified();
        let task = tokio::spawn(async move {
            validator
                .validate(
                    Scope {
                        instance_id: 7,
                        upstream_target_id: Some(11),
                    },
                    Purpose::UpstreamAdmin,
                    &Secret::new("AAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
                )
                .await
        });
        response_started.await;
        clock.set(100);
        release_response.send(()).unwrap();
        assert!(matches!(task.await.unwrap(), Verdict::Unproven));
        assert_eq!(network.requests.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn failed_success_redirect_large_and_http_errors_never_retry() {
        let secret = Secret::new("AAAAAAAAAAAAAAAAAAAAAAAAAAAA".into());
        let (v, calls, _) = validator(r#"{"success":false,"data":{"id":9,"user_id":42}}"#, 200);
        assert!(matches!(
            v.validate(v.scope, Purpose::UpstreamAdmin, &secret).await,
            Verdict::Rejected
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let (unauthorized, calls, _) = validator("{}", 401);
        assert!(matches!(
            unauthorized
                .validate(unauthorized.scope, Purpose::UpstreamAdmin, &secret)
                .await,
            Verdict::Rejected
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for status in [429, 500] {
            let (limited, calls, _) = validator("{}", status);
            assert!(matches!(
                limited
                    .validate(limited.scope, Purpose::UpstreamAdmin, &secret)
                    .await,
                Verdict::Unproven
            ));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let fixture = Fixture {
            status: 302,
            body: vec![],
            redirect: true,
            calls: calls.clone(),
            dns_calls: Arc::new(AtomicUsize::new(0)),
        };
        let v = UpstreamAdminPatValidator::build(
            Scope {
                instance_id: 7,
                upstream_target_id: Some(11),
            },
            42,
            9,
            "https://newapi.org/",
            "v1",
            true,
            true,
            None,
            fixture,
        )
        .unwrap();
        assert!(matches!(
            v.validate(v.scope, Purpose::UpstreamAdmin, &secret).await,
            Verdict::Unproven
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let (large, _, _) = validator("x", 200);
        let mut response =
            serde_json::json!({"success": true, "data": {"id": 9, "user_id": 42}}).to_string();
        response.push_str(&" ".repeat(MAX_RESPONSE));
        let calls = Arc::new(AtomicUsize::new(0));
        let fixture = Fixture {
            status: 200,
            body: response.into_bytes(),
            redirect: false,
            calls: calls.clone(),
            dns_calls: Arc::new(AtomicUsize::new(0)),
        };
        let v = UpstreamAdminPatValidator::build(
            large.scope,
            42,
            9,
            "https://newapi.org/",
            "v1",
            true,
            true,
            None,
            fixture,
        )
        .unwrap();
        assert!(matches!(
            v.validate(v.scope, Purpose::UpstreamAdmin, &secret).await,
            Verdict::Unproven
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
    #[test]
    fn unconfigured_registration_is_rejected_locally() {
        assert!(
            UpstreamAdminPatValidator::from_trusted_install(
                Scope {
                    instance_id: 1,
                    upstream_target_id: Some(1)
                },
                2,
                3,
                "https://newapi.org/",
                "v1",
                false,
                false,
                None
            )
            .is_err()
        );
        assert!(
            UpstreamAdminPatValidator::from_trusted_install(
                Scope {
                    instance_id: 1,
                    upstream_target_id: Some(1)
                },
                2,
                3,
                "https://127.0.0.1/",
                "v1",
                true,
                true,
                None
            )
            .is_err()
        );
        assert!(
            UpstreamAdminPatValidator::from_trusted_install(
                Scope {
                    instance_id: 1,
                    upstream_target_id: Some(1)
                },
                2,
                3,
                "https://[::1]/",
                "v1",
                true,
                true,
                None
            )
            .is_err()
        );
    }
    #[derive(Clone)]
    struct AbsentAuthority;
    impl PatAuthority for AbsentAuthority {
        async fn current(
            &self,
            _: Scope,
        ) -> Result<PatPermit, api_manger_access::credentials::Reason> {
            Err(api_manger_access::credentials::Reason::Unproven)
        }
    }
    #[tokio::test]
    async fn missing_installation_and_other_purpose_never_reach_dns() {
        let calls = Arc::new(AtomicUsize::new(0));
        let dns_calls = Arc::new(AtomicUsize::new(0));
        let validator = InstalledPatValidator {
            authority: AbsentAuthority,
            network: Arc::new(Fixture {
                status: 200,
                body: br#"{"success":true,"data":{"id":9,"user_id":42}}"#.to_vec(),
                redirect: false,
                calls: calls.clone(),
                dns_calls: dns_calls.clone(),
            }),
        };
        for scope in [
            Scope {
                instance_id: 1,
                upstream_target_id: Some(2),
            },
            Scope {
                instance_id: 3,
                upstream_target_id: Some(2),
            },
        ] {
            for purpose in [
                Purpose::UpstreamAdmin,
                Purpose::ModelTest,
                Purpose::DownstreamAdmin,
            ] {
                let proof = validator
                    .verify(
                        scope,
                        purpose,
                        &Secret::new("AAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
                    )
                    .await;
                assert!(matches!(proof.verdict, Verdict::Unproven));
                assert!(proof.permit.is_none());
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(dns_calls.load(Ordering::SeqCst), 0);
    }
    struct RevocationGuard(Arc<std::sync::atomic::AtomicBool>);
    impl PermitGuard for RevocationGuard {
        fn check(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
            Box::pin(async { self.0.load(Ordering::SeqCst) })
        }
    }
    #[tokio::test]
    async fn revocation_at_dns_and_response_gates_fails_closed() {
        for during_dns in [true, false] {
            let (release, gate) = tokio::sync::oneshot::channel();
            let (dns_gate, response_gate) = if during_dns {
                (Some(gate), None)
            } else {
                (None, Some(gate))
            };
            let network = Arc::new(GatedNetwork {
                dns_gate: tokio::sync::Mutex::new(dns_gate),
                response_gate: tokio::sync::Mutex::new(response_gate),
                dns_started: tokio::sync::Notify::new(),
                response_started: tokio::sync::Notify::new(),
                requests: AtomicUsize::new(0),
            });
            let mut validator = UpstreamAdminPatValidator::build_with_clock(
                Scope {
                    instance_id: 7,
                    upstream_target_id: Some(11),
                },
                42,
                9,
                "https://pat.fixture.net/",
                "v1",
                true,
                true,
                Some(100),
                network.clone(),
                Arc::new(ManualClock(AtomicI64::new(99))),
            )
            .unwrap();
            let active = Arc::new(std::sync::atomic::AtomicBool::new(true));
            validator.installation = Some(Arc::new(RevocationGuard(active.clone())));
            let task = tokio::spawn(async move {
                validator
                    .validate(
                        validator.scope,
                        Purpose::UpstreamAdmin,
                        &Secret::new("AAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
                    )
                    .await
            });
            if during_dns {
                network.dns_started.notified().await;
            } else {
                network.response_started.notified().await;
            }
            active.store(false, Ordering::SeqCst);
            release.send(()).unwrap();
            assert!(matches!(task.await.unwrap(), Verdict::Unproven));
            assert_eq!(
                network.requests.load(Ordering::SeqCst),
                if during_dns { 0 } else { 1 }
            );
        }
    }
}

#[cfg(all(test, feature = "postgres-integration"))]
#[path = "upstream_admin_pg_tests.rs"]
mod pg_tests;
