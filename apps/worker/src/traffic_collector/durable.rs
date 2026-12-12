//! HTTP外可信安装边界。无Cookie、普通Read降级或生产凭据配置；默认拒绝。
use super::*;
use api_manger_traffic_store::{ObservationStore, Receipt};
use serde_json::{Value, json};
pub const MAX_TARGETS: usize = 32;

/// 只含精确不透明引用，绝不包含机密；没有反序列化入口。
pub struct CredentialRequest {
    service: Id,
    target: Id,
    reference: Id,
    version: u64,
    origin: String,
    authority_version: u64,
    instance_id: i64,
    scope: Value,
}
impl CredentialRequest {
    pub fn service(&self) -> &str {
        self.service.as_str()
    }
    pub fn target(&self) -> &str {
        self.target.as_str()
    }
    pub fn reference(&self) -> &str {
        self.reference.as_str()
    }
    pub fn version(&self) -> u64 {
        self.version
    }
    pub fn origin(&self) -> &str {
        &self.origin
    }
    pub fn instance_id(&self) -> i64 {
        self.instance_id
    }
    pub fn scope(&self) -> &Value {
        &self.scope
    }
    pub fn authority_version(&self) -> u64 {
        self.authority_version
    }
}
pub trait CredentialProvider: Send + Sync {
    /// 安装方必须核对全部字段，提供独立且已验证只读作用域的凭据，不能查一般管理账户。
    fn read(
        &self,
        request: &CredentialRequest,
    ) -> impl Future<Output = Result<DedicatedReadCredential, Error>> + Send;
}
pub struct DenyCredentials;
impl CredentialProvider for DenyCredentials {
    async fn read(&self, _: &CredentialRequest) -> Result<DedicatedReadCredential, Error> {
        Err(Error::Disabled)
    }
}
/// 仅由HTTP外可信安装方构造；expected窗口不参与授权，冻结窗口在采集开始生成。
pub struct TargetConfig {
    pub target: Id,
    pub instance_id: i64,
    pub expected: Registration,
    pub origin: String,
    pub credential_ref: Id,
    pub credential_version: u64,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stamp(i64);
impl Stamp {
    pub fn version(self) -> i64 {
        self.0
    }
}
fn exact(reg: &Registration) -> Value {
    let key = &reg.proof.key;
    json!({"ledger":key.instance.as_str(),"channel":key.channel_id,"group":key.group_code.as_str(),"requested":key.requested_model.as_str(),"upstream":key.upstream_model.as_str(),"generation":key.binding_generation,"source":reg.proof.source.as_str(),"revision":reg.revision,"bucket":reg.bucket_level,"seconds":reg.bucket_seconds,"age":reg.max_age_seconds})
}
fn validate_targets(targets: &[TargetConfig]) -> Result<(), Error> {
    if targets.is_empty() || targets.len() > MAX_TARGETS {
        return Err(Error::Invalid);
    }
    let mut keys = std::collections::BTreeSet::new();
    for target in targets {
        if target.instance_id <= 0
            || target.credential_version == 0
            || target.credential_version > i64::MAX as u64
            || !keys.insert(target.target.as_str())
        {
            return Err(Error::Invalid);
        }
        let origin = url::Url::parse(&target.origin).map_err(|_| Error::Invalid)?;
        if target.origin.len() > 2048
            || origin.scheme() != "https"
            || origin.host_str().is_none()
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.path() != "/"
            || origin.query().is_some()
            || origin.fragment().is_some()
            || origin.origin().ascii_serialization() != target.origin
        {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}
async fn begin(pool: &PgPool) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='1s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='3s'")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}
async fn now(conn: &mut PgConnection) -> Result<u64, Error> {
    let n: i64 = sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
        .fetch_one(conn)
        .await?;
    n.try_into().map_err(|_| Error::Unavailable)
}
async fn registration(
    conn: &mut PgConnection,
    target: &Id,
    instance: i64,
    expires: u64,
    time: u64,
) -> Result<Registration, Error> {
    let active: Option<i64> =
        sqlx::query_scalar("SELECT id FROM access_instances WHERE id=$1 AND enabled FOR SHARE")
            .bind(instance)
            .fetch_optional(&mut *conn)
            .await?;
    if active != Some(instance) {
        return Err(Error::Unauthorized);
    }
    let row=sqlx::query("SELECT t.* FROM traffic_history_targets t JOIN access_instance_targets a ON a.stable_key=t.target_key AND a.instance_id=t.instance_id WHERE t.target_key=$1 AND t.instance_id=$2 AND t.enabled FOR SHARE OF t,a").bind(target.as_str()).bind(instance).fetch_optional(&mut *conn).await?.ok_or(Error::Unauthorized)?;
    let string = |name| -> Result<Id, Error> {
        Id::new(row.try_get::<String, _>(name)?).map_err(|_| Error::Invalid)
    };
    let number = |name| -> Result<u64, Error> {
        row.try_get::<i64, _>(name)?
            .try_into()
            .map_err(|_| Error::Invalid)
    };
    let seconds = number("bucket_seconds")?;
    if seconds == 0 || seconds > 86400 {
        return Err(Error::Invalid);
    }
    let end = time / seconds * seconds;
    let start = end.checked_sub(seconds).ok_or(Error::Invalid)?;
    let reg = Registration {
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
            expires_at: expires,
        },
        revision: number("registration_revision")?,
        window: Window { start, end },
        bucket_level: row.try_get("bucket_level")?,
        bucket_seconds: seconds,
        max_age_seconds: number("max_age_seconds")?,
    };
    reg.validate(time)?;
    Ok(reg)
}
/// 安装边界CAS发放/重配：None仅首次创建，撤销后只能用新的当前stamp再次发放。
/// 不接收普通用户身份；调用方必须是独立受信安装组件，不能直接作为HTTP handler。
pub async fn issue(
    pool: &PgPool,
    service: &ServiceSubject,
    previous: Option<Stamp>,
    targets: &[TargetConfig],
    ttl_seconds: u32,
) -> Result<Stamp, Error> {
    validate_targets(targets)?;
    if !(60..=86400).contains(&ttl_seconds) {
        return Err(Error::Invalid);
    }
    let mut tx = begin(pool).await?;
    let time = now(&mut tx).await?;
    let expires = time + u64::from(ttl_seconds);
    let version = if let Some(stamp) = previous {
        let next = stamp.0.checked_add(1).ok_or(Error::Invalid)?;
        let changed=sqlx::query("UPDATE traffic_collector_authorities SET version=$3,enabled=true,expires_at=to_timestamp($4::double precision) WHERE service_id=$1 AND version=$2").bind(service.0.as_str()).bind(stamp.0).bind(next).bind(expires as f64).execute(&mut *tx).await?.rows_affected();
        if changed != 1 {
            return Err(Error::Changed);
        }
        next
    } else {
        let changed=sqlx::query("INSERT INTO traffic_collector_authorities(service_id,version,enabled,expires_at) VALUES($1,1,true,to_timestamp($2::double precision)) ON CONFLICT DO NOTHING").bind(service.0.as_str()).bind(expires as f64).execute(&mut *tx).await?.rows_affected();
        if changed != 1 {
            return Err(Error::Changed);
        }
        1
    };
    // 服务许可→实例ID排序→登记键排序；撤销只锁许可，不反向拿锁。
    let mut ordered: Vec<_> = targets.iter().collect();
    ordered.sort_by_key(|t| (t.instance_id, t.target.as_str()));
    let ids: Vec<i64> = ordered
        .iter()
        .map(|t| t.instance_id)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let active: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM access_instances WHERE id=ANY($1) AND enabled ORDER BY id FOR SHARE",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    if active != ids {
        return Err(Error::Unauthorized);
    }
    for target in &ordered {
        target.expected.validate(time)?;
        let current =
            registration(&mut tx, &target.target, target.instance_id, expires, time).await?;
        if exact(&current) != exact(&target.expected) {
            return Err(Error::Changed);
        }
    }
    sqlx::query("DELETE FROM traffic_collector_authority_targets WHERE service_id=$1")
        .bind(service.0.as_str())
        .execute(&mut *tx)
        .await?;
    for target in ordered {
        sqlx::query("INSERT INTO traffic_collector_authority_targets(service_id,target_key,instance_id,authority_version,registration,origin,credential_ref,credential_version) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(service.0.as_str()).bind(target.target.as_str()).bind(target.instance_id).bind(version).bind(exact(&target.expected)).bind(&target.origin).bind(target.credential_ref.as_str()).bind(target.credential_version as i64).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(Stamp(version))
}
/// HTTP外安装方重启后的CAS读取；只返回当前版本，不提供凭据或采集权限。
pub async fn current_stamp(
    pool: &PgPool,
    service: &ServiceSubject,
) -> Result<Option<Stamp>, Error> {
    let v: Option<i64> =
        sqlx::query_scalar("SELECT version FROM traffic_collector_authorities WHERE service_id=$1")
            .bind(service.0.as_str())
            .fetch_optional(pool)
            .await?;
    Ok(v.map(Stamp))
}
pub async fn revoke(pool: &PgPool, service: &ServiceSubject, stamp: Stamp) -> Result<Stamp, Error> {
    let next = stamp.0.checked_add(1).ok_or(Error::Invalid)?;
    let mut tx = begin(pool).await?;
    let n=sqlx::query("UPDATE traffic_collector_authorities SET version=$3,enabled=false WHERE service_id=$1 AND version=$2").bind(service.0.as_str()).bind(stamp.0).bind(next).execute(&mut *tx).await?.rows_affected();
    if n != 1 {
        return Err(Error::Changed);
    }
    tx.commit().await?;
    Ok(Stamp(next))
}
struct Selected {
    stamp: Stamp,
    instance: i64,
    reg: Registration,
    request: CredentialRequest,
}
async fn load(
    conn: &mut PgConnection,
    service: &ServiceSubject,
    target: &Id,
    stamp: Option<Stamp>,
) -> Result<Selected, Error> {
    // 等待行锁后再执行clock_timestamp检查，不能用等待前的语句快照判断期限。
    let version: Option<i64> = sqlx::query_scalar(
        "SELECT version FROM traffic_collector_authorities WHERE service_id=$1 FOR SHARE",
    )
    .bind(service.0.as_str())
    .fetch_optional(&mut *conn)
    .await?;
    let version = version.ok_or(Error::Unauthorized)?;
    if stamp.is_some_and(|s| s.0 != version) {
        return Err(Error::Changed);
    }
    let expires:Option<i64>=sqlx::query_scalar("SELECT floor(extract(epoch FROM expires_at))::bigint FROM traffic_collector_authorities WHERE service_id=$1 AND version=$2 AND enabled AND expires_at>clock_timestamp() AND protocol='newapi-stability-16e54faa-get'").bind(service.0.as_str()).bind(version).fetch_optional(&mut *conn).await?;
    let expires = expires.ok_or(Error::Unauthorized)? as u64;
    let row=sqlx::query("SELECT instance_id,registration,origin,credential_ref,credential_version FROM traffic_collector_authority_targets WHERE service_id=$1 AND target_key=$2 AND authority_version=$3 FOR SHARE")
        .bind(service.0.as_str()).bind(target.as_str()).bind(version).fetch_optional(&mut *conn).await?.ok_or(Error::Unauthorized)?;
    let instance = row.try_get("instance_id")?;
    let time = now(conn).await?;
    let reg = registration(conn, target, instance, expires, time).await?;
    if exact(&reg) != row.try_get::<Value, _>("registration")? {
        return Err(Error::Changed);
    }
    Ok(Selected {
        stamp: Stamp(version),
        instance,
        reg: reg.clone(),
        request: CredentialRequest {
            service: service.0.clone(),
            target: target.clone(),
            reference: Id::new(row.try_get::<String, _>("credential_ref")?)
                .map_err(|_| Error::Invalid)?,
            version: row.try_get::<i64, _>("credential_version")? as u64,
            origin: row.try_get("origin")?,
            authority_version: version as u64,
            instance_id: instance,
            scope: exact(&reg),
        },
    })
}
struct DurableAttempt<T, C> {
    pool: PgPool,
    service: ServiceSubject,
    target: Id,
    stamp: Stamp,
    inner: Attempt<T, C>,
}
impl<T: Transport, C: Clock> TrustedPorts for DurableAttempt<T, C> {
    type Subject = ();
    type Body = Cursor<Vec<u8>>;
    fn now(&self) -> u64 {
        self.inner.now()
    }
    async fn resolve(
        &self,
        conn: &mut PgConnection,
        _: &(),
        target: &Id,
    ) -> Result<Registration, Error> {
        if target != &self.target {
            return Err(Error::Unauthorized);
        }
        let selected = load(conn, &self.service, target, Some(self.stamp)).await?;
        if selected.instance != self.inner.snapshot.grant.instance_id
            || selected.request.origin != self.inner.snapshot.origin.origin().ascii_serialization()
        {
            return Err(Error::Changed);
        }
        // 真实DB再次核验，但窗口始终使用开始时冻结的窗口。
        let mut reg = selected.reg;
        reg.window = self.inner.window;
        self.inner.verify(selected.instance, target, reg)
    }
    async fn before_commit(
        &self,
        conn: &mut PgConnection,
        _: &(),
        target: &Id,
    ) -> Result<(), Error> {
        self.resolve(conn, &(), target).await?;
        Ok(())
    }
    async fn fetch(
        &self,
        reg: &Registration,
        request: &StabilityRequest,
    ) -> Result<ReadResponse<Self::Body>, Error> {
        // 获取凭据后、发送前复核同一持久stamp；这个事务在网络前结束。
        let mut tx = begin(&self.pool).await?;
        self.resolve(&mut tx, &(), &self.target).await?;
        tx.commit().await?;
        self.inner.fetch(reg, request).await
    }
}
async fn prepare<T: Transport, C: Clock, P: CredentialProvider>(
    pool: PgPool,
    service: &ServiceSubject,
    target: &Id,
    provider: &P,
    transport: T,
    clock: C,
) -> Result<DurableAttempt<T, C>, Error> {
    let mut tx = begin(&pool).await?;
    let selected = load(&mut tx, service, target, None).await?;
    tx.commit().await?;
    let frozen = selected.reg.window;
    // 未登记/已撤销/错范围从不进入凭据端口。端口也有总等待上限。
    let credential =
        tokio::time::timeout(Duration::from_secs(10), provider.read(&selected.request))
            .await
            .map_err(|_| Error::Protocol(ReadError::Timeout))??;
    let grant = ReadOnlyGrant {
        service: service.0.clone(),
        instance_id: selected.instance,
        target: target.clone(),
        revision: selected.stamp.0 as u64,
        expires_at: selected.reg.proof.expires_at,
        expected: selected.reg,
    };
    let installed = InstalledCollector::install(
        ServiceSubject(service.0.clone()),
        grant,
        &selected.request.origin,
        credential,
    )?;
    let mut inner = Attempt::start(&installed, transport, clock).await?;
    inner.window = frozen;
    Ok(DurableAttempt {
        pool,
        service: ServiceSubject(service.0.clone()),
        target: target.clone(),
        stamp: selected.stamp,
        inner,
    })
}
/// 唯一非测试采集入口；None拒绝，专用服务身份只能由HTTP外安装组件持有。
pub async fn run_once<P: CredentialProvider>(
    pool: PgPool,
    service: Option<&ServiceSubject>,
    target: &Id,
    provider: &P,
) -> Result<Receipt, Error> {
    let service = service.ok_or(Error::Disabled)?;
    let attempt = prepare(
        pool.clone(),
        service,
        target,
        provider,
        HttpsTransport::new()?,
        SystemClock,
    )
    .await?;
    ObservationStore::new(pool, Some(attempt))
        .collect(&(), target)
        .await
}
#[cfg(test)]
mod tests;
