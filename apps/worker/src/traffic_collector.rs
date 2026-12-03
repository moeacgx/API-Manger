//! 只读固定 GET 单次采集组合。无 Cookie、HTTP 触发路由、定时任务或安装凭据读取。
pub mod durable;
use api_manger_traffic::{
    Id, Window,
    newapi::{self, ReadError, ReadResponse, StabilityRequest},
};
use api_manger_traffic_store::{AuthorityGuard, Error, Registration, TrustedPorts};
#[cfg(test)]
use api_manger_traffic_store::{ObservationStore, Receipt};
use sqlx::{PgConnection, PgPool, Row};
use std::{future::Future, io::Cursor, sync::Arc, time::Duration};
use tokio::sync::RwLock;
use zeroize::Zeroizing;

/// 专用服务身份，不能由 Cookie/Read grant 生成；仅服务端安装组合根构造。
pub struct ServiceSubject(Id);
impl ServiceSubject {
    pub fn new(id: Id) -> Self {
        Self(id)
    }
}
/// 仅允许读取一个精确登记的许可。revision 是安装许可版本，不复用用户 read 权限。
/// expected 中的 window 不被使用，实际窗口在本次启动时按桶冻结。
pub struct ReadOnlyGrant {
    pub service: Id,
    pub instance_id: i64,
    pub target: Id,
    pub revision: u64,
    pub expires_at: u64,
    pub expected: Registration,
}
/// 仅供安装方显式注入的专用读取凭据，不实现 Debug/Serialize/Clone。
/// 本模块无法验证远端账号能力，安装方必须先证明只读作用域；不可传管理写凭据。
pub struct DedicatedReadCredential {
    token: Zeroizing<String>,
    user_id: u64,
}
impl DedicatedReadCredential {
    pub fn new(token: String, user_id: u64) -> Result<Self, Error> {
        let token = Zeroizing::new(token);
        if user_id == 0
            || token.is_empty()
            || token.len() > 4096
            || !token.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(Error::Invalid);
        }
        Ok(Self { token, user_id })
    }
}
struct Policy {
    subject: ServiceSubject,
    grant: ReadOnlyGrant,
    origin: url::Url,
    credential: DedicatedReadCredential,
}
impl Policy {
    fn new(
        subject: ServiceSubject,
        grant: ReadOnlyGrant,
        origin: &str,
        credential: DedicatedReadCredential,
    ) -> Result<Self, Error> {
        let url = url::Url::parse(origin).map_err(|_| Error::Invalid)?;
        if url.scheme() != "https"
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
            || url.origin().ascii_serialization() != origin
        {
            return Err(Error::Invalid);
        }
        if subject.0 != grant.service
            || grant.instance_id <= 0
            || grant.revision == 0
            || !grant.expected.proof.permitted
        {
            return Err(Error::Unauthorized);
        }
        Ok(Self {
            subject,
            grant,
            origin: url,
            credential,
        })
    }
}
/// 可撤销的进程内私有安装配置。安装方撤销/替换必须使用同一实例，不得旁路替换引用。
#[derive(Clone)]
struct InstalledCollector {
    policy: Arc<RwLock<Option<Arc<Policy>>>>,
}
impl InstalledCollector {
    pub fn install(
        subject: ServiceSubject,
        grant: ReadOnlyGrant,
        origin: &str,
        credential: DedicatedReadCredential,
    ) -> Result<Self, Error> {
        Ok(Self {
            policy: Arc::new(RwLock::new(Some(Arc::new(Policy::new(
                subject, grant, origin, credential,
            )?)))),
        })
    }
    #[cfg(test)]
    pub async fn revoke(&self) {
        *self.policy.write().await = None;
    }
    /// 替换许可/凭据/端点必须推进安装许可版本；正在网络读取的旧任务提交前拒绝。
    #[cfg(test)]
    pub async fn replace(
        &self,
        subject: ServiceSubject,
        grant: ReadOnlyGrant,
        origin: &str,
        credential: DedicatedReadCredential,
    ) -> Result<(), Error> {
        let mut state = self.policy.write().await;
        let previous = state.as_ref().ok_or(Error::Disabled)?;
        if grant.revision <= previous.grant.revision
            || grant.expected.revision <= previous.grant.expected.revision
            || grant.expected.proof.key.binding_generation
                < previous.grant.expected.proof.key.binding_generation
            || grant.instance_id != previous.grant.instance_id
            || grant.target != previous.grant.target
            || grant.service != previous.grant.service
        {
            return Err(Error::Changed);
        }
        *state = Some(Arc::new(Policy::new(subject, grant, origin, credential)?));
        Ok(())
    }
}
trait Clock: Send + Sync {
    fn now(&self) -> u64;
}
struct SystemClock;
impl Clock for SystemClock {
    fn now(&self) -> u64 {
        chrono::Utc::now()
            .timestamp()
            .try_into()
            .unwrap_or(u64::MAX)
    }
}

