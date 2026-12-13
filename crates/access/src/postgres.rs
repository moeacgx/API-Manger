//! PostgreSQL 适配器。驱动错误只映射固定错误，不把 SQL、绑定参数或 DSN 交给调用者。
use crate::{
    Access, Actor, Credential, Error, Permission, Secret, SessionToken, Store, new_session_token,
    token_digest,
};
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

#[derive(Clone)]
pub struct SetupLink {
    digest: String,
    expires_at: u64,
}

impl SetupLink {
    pub fn new(digest: String, expires_at: u64) -> Result<Self, Error> {
        if token_digest(&digest).is_err()
            || expires_at == 0
            || expires_at > unix_now()?.saturating_add(86400)
        {
            return Err(Error::InvalidInput);
        }
        Ok(Self { digest, expires_at })
    }

    fn check_time(&self) -> Result<(), Error> {
        if unix_now()? >= self.expires_at {
            return Err(Error::Unauthenticated);
        }
        Ok(())
    }
}

fn unix_now() -> Result<u64, Error> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::Unavailable)?
        .as_secs())
}

const INITIALIZED: &str =
    "SELECT EXISTS(SELECT 1 FROM access_initialization) OR EXISTS(SELECT 1 FROM access_users)";

impl Access<PostgresStore> {
    pub async fn check_setup(&self, link: &SetupLink, token: &Secret) -> Result<(), Error> {
        if token_digest(token)? != link.digest {
            return Err(Error::Unauthenticated);
        }
        link.check_time()?;
        if sqlx::query_scalar::<_, bool>(INITIALIZED)
            .fetch_one(&self.store.pool)
            .await
            .map_err(unavailable)?
        {
            return Err(Error::AlreadyInitialized);
        }
        Ok(())
    }

    pub async fn initialize_from_link(
        &self,
        link: &SetupLink,
        token: Secret,
        login: &str,
        password: Secret,
        confirmation: Secret,
    ) -> Result<SessionToken, Error> {
        self.check_setup(link, &token).await?;
        if password != confirmation {
            return Err(Error::InvalidInput);
        }
        let hash = self.initial_hash(login, password).await?;
        let session = new_session_token()?;
        let digest = token_digest(session.as_str())?;
        self.store
            .initialize_once(login, &hash, Some((link, &digest)))
            .await?;
        Ok(session)
    }
}

impl PostgresStore {
    async fn initialize_once(
        &self,
        login: &str,
        hash: &str,
        session: Option<(&SetupLink, &str)>,
    ) -> Result<i64, Error> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        // 事务级锁串行化空库初始化；永久 singleton 标记防止删除管理员后重置。
        sqlx::query("SELECT pg_advisory_xact_lock(1481201)")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        let exists: bool = sqlx::query_scalar(INITIALIZED)
            .fetch_one(&mut *tx)
            .await
            .map_err(unavailable)?;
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
        sqlx::query("SELECT access_initialize_personal()")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        if let Some((link, digest)) = session {
            insert_session(&mut tx, id, digest).await?;
            // 等锁、哈希或写入期间过期也要整体回滚。
            link.check_time()?;
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(id)
    }
}

async fn insert_session(conn: &mut sqlx::PgConnection, id: i64, digest: &str) -> Result<(), Error> {
    sqlx::query("INSERT INTO access_sessions(token_digest,actor_id,session_version) SELECT $1,id,session_version FROM access_users WHERE id=$2 RETURNING actor_id")
        .bind(digest).bind(id).fetch_one(&mut *conn).await.map_err(unavailable)?;
    sqlx::query("INSERT INTO access_audit(actor_id,event) VALUES ($1,'login_succeeded')")
        .bind(id)
        .execute(conn)
        .await
        .map_err(unavailable)?;
    Ok(())
}

impl Store for PostgresStore {
    async fn initialize(&self, login: &str, hash: &str) -> Result<i64, Error> {
        self.initialize_once(login, hash, None).await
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
        insert_session(&mut tx, id, digest).await?;
        tx.commit().await.map_err(unavailable)
    }

    async fn current(
        &self,
        digest: &str,
        scope: Option<(i64, Permission)>,
    ) -> Result<(Actor, bool), Error> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        sqlx::query("SET LOCAL lock_timeout='3s'")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        let actor = crate::authorization::lock_digest(&mut tx, digest).await?;
        let granted = if let Some((instance, permission)) = scope {
            let enabled: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM access_instances WHERE id=$1 AND enabled FOR SHARE",
            )
            .bind(instance)
            .fetch_optional(&mut *tx)
            .await
            .map_err(unavailable)?;
            let grant:Option<i64>=sqlx::query_scalar("SELECT actor_id FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission=$3 FOR SHARE").bind(actor.id).bind(instance).bind(permission.as_str()).fetch_optional(&mut *tx).await.map_err(unavailable)?;
            enabled.is_some() && grant.is_some()
        } else {
            false
        };
        // 会话查询和自动 GET 轮询不续命；明确授权的业务命令才刷新闲置时间。
        tx.commit().await.map_err(unavailable)?;
        Ok((actor, granted))
    }

    async fn logout(&self, digest: &str) -> Result<(), Error> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        sqlx::query("SET LOCAL lock_timeout='3s'")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        match crate::authorization::lock_digest(&mut tx, digest).await {
            Ok(_) => {}
            Err(Error::Unauthenticated) => return Ok(()),
            Err(error) => return Err(error),
        }
        sqlx::query("WITH removed AS (DELETE FROM access_sessions WHERE token_digest=$1 RETURNING actor_id) INSERT INTO access_audit(actor_id,event) SELECT actor_id,'logout' FROM removed")
            .bind(digest).execute(&mut *tx).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }
}
