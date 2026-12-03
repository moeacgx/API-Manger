//! 只供可信安装进程持有；不是管理端 DTO，也不由目录 URL 自动派生。
use super::{Reason, Scope};
use sqlx::{PgConnection, PgPool, Row};
use std::future::Future;

pub const PAT_PROTOCOL: &str = "newapi-mao-16e54faa-pat-v1";
const MAX_INSTALLATIONS: i64 = 64;
const MAX_LIFETIME_SECONDS: i64 = 31 * 24 * 3600;

/// 不实现反序列化；显式安装配置不包含 PAT 或其它秘密。
pub struct PatInstallInput {
    pub scope: Scope,
    pub origin: String,
    pub protocol: String,
    pub config_revision: String,
    pub expected_user_id: i64,
    pub proof_token_id: i64,
    pub expires_unix: i64,
    pub explicitly_permitted: bool,
}

/// 仅由权威读取构造；不可由 HTTP 或验证器布尔值构造提交许可。
#[derive(Clone, PartialEq, Eq)]
pub struct PatPermit {
    scope: Scope,
    generation: i64,
    origin: String,
    protocol: String,
    config_revision: String,
    expected_user_id: i64,
    proof_token_id: i64,
    expires_unix: i64,
    instance_version: i64,
    target_version: i64,
}
impl PatPermit {
    pub fn scope(&self) -> Scope {
        self.scope
    }
    pub fn generation(&self) -> i64 {
        self.generation
    }
    pub fn origin(&self) -> &str {
        &self.origin
    }
    pub fn protocol(&self) -> &str {
        &self.protocol
    }
    pub fn config_revision(&self) -> &str {
        &self.config_revision
    }
    pub fn expected_user_id(&self) -> i64 {
        self.expected_user_id
    }
    pub fn proof_token_id(&self) -> i64 {
        self.proof_token_id
    }
    pub fn expires_unix(&self) -> i64 {
        self.expires_unix
    }
}

/// 生产实现每次从共享数据库读取，不缓存许可或仅检查进程内开关。
pub trait PatAuthority: Clone + Send + Sync + 'static {
    fn current(&self, scope: Scope) -> impl Future<Output = Result<PatPermit, Reason>> + Send;
    fn revalidate(&self, permit: &PatPermit) -> impl Future<Output = Result<(), Reason>> + Send {
        async move {
            if self.current(permit.scope).await? == *permit {
                Ok(())
            } else {
                Err(Reason::Unproven)
            }
        }
    }
}