/// 默认 None 即关闭，不获取连接。只有持有专用服务许可/私有端点装配的组合根可调用。
/// 普通 Cookie、实例 Read grant 和 target 选择器都不能调用或构造此任务。
#[cfg(test)]
async fn run_once(pool: PgPool, installed: Option<&InstalledCollector>) -> Result<Receipt, Error> {
    let installed = installed.ok_or(Error::Disabled)?;
    let transport = HttpsTransport::new()?;
    let attempt = Attempt::start(installed, transport, SystemClock).await?;
    let target = attempt.snapshot.grant.target.clone();
    ObservationStore::new(pool, Some(attempt))
        .collect(&(), &target)
        .await
}

struct Attempt<T, C> {
    installed: InstalledCollector,
    snapshot: Arc<Policy>,
    window: Window,
    transport: T,
    clock: C,
}
impl<T: Transport, C: Clock> Attempt<T, C> {
    async fn start(installed: &InstalledCollector, transport: T, clock: C) -> Result<Self, Error> {
        let snapshot = installed
            .policy
            .read()
            .await
            .clone()
            .ok_or(Error::Disabled)?;
        let now = clock.now();
        if now >= snapshot.grant.expires_at {
            return Err(Error::Unauthorized);
        }
        let seconds = snapshot.grant.expected.bucket_seconds;
        if seconds == 0 || seconds > 86400 {
            return Err(Error::Invalid);
        }
        let end = now / seconds * seconds;
        let start = end
            .checked_sub(seconds)
            .filter(|start| *start > 0)
            .ok_or(Error::Invalid)?;
        let attempt = Self {
            installed: installed.clone(),
            snapshot,
            window: Window { start, end },
            transport,
            clock,
        };
        attempt.expected().validate(now)?;
        Ok(attempt)
    }
    fn expected(&self) -> Registration {
        let mut expected = self.snapshot.grant.expected.clone();
        expected.window = self.window;
        expected.proof.expires_at = expected
            .proof
            .expires_at
            .min(self.snapshot.grant.expires_at);
        expected
    }
    fn verify(
        &self,
        instance: i64,
        target: &Id,
        current: Registration,
    ) -> Result<Registration, Error> {
        if instance != self.snapshot.grant.instance_id
            || target != &self.snapshot.grant.target
            || self.snapshot.subject.0 != self.snapshot.grant.service
        {
            return Err(Error::Unauthorized);
        }
        let expected = self.expected();
        if current != expected {
            return Err(Error::Changed);
        }
        current.validate(self.clock.now())?;
        Ok(current)
    }
}
impl<T: Transport, C: Clock> TrustedPorts for Attempt<T, C> {
    type Subject = ();
    type Body = Cursor<Vec<u8>>;
    fn now(&self) -> u64 {
        self.clock.now()
    }
    async fn lock_authority(&self) -> Result<AuthorityGuard, Error> {
        let guard = self.installed.policy.clone().read_owned().await;
        let current = guard.as_ref().ok_or(Error::Unauthorized)?;
        if !Arc::ptr_eq(current, &self.snapshot) {
            return Err(Error::Changed);
        }
        if self.clock.now() >= current.grant.expires_at {
            return Err(Error::Unauthorized);
        }
        Ok(AuthorityGuard::hold(guard))
    }
    async fn resolve(
        &self,
        conn: &mut PgConnection,
        _: &(),
        target: &Id,
    ) -> Result<Registration, Error> {
        if target != &self.snapshot.grant.target {
            return Err(Error::Unauthorized);
        }
        // 固定顺序：安装许可读锁→精确实例→不可变稳定键映射/当前登记→观察账本。
        // 此服务主体不借用浏览器会话或普通 Read grant。
        let instance = self.snapshot.grant.instance_id;
        let active: Option<i64> =
            sqlx::query_scalar("SELECT id FROM access_instances WHERE id=$1 AND enabled FOR SHARE")
                .bind(instance)
                .fetch_optional(&mut *conn)
                .await?;
        if active != Some(instance) {
            return Err(Error::Unauthorized);
        }
        let row=sqlx::query("SELECT t.ledger_instance_id,t.channel_id,t.group_code,t.requested_model,t.upstream_model,t.binding_generation,t.source_ref,t.registration_revision,t.bucket_level,t.bucket_seconds,t.max_age_seconds FROM traffic_history_targets t JOIN access_instance_targets a ON a.stable_key=t.target_key AND a.instance_id=t.instance_id WHERE t.target_key=$1 AND t.instance_id=$2 AND t.enabled FOR SHARE OF t,a")
            .bind(target.as_str()).bind(instance).fetch_optional(&mut *conn).await?.ok_or(Error::Unauthorized)?;
        let string = |name| -> Result<Id, Error> {
            Id::new(row.try_get::<String, _>(name)?).map_err(|_| Error::Invalid)
        };
        let number = |name| -> Result<u64, Error> {
            u64::try_from(row.try_get::<i64, _>(name)?).map_err(|_| Error::Invalid)
        };
        let current = Registration {
            proof: api_manger_traffic::BindingProof {
                key: api_manger_traffic::ModelKey {
                    instance: string("ledger_instance_id")?,
                    channel_id: number("channel_id")?,
                    group_code: string("group_code")?,
                    requested_model: string("requested_model")?,
                    upstream_model: string("upstream_model")?,
                    binding_generation: number("binding_generation")?,
                },
                source: string("source_ref")?,
                permitted: true,
                expires_at: self.expected().proof.expires_at,
            },
            revision: number("registration_revision")?,
            window: self.window,
            bucket_level: row.try_get("bucket_level")?,
            bucket_seconds: number("bucket_seconds")?,
            max_age_seconds: number("max_age_seconds")?,
        };
        self.verify(instance, target, current)
    }
    async fn fetch(
        &self,
        registration: &Registration,
        request: &StabilityRequest,
    ) -> Result<ReadResponse<Self::Body>, Error> {
        self.verify(
            self.snapshot.grant.instance_id,
            &self.snapshot.grant.target,
            registration.clone(),
        )?;
        // 已开始的远端读取不能撤回；发送前再拒绝已知撤权，网络后仍须提交栅栏。
        drop(self.lock_authority().await?);
        // 传输返回已完整读取且有界的内存正文，后续同步解码不会阻塞网络。
        tokio::time::timeout(
            Duration::from_secs(newapi::REQUEST_TIMEOUT_SECONDS),
            self.transport.get(&self.snapshot, request),
        )
        .await
        .map_err(|_| Error::Protocol(ReadError::Timeout))?
    }
}
trait Transport: Send + Sync {
    fn get(
        &self,
        policy: &Policy,
        request: &StabilityRequest,
    ) -> impl Future<Output = Result<ReadResponse<Cursor<Vec<u8>>>, Error>> + Send;
}
struct HttpsTransport {
    client: reqwest::Client,
}
impl HttpsTransport {
    fn new() -> Result<Self, Error> {
        let client = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(10))
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .build()
            .map_err(|_| Error::Unavailable)?;
        Ok(Self { client })
    }
}
fn response_status(status: u16) -> Result<(), Error> {
    match status {
        200 => Ok(()),
        401 => Err(Error::Protocol(ReadError::Unauthorized)),
        403 => Err(Error::Protocol(ReadError::Forbidden)),
        300..=399 => Err(Error::Protocol(ReadError::RedirectRejected)),
        s => Err(Error::Protocol(ReadError::HttpStatus(s))),
    }
}
fn append(body: &mut Vec<u8>, chunk: &[u8]) -> Result<(), Error> {
    if body.len().saturating_add(chunk.len()) > newapi::MAX_RESPONSE_BYTES {
        return Err(Error::Protocol(ReadError::TooLarge));
    }
    body.extend_from_slice(chunk);
    Ok(())
}
impl Transport for HttpsTransport {
    async fn get(
        &self,
        policy: &Policy,
        request: &StabilityRequest,
    ) -> Result<ReadResponse<Cursor<Vec<u8>>>, Error> {
        let url = policy
            .origin
            .join(&request.relative_target())
            .map_err(|_| Error::Invalid)?;
        if url.origin() != policy.origin.origin() || request.method() != "GET" {
            return Err(Error::Invalid);
        }
        let bearer = Zeroizing::new(format!("Bearer {}", policy.credential.token.as_str()));
        let mut authorization =
            reqwest::header::HeaderValue::from_str(&bearer).map_err(|_| Error::Invalid)?;
        authorization.set_sensitive(true);
        let mut response = self
            .client
            .get(url)
            .header(reqwest::header::AUTHORIZATION, authorization)
            .header("New-Api-User", policy.credential.user_id)
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(|error| {
                Error::Protocol(if error.is_timeout() {
                    ReadError::Timeout
                } else {
                    ReadError::Transport
                })
            })?;
        response_status(response.status().as_u16())?;
        if response
            .headers()
            .get(reqwest::header::CONTENT_ENCODING)
            .is_some_and(|v| v != "identity")
        {
            return Err(Error::Protocol(ReadError::Malformed));
        }
        let length = response.content_length();
        if length.is_some_and(|n| n > newapi::MAX_RESPONSE_BYTES as u64) {
            return Err(Error::Protocol(ReadError::TooLarge));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| {
            Error::Protocol(if error.is_timeout() {
                ReadError::Timeout
            } else {
                ReadError::Transport
            })
        })? {
            append(&mut body, &chunk)?;
        }
        Ok(ReadResponse {
            status: 200,
            decoded_length: length,
            body: Cursor::new(body),
        })
    }
}

#[cfg(test)]
mod tests;
