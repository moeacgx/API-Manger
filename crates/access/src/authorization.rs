//! 业务事务权限门禁；仅持有摘要，不向 Worker 传递浏览器会话。
use crate::{Actor, Error, Permission, Role, Secret, token_digest};
use sqlx::{PgConnection, Row};

#[derive(Clone)]
pub struct RequestIdentity {
    digest: Secret,
}
impl RequestIdentity {
    pub fn from_cookie(token: &str) -> Result<Self, Error> {
        Ok(Self {
            digest: Secret::new(token_digest(token)?),
        })
    }
    pub async fn lock(&self, conn: &mut PgConnection) -> Result<Actor, Error> {
        // 权威行锁保持到业务提交，撤权、停用与注销不能穿过这笔写入。
        let row = sqlx::query("SELECT u.id,u.login,u.role FROM access_users u JOIN access_sessions s ON s.actor_id=u.id WHERE s.token_digest=$1 AND u.enabled AND s.session_version=u.session_version AND s.created_at>clock_timestamp()-interval '12 hours' AND s.last_seen_at>clock_timestamp()-interval '30 minutes' FOR SHARE OF u,s")
            .bind(self.digest.as_str()).fetch_optional(conn).await.map_err(|_| Error::Unavailable)?.ok_or(Error::Unauthenticated)?;
        let role = match row
            .try_get::<&str, _>("role")
            .map_err(|_| Error::Unavailable)?
        {
            "administrator" => Role::Administrator,
            "reader" => Role::Reader,
            "configurator" => Role::Configurator,
            "approver" => Role::Approver,
            "agent" => Role::Agent,
            _ => return Err(Error::Forbidden),
        };
        Ok(Actor {
            id: row.try_get("id").map_err(|_| Error::Unavailable)?,
            login: row.try_get("login").map_err(|_| Error::Unavailable)?,
            role,
        })
    }
    pub async fn installation(&self, conn: &mut PgConnection, write: bool) -> Result<Actor, Error> {
        let actor = self.lock(conn).await?;
        if (write && actor.role != Role::Administrator)
            || (!write && !actor.role.allows(Permission::Read))
        {
            return Err(Error::Forbidden);
        }
        Ok(actor)
    }
    pub async fn instances(
        &self,
        conn: &mut PgConnection,
        permission: Permission,
    ) -> Result<Vec<i64>, Error> {
        let actor = self.lock(conn).await?;
        if !actor.role.allows(permission) {
            return Err(Error::Forbidden);
        }
        sqlx::query_scalar("SELECT i.id FROM access_instances i JOIN access_grants g ON g.instance_id=i.id WHERE i.enabled AND g.actor_id=$1 AND g.permission=$2 ORDER BY i.id FOR SHARE OF i,g")
            .bind(actor.id).bind(permission.as_str()).fetch_all(conn).await.map_err(|_| Error::Unavailable)
    }
    pub async fn instance(
        &self,
        conn: &mut PgConnection,
        instance: i64,
        permission: Permission,
    ) -> Result<(), Error> {
        if !self.instances(conn, permission).await?.contains(&instance) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }
    pub async fn target(
        &self,
        conn: &mut PgConnection,
        key: &str,
        permission: Permission,
    ) -> Result<i64, Error> {
        let instance: i64 = sqlx::query_scalar(
            "SELECT instance_id FROM access_instance_targets WHERE stable_key=$1 FOR SHARE",
        )
        .bind(key)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|_| Error::Unavailable)?
        .ok_or(Error::Forbidden)?;
        self.instance(conn, instance, permission).await?;
        Ok(instance)
    }
    pub async fn audit(
        &self,
        conn: &mut PgConnection,
        instance: Option<i64>,
        operation: &'static str,
    ) -> Result<(), Error> {
        let actor = self.lock(conn).await?;
        sqlx::query(
            "INSERT INTO access_business_audit(actor_id,instance_id,operation) VALUES($1,$2,$3)",
        )
        .bind(actor.id)
        .bind(instance)
        .bind(operation)
        .execute(conn)
        .await
        .map_err(|_| Error::Unavailable)?;
        Ok(())
    }
}