#[derive(Clone)]
pub struct PostgresPatAuthority {
    pool: PgPool,
}
impl PostgresPatAuthority {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// 安装专用调用；人类管理会话和浏览器均无对应写路由。
    /// 原位重配、重发和撤销都改变全局代次。
    pub async fn install(&self, input: PatInstallInput) -> Result<(), Reason> {
        validate_input(&input)?;
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        sqlx::query("SET LOCAL lock_timeout='3s'")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        sqlx::query("SELECT pg_advisory_xact_lock(1481223)")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        // 与凭据提交一致：先实例/目标，再安装许可；避免交错锁顺序。
        let iv: i64 = sqlx::query_scalar(
            "SELECT version FROM access_instances WHERE id=$1 AND enabled FOR SHARE",
        )
        .bind(input.scope.instance_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(unavailable)?
        .ok_or(Reason::Unproven)?;
        let tv: i64 = sqlx::query_scalar("SELECT version FROM access_credential_targets WHERE id=$1 AND instance_id=$2 AND enabled FOR SHARE")
            .bind(input.scope.upstream_target_id).bind(input.scope.instance_id).fetch_optional(&mut *tx).await.map_err(unavailable)?.ok_or(Reason::Unproven)?;
        let now: i64 =
            sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?;
        if input.expires_unix <= now
            || input.expires_unix > now.saturating_add(MAX_LIFETIME_SECONDS)
        {
            return Err(Reason::InvalidInput);
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM access_pat_installations WHERE NOT(instance_id=$1 AND target_id=$2)")
            .bind(input.scope.instance_id).bind(input.scope.upstream_target_id).fetch_one(&mut *tx).await.map_err(unavailable)?;
        if count >= MAX_INSTALLATIONS {
            return Err(Reason::InvalidInput);
        }
        sqlx::query("INSERT INTO access_pat_installations(instance_id,target_id,origin,protocol,config_revision,expected_user_id,proof_token_id,expires_unix,instance_version,target_version,enabled) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,true) ON CONFLICT(instance_id,target_id) DO UPDATE SET origin=EXCLUDED.origin,protocol=EXCLUDED.protocol,config_revision=EXCLUDED.config_revision,expected_user_id=EXCLUDED.expected_user_id,proof_token_id=EXCLUDED.proof_token_id,expires_unix=EXCLUDED.expires_unix,instance_version=EXCLUDED.instance_version,target_version=EXCLUDED.target_version,enabled=true")
            .bind(input.scope.instance_id).bind(input.scope.upstream_target_id).bind(input.origin).bind(input.protocol).bind(input.config_revision)
            .bind(input.expected_user_id).bind(input.proof_token_id).bind(input.expires_unix).bind(iv).bind(tv).execute(&mut *tx).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }

    pub async fn revoke(&self, scope: Scope) -> Result<(), Reason> {
        if !scope.valid(super::Purpose::UpstreamAdmin) {
            return Err(Reason::InvalidInput);
        }
        // UPDATE 与提交事务的 FOR SHARE 互斥；撤销返回时后续提交必见新代次。
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        sqlx::query("SET LOCAL lock_timeout='3s'")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        sqlx::query("UPDATE access_pat_installations SET enabled=false WHERE instance_id=$1 AND target_id=$2")
            .bind(scope.instance_id).bind(scope.upstream_target_id).execute(&mut *tx).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }
}
impl PatAuthority for PostgresPatAuthority {
    async fn current(&self, scope: Scope) -> Result<PatPermit, Reason> {
        let mut connection = self.pool.acquire().await.map_err(unavailable)?;
        read(&mut connection, scope, false).await
    }
}
fn unavailable(_: sqlx::Error) -> Reason {
    Reason::Unavailable
}

pub(super) fn validate_input(input: &PatInstallInput) -> Result<(), Reason> {
    let host = input
        .origin
        .strip_prefix("https://")
        .and_then(|v| v.strip_suffix('/'))
        .ok_or(Reason::InvalidInput)?;
    // 仅规范小写 ASCII DNS 名（国际域名由安装器先转换为 punycode），无端口或路径。
    let canonical_host = host.len() <= 253
        && host
            .rsplit('.')
            .next()
            .and_then(|label| label.bytes().next())
            .is_some_and(|b| b.is_ascii_lowercase())
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    if !input.scope.valid(super::Purpose::UpstreamAdmin)
        || !input.explicitly_permitted
        || input.protocol != PAT_PROTOCOL
        || input.expected_user_id <= 0
        || input.proof_token_id <= 0
        || input.config_revision.is_empty()
        || input.config_revision.len() > 128
        || !input
            .config_revision
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || input.origin.len() > 300
        || !canonical_host
        || !host.contains('.')
        || host.ends_with('.')
        || host.starts_with('[')
        || host.parse::<std::net::IpAddr>().is_ok()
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
    {
        return Err(Reason::InvalidInput);
    }
    Ok(())
}

async fn read(db: &mut PgConnection, scope: Scope, lock: bool) -> Result<PatPermit, Reason> {
    if !scope.valid(super::Purpose::UpstreamAdmin) {
        return Err(Reason::Unproven);
    }
    let base = "SELECT p.* FROM access_pat_installations p JOIN access_instances i ON i.id=p.instance_id JOIN access_credential_targets t ON t.id=p.target_id AND t.instance_id=p.instance_id WHERE p.instance_id=$1 AND p.target_id=$2 AND p.enabled AND i.enabled AND t.enabled AND p.instance_version=i.version AND p.target_version=t.version AND p.expires_unix>floor(extract(epoch FROM clock_timestamp()))::bigint";
    let query = if lock {
        format!("{base} FOR SHARE OF p")
    } else {
        base.to_owned()
    };
    let row = sqlx::query(&query)
        .bind(scope.instance_id)
        .bind(scope.upstream_target_id)
        .fetch_optional(db)
        .await
        .map_err(unavailable)?
        .ok_or(Reason::Unproven)?;
    let permit = PatPermit {
        scope,
        generation: row.try_get("generation").map_err(unavailable)?,
        origin: row.try_get("origin").map_err(unavailable)?,
        protocol: row.try_get("protocol").map_err(unavailable)?,
        config_revision: row.try_get("config_revision").map_err(unavailable)?,
        expected_user_id: row.try_get("expected_user_id").map_err(unavailable)?,
        proof_token_id: row.try_get("proof_token_id").map_err(unavailable)?,
        expires_unix: row.try_get("expires_unix").map_err(unavailable)?,
        instance_version: row.try_get("instance_version").map_err(unavailable)?,
        target_version: row.try_get("target_version").map_err(unavailable)?,
    };
    // 即便安装表被误写，也不能将不合合同的目的地送到传输器。
    validate_input(&PatInstallInput {
        scope,
        origin: permit.origin.clone(),
        protocol: permit.protocol.clone(),
        config_revision: permit.config_revision.clone(),
        expected_user_id: permit.expected_user_id,
        proof_token_id: permit.proof_token_id,
        expires_unix: permit.expires_unix,
        explicitly_permitted: true,
    })
    .map_err(|_| Reason::Unproven)?;
    Ok(permit)
}

pub(super) async fn lock_matches(
    db: &mut PgConnection,
    scope: Scope,
    permit: Option<&PatPermit>,
) -> Result<(), Reason> {
    let permit = permit.ok_or(Reason::Unproven)?;
    if permit.scope != scope || read(db, scope, true).await? != *permit {
        return Err(Reason::Unproven);
    }
    Ok(())
}
