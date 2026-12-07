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
        lock_digest(conn, self.digest.as_str()).await
    }
    pub async fn activity(&self, conn: &mut PgConnection) -> Result<(), Error> {
        // 只在业务授权通过后刷新；锁从开始就是更新锁，不升级共享锁。
        sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp() WHERE token_digest=$1 AND created_at>clock_timestamp()-interval '12 hours' AND last_seen_at>clock_timestamp()-interval '30 minutes' AND last_seen_at<clock_timestamp()-interval '1 minute'")
            .bind(self.digest.as_str()).execute(conn).await.map_err(|_|Error::Unavailable)?;
        Ok(())
    }
    pub async fn installation(&self, conn: &mut PgConnection, write: bool) -> Result<Actor, Error> {
        let actor = self.lock(conn).await?;
        if (write && actor.role != Role::Administrator)
            || (!write && !actor.role.allows(Permission::Read))
        {
            return Err(Error::Forbidden);
        }
        if write {
            self.activity(conn).await?;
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
        // 用户 → 会话 → 实例（ID 排序）→ 授权；与凭据命令保持同一顺序。
        let instances:Vec<i64>=sqlx::query_scalar("SELECT i.id FROM access_instances i WHERE i.enabled AND EXISTS(SELECT 1 FROM access_grants g WHERE g.instance_id=i.id AND g.actor_id=$1 AND g.permission=$2) ORDER BY i.id FOR SHARE OF i")
            .bind(actor.id).bind(permission.as_str()).fetch_all(&mut *conn).await.map_err(|_|Error::Unavailable)?;
        sqlx::query_scalar("SELECT instance_id FROM access_grants WHERE actor_id=$1 AND instance_id=ANY($2) AND permission=$3 ORDER BY instance_id FOR SHARE")
            .bind(actor.id).bind(instances).bind(permission.as_str()).fetch_all(conn).await.map_err(|_|Error::Unavailable)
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
        if matches!(permission, Permission::Configure | Permission::ApproveBind) {
            self.activity(conn).await?;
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
    pub async fn audit_resource(
        &self,
        conn: &mut PgConnection,
        instance: Option<i64>,
        operation: &'static str,
        resource: &str,
        version: i64,
        result: &'static str,
    ) -> Result<(), Error> {
        let actor = self.lock(conn).await?;
        sqlx::query("INSERT INTO access_business_audit(actor_id,instance_id,operation,resource_ref,resource_version,result_code,schema_version) VALUES($1,$2,$3,$4,$5,$6,202612060004)")
            .bind(actor.id).bind(instance).bind(operation).bind(resource).bind(version).bind(result).execute(conn).await.map_err(|_|Error::Unavailable)?;
        Ok(())
    }
}

/// 全模块统一加锁：用户共享锁 → 会话更新锁；等待后重新检查时限和会话版本。
pub(crate) async fn lock_digest(conn: &mut PgConnection, digest: &str) -> Result<Actor, Error> {
    let row=sqlx::query("SELECT id,login,role,session_version FROM access_users WHERE id=(SELECT actor_id FROM access_sessions WHERE token_digest=$1) AND enabled FOR SHARE")
        .bind(digest).fetch_optional(&mut *conn).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unauthenticated)?;
    let id: i64 = row.try_get("id").map_err(|_| Error::Unavailable)?;
    let version: i64 = row
        .try_get("session_version")
        .map_err(|_| Error::Unavailable)?;
    let session: Option<i64> =
        sqlx::query_scalar("SELECT actor_id FROM access_sessions WHERE token_digest=$1 FOR UPDATE")
            .bind(digest)
            .fetch_optional(&mut *conn)
            .await
            .map_err(|_| Error::Unavailable)?;
    let active:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM access_sessions WHERE token_digest=$1 AND actor_id=$2 AND session_version=$3 AND created_at>clock_timestamp()-interval '12 hours' AND last_seen_at>clock_timestamp()-interval '30 minutes')")
        .bind(digest).bind(id).bind(version).fetch_one(&mut *conn).await.map_err(|_|Error::Unavailable)?;
    if session != Some(id) || !active {
        return Err(Error::Unauthenticated);
    }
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
        id,
        login: row.try_get("login").map_err(|_| Error::Unavailable)?,
        role,
    })
}
