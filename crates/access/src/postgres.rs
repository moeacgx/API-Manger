//! PostgreSQL 适配器。驱动错误只映射固定错误，不把 SQL、绑定参数或 DSN 交给调用者。
use crate::{Actor, Credential, Error, Permission, Role, Secret, Store};
use sqlx::{PgPool, Row};

#[derive(Clone)]
pub struct PostgresStore {
    pub(crate) pool: PgPool,
}
impl PostgresStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}
fn unavailable(_: sqlx::Error) -> Error {
    Error::Unavailable
}

impl Store for PostgresStore {
    async fn initialize(&self, login: &str, hash: &str) -> Result<i64, Error> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        // 事务级锁串行化空库初始化；永久 singleton 标记防止删除管理员后重置。
        sqlx::query("SELECT pg_advisory_xact_lock(1481201)")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM access_initialization) OR EXISTS(SELECT 1 FROM access_users)").fetch_one(&mut *tx).await.map_err(unavailable)?;
        if exists {
            return Err(Error::AlreadyInitialized);
        }
        sqlx::query("INSERT INTO access_initialization(singleton) VALUES (true)")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        let id = sqlx::query_scalar("INSERT INTO access_users (login, password_hash, role) VALUES ($1,$2,'administrator') RETURNING id").bind(login).bind(hash).fetch_one(&mut *tx).await.map_err(unavailable)?;
        sqlx::query("INSERT INTO access_audit(actor_id,event) VALUES ($1,'initialized')")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(id)
    }

    async fn claim_login_attempt(&self) -> Result<(), Error> {
        // 单组织全局预算不信任客户端 IP，所有服务副本共享原子计数。
        let changed = sqlx::query("UPDATE access_login_budget SET attempts = CASE WHEN window_started_at <= now()-interval '1 minute' THEN 1 ELSE attempts+1 END, window_started_at = CASE WHEN window_started_at <= now()-interval '1 minute' THEN now() ELSE window_started_at END WHERE singleton AND (attempts < 10 OR window_started_at <= now()-interval '1 minute')").execute(&self.pool).await.map_err(unavailable)?;
        if changed.rows_affected() == 1 {
            Ok(())
        } else {
            Err(Error::RateLimited)
        }
    }

    async fn credential(&self, login: &str) -> Result<Option<Credential>, Error> {
        let row = sqlx::query("SELECT id, password_hash, session_version FROM access_users WHERE login=$1 AND enabled").bind(login).fetch_optional(&self.pool).await.map_err(unavailable)?;
        row.map(|row| {
            Ok(Credential {
                actor_id: row.try_get("id").map_err(unavailable)?,
                password_hash: Secret::new(row.try_get("password_hash").map_err(unavailable)?),
                version: row.try_get("session_version").map_err(unavailable)?,
            })
        })
        .transpose()
    }

    async fn login_failed(&self) -> Result<(), Error> {
        sqlx::query("INSERT INTO access_audit(event) VALUES ('login_failed')")
            .execute(&self.pool)
            .await
            .map_err(unavailable)?;
        Ok(())
    }

    async fn create_session(&self, credential: &Credential, digest: &str) -> Result<(), Error> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let id: Option<i64> = sqlx::query_scalar("SELECT id FROM access_users WHERE id=$1 AND enabled AND session_version=$2 AND password_hash=$3 FOR UPDATE")
            .bind(credential.actor_id).bind(credential.version).bind(credential.password_hash.as_str()).fetch_optional(&mut *tx).await.map_err(unavailable)?;
        let Some(id) = id else {
            sqlx::query("INSERT INTO access_audit(event) VALUES ('login_failed')")
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
            tx.commit().await.map_err(unavailable)?;
            return Err(Error::Unauthenticated);
        };
        // 只清理当前操作者的失效会话，正常会话允许多设备并存。
        sqlx::query("DELETE FROM access_sessions WHERE actor_id=$1 AND (session_version<>$2 OR created_at<=now()-interval '12 hours' OR last_seen_at<=now()-interval '30 minutes')")
            .bind(id).bind(credential.version).execute(&mut *tx).await.map_err(unavailable)?;
        sqlx::query(
            "INSERT INTO access_sessions(token_digest,actor_id,session_version) VALUES ($1,$2,$3)",
        )
        .bind(digest)
        .bind(id)
        .bind(credential.version)
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?;
        sqlx::query("INSERT INTO access_audit(actor_id,event) VALUES ($1,'login_succeeded')")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }

    async fn current(
        &self,
        digest: &str,
        scope: Option<(i64, Permission)>,
    ) -> Result<(Actor, bool), Error> {
        let (instance_id, permission) = scope
            .map(|(id, p)| (Some(id), Some(p.as_str())))
            .unwrap_or((None, None));
        // 身份、到期、角色、实例和授权在同一语句的服务端快照读取；无进程内权限缓存。
        let row = sqlx::query("WITH active AS (UPDATE access_sessions s SET last_seen_at=now() FROM access_users u WHERE s.token_digest=$1 AND s.actor_id=u.id AND u.enabled AND s.session_version=u.session_version AND s.created_at>now()-interval '12 hours' AND s.last_seen_at>now()-interval '30 minutes' RETURNING u.id,u.login,u.role) SELECT active.*, EXISTS(SELECT 1 FROM access_grants g JOIN access_instances i ON i.id=g.instance_id WHERE g.actor_id=active.id AND i.enabled AND i.id=$2 AND g.permission=$3) AS granted FROM active")
            .bind(digest).bind(instance_id).bind(permission).fetch_optional(&self.pool).await.map_err(unavailable)?.ok_or(Error::Unauthenticated)?;
        let role = match row.try_get::<&str, _>("role").map_err(unavailable)? {
            "administrator" => Role::Administrator,
            "reader" => Role::Reader,
            "configurator" => Role::Configurator,
            "approver" => Role::Approver,
            "agent" => Role::Agent,
            _ => return Err(Error::Forbidden),
        };
        Ok((
            Actor {
                id: row.try_get("id").map_err(unavailable)?,
                login: row.try_get("login").map_err(unavailable)?,
                role,
            },
            row.try_get("granted").map_err(unavailable)?,
        ))
    }

    async fn logout(&self, digest: &str) -> Result<(), Error> {
        // 删除与审计同一条语句，失败时不发生部分注销。
        sqlx::query("WITH removed AS (DELETE FROM access_sessions WHERE token_digest=$1 RETURNING actor_id) INSERT INTO access_audit(actor_id,event) SELECT actor_id,'logout' FROM removed")
            .bind(digest).execute(&self.pool).await.map_err(unavailable)?;
        Ok(())
    }
}
