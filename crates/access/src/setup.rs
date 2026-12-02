//! 安装设置只接受人类管理员；稳定身份由数据库分配，名称不参与授权。
use crate::{
    Access, Error, Role, Secret, authorization::lock_digest, postgres::PostgresStore, token_digest,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Row};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanRole {
    Administrator,
    Reader,
    Configurator,
    Approver,
}
impl HumanRole {
    fn as_str(self) -> &'static str {
        match self {
            Self::Administrator => "administrator",
            Self::Reader => "reader",
            Self::Configurator => "configurator",
            Self::Approver => "approver",
        }
    }
}
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanPermission {
    Read,
    Configure,
    ApproveBind,
}
impl HumanPermission {
    fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Configure => "configure",
            Self::ApproveBind => "approve_bind",
        }
    }
}

/// 所有新增对象 expected_version=0；更新和授权使用 GET 返回的对象版本。
#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    CreateInstance {
        display_name: String,
        expected_version: i64,
    },
    UpdateInstance {
        instance_id: i64,
        enabled: bool,
        expected_version: i64,
    },
    CreateUser {
        login: String,
        password: Secret,
        role: HumanRole,
        expected_version: i64,
    },
    UpdateUser {
        user_id: i64,
        role: HumanRole,
        enabled: bool,
        expected_version: i64,
    },
    ResetPassword {
        user_id: i64,
        password: Secret,
        expected_version: i64,
    },
    InstanceGrant {
        user_id: i64,
        instance_id: i64,
        permission: HumanPermission,
        granted: bool,
        expected_version: i64,
    },
    CreateTarget {
        instance_id: i64,
        expected_version: i64,
    },
    UpdateTarget {
        target_id: i64,
        enabled: bool,
        expected_version: i64,
    },
    CredentialGrant {
        user_id: i64,
        instance_id: i64,
        target_id: Option<i64>,
        purpose: crate::credentials::Purpose,
        granted: bool,
        expected_version: i64,
    },
}

#[derive(Serialize)]
pub struct Receipt {
    pub status: &'static str,
    pub operation_id: i64,
    pub object_kind: &'static str,
    pub object_id: i64,
    pub version: i64,
    pub stable_key: Option<String>,
    pub target_id: Option<i64>,
}
#[derive(Serialize)]
pub struct Instance {
    pub id: i64,
    pub stable_key: Option<String>,
    pub display_name: String,
    pub enabled: bool,
    pub version: i64,
}
#[derive(Serialize)]
pub struct User {
    pub id: i64,
    pub login: String,
    pub role: String,
    pub enabled: bool,
    pub version: i64,
}
#[derive(Serialize)]
pub struct Target {
    pub id: i64,
    pub instance_id: i64,
    pub enabled: bool,
    pub version: i64,
}
#[derive(Serialize)]
pub struct Grant {
    pub user_id: i64,
    pub instance_id: i64,
    pub target_id: Option<i64>,
    pub capability: String,
}
#[derive(Serialize)]
pub struct Snapshot {
    pub users: Vec<User>,
    pub instances: Vec<Instance>,
    pub targets: Vec<Target>,
    pub grants: Vec<Grant>,
}

fn unavailable(_: sqlx::Error) -> Error {
    Error::Unavailable
}
fn expect(actual: i64, expected: i64) -> Result<i64, Error> {
    if actual != expected {
        return Err(Error::StaleVersion);
    }
    actual.checked_add(1).ok_or(Error::StaleVersion)
}

impl Access<PostgresStore> {
    pub async fn setup_snapshot(&self, token: &str) -> Result<Snapshot, Error> {
        let digest = token_digest(token)?;
        let mut tx = self.store.pool.begin().await.map_err(unavailable)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        limits(&mut tx).await?;
        if lock_digest(&mut tx, &digest).await?.role != Role::Administrator {
            return Err(Error::Forbidden);
        }
        let users = sqlx::query("SELECT id,login,role,enabled,management_version FROM access_users WHERE role<>'agent' ORDER BY id").fetch_all(&mut *tx).await.map_err(unavailable)?.iter().map(|r| Ok(User { id:r.try_get("id")?, login:r.try_get("login")?, role:r.try_get("role")?, enabled:r.try_get("enabled")?, version:r.try_get("management_version")? })).collect::<Result<Vec<_>,sqlx::Error>>().map_err(unavailable)?;
        let instances = sqlx::query("SELECT i.*,t.stable_key FROM access_instances i LEFT JOIN access_instance_targets t ON t.instance_id=i.id ORDER BY i.id,t.stable_key").fetch_all(&mut *tx).await.map_err(unavailable)?.iter().map(|r| Ok(Instance { id:r.try_get("id")?, stable_key:r.try_get("stable_key")?, display_name:r.try_get("display_name")?, enabled:r.try_get("enabled")?, version:r.try_get("version")? })).collect::<Result<Vec<_>,sqlx::Error>>().map_err(unavailable)?;
        let targets = sqlx::query(
            "SELECT id,instance_id,enabled,version FROM access_credential_targets ORDER BY id",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(unavailable)?
        .iter()
        .map(|r| {
            Ok(Target {
                id: r.try_get("id")?,
                instance_id: r.try_get("instance_id")?,
                enabled: r.try_get("enabled")?,
                version: r.try_get("version")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map_err(unavailable)?;
        let grants = sqlx::query("SELECT actor_id,instance_id,NULL::bigint AS target_id,permission AS capability FROM access_grants WHERE permission<>'agent_execute' UNION ALL SELECT actor_id,instance_id,target_id,purpose FROM access_credential_grants ORDER BY actor_id,instance_id,capability").fetch_all(&mut *tx).await.map_err(unavailable)?.iter().map(|r| Ok(Grant { user_id:r.try_get("actor_id")?, instance_id:r.try_get("instance_id")?, target_id:r.try_get("target_id")?, capability:r.try_get("capability")? })).collect::<Result<Vec<_>,sqlx::Error>>().map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(Snapshot {
            users,
            instances,
            targets,
            grants,
        })
    }

    pub async fn setup_command(&self, token: &str, command: Command) -> Result<Receipt, Error> {
        let digest = token_digest(token)?;
        // 密码哈希在事务外计算，但计算前也验证安装权限，避免未授权 CPU 消耗。
        if self.current(token).await?.role != Role::Administrator {
            return Err(Error::Forbidden);
        }
        let hash = match &command {
            Command::CreateUser {
                login, password, ..
            } => {
                if !crate::valid_login(login) {
                    return Err(Error::InvalidInput);
                }
                Some(self.setup_hash(password.clone()).await?)
            }
            Command::ResetPassword { password, .. } => {
                Some(self.setup_hash(password.clone()).await?)
            }
            _ => None,
        };
        let grantee = match &command {
            Command::UpdateUser { user_id, .. }
            | Command::ResetPassword { user_id, .. }
            | Command::InstanceGrant { user_id, .. }
            | Command::CredentialGrant { user_id, .. } => Some(*user_id),
            _ => None,
        };
        let mut tx = self.store.pool.begin().await.map_err(unavailable)?;
        limits(&mut tx).await?;
        // 管理操作串行；先按 ID 锁定操作者和被管理用户，再锁会话，避免共享锁升级及互相降权死锁。
        sqlx::query("SELECT pg_advisory_xact_lock(1481203)")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        sqlx::query("SELECT id FROM access_users WHERE id=(SELECT actor_id FROM access_sessions WHERE token_digest=$1) OR id=$2 ORDER BY id FOR UPDATE")
            .bind(&digest).bind(grantee).fetch_all(&mut *tx).await.map_err(unavailable)?;
        let actor = lock_digest(&mut tx, &digest).await?;
        if actor.role != Role::Administrator {
            return Err(Error::Forbidden);
        }
        let mut audit = Audit::default();
        let (kind, id, version, key, expected, operation) = match command {
            Command::CreateInstance {
                display_name,
                expected_version,
            } => {
                expect(0, expected_version)?;
                if display_name.trim().is_empty()
                    || display_name.len() > 200
                    || display_name.chars().any(char::is_control)
                {
                    return Err(Error::InvalidInput);
                }
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO access_instances(display_name) VALUES($1) RETURNING id",
                )
                .bind(display_name)
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?;
                let key = format!("instance-{id}");
                sqlx::query(
                    "INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)",
                )
                .bind(&key)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
                audit.instance = Some(id);
                (
                    "instance",
                    id,
                    1,
                    Some(key),
                    expected_version,
                    "instance_create",
                )
            }
            Command::UpdateInstance {
                instance_id,
                enabled,
                expected_version,
            } => {
                let version = instance(&mut tx, instance_id, false).await?;
                let next = expect(version, expected_version)?;
                sqlx::query("UPDATE access_instances SET enabled=$2,version=$3 WHERE id=$1")
                    .bind(instance_id)
                    .bind(enabled)
                    .bind(next)
                    .execute(&mut *tx)
                    .await
                    .map_err(unavailable)?;
                audit.instance = Some(instance_id);
                (
                    "instance",
                    instance_id,
                    next,
                    None,
                    expected_version,
                    "instance_update",
                )
            }
            Command::CreateUser {
                login,
                role,
                expected_version,
                ..
            } => {
                expect(0, expected_version)?;
                let id:Option<i64>=sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) VALUES($1,$2,$3) ON CONFLICT(login) DO NOTHING RETURNING id").bind(login).bind(hash.as_ref().ok_or(Error::Unavailable)?.as_str()).bind(role.as_str()).fetch_optional(&mut *tx).await.map_err(unavailable)?;
                (
                    "user",
                    id.ok_or(Error::StaleVersion)?,
                    1,
                    None,
                    expected_version,
                    "user_create",
                )
            }
            Command::UpdateUser {
                user_id,
                role,
                enabled,
                expected_version,
            } => {
                let row = human(&mut tx, user_id).await?;
                let next = expect(
                    row.try_get("management_version").map_err(unavailable)?,
                    expected_version,
                )?;
                if row.try_get::<&str, _>("role").map_err(unavailable)? == "administrator"
                    && row.try_get::<bool, _>("enabled").map_err(unavailable)?
                    && (!enabled || !matches!(role, HumanRole::Administrator))
                {
                    let others:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM access_users WHERE id<>$1 AND enabled AND role='administrator' AND password_hash LIKE '$argon2id$%')").bind(user_id).fetch_one(&mut *tx).await.map_err(unavailable)?;
                    if !others {
                        return Err(Error::LastAdministrator);
                    }
                }
                sqlx::query("UPDATE access_users SET role=$2,enabled=$3,management_version=$4,session_version=session_version+1 WHERE id=$1").bind(user_id).bind(role.as_str()).bind(enabled).bind(next).execute(&mut *tx).await.map_err(unavailable)?;
                ("user", user_id, next, None, expected_version, "user_update")
            }
            Command::ResetPassword {
                user_id,
                expected_version,
                ..
            } => {
                let row = human(&mut tx, user_id).await?;
                let next = expect(
                    row.try_get("management_version").map_err(unavailable)?,
                    expected_version,
                )?;
                sqlx::query("UPDATE access_users SET password_hash=$2,management_version=$3,session_version=session_version+1 WHERE id=$1").bind(user_id).bind(hash.as_ref().ok_or(Error::Unavailable)?.as_str()).bind(next).execute(&mut *tx).await.map_err(unavailable)?;
                (
                    "user",
                    user_id,
                    next,
                    None,
                    expected_version,
                    "password_reset",
                )
            }
            Command::InstanceGrant {
                user_id,
                instance_id,
                permission,
                granted,
                expected_version,
            } => {
                let row = human(&mut tx, user_id).await?;
                let next = expect(
                    row.try_get("management_version").map_err(unavailable)?,
                    expected_version,
                )?;
                instance(&mut tx, instance_id, granted).await?;
                if granted {
                    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,$3) ON CONFLICT DO NOTHING").bind(user_id).bind(instance_id).bind(permission.as_str()).execute(&mut *tx).await.map_err(unavailable)?;
                } else {
                    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission=$3").bind(user_id).bind(instance_id).bind(permission.as_str()).execute(&mut *tx).await.map_err(unavailable)?;
                }
                user_version(&mut tx, user_id, next).await?;
                audit = Audit {
                    instance: Some(instance_id),
                    grantee: Some(user_id),
                    capability: Some(permission.as_str()),
                    granted: Some(granted),
                    ..Audit::default()
                };
                (
                    "user",
                    user_id,
                    next,
                    None,
                    expected_version,
                    "instance_grant",
                )
            }
            Command::CreateTarget {
                instance_id,
                expected_version,
            } => {
                let next = expect(
                    instance(&mut tx, instance_id, true).await?,
                    expected_version,
                )?;
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO access_credential_targets(instance_id) VALUES($1) RETURNING id",
                )
                .bind(instance_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?;
                sqlx::query("UPDATE access_instances SET version=$2 WHERE id=$1")
                    .bind(instance_id)
                    .bind(next)
                    .execute(&mut *tx)
                    .await
                    .map_err(unavailable)?;
                audit.instance = Some(instance_id);
                audit.target = Some(id);
                // 回执的版本属于实例聚合，target_id 在审计及快照中可见。
                (
                    "instance",
                    instance_id,
                    next,
                    None,
                    expected_version,
                    "target_create",
                )
            }
            Command::UpdateTarget {
                target_id,
                enabled,
                expected_version,
            } => {
                let instance_id: i64 = sqlx::query_scalar(
                    "SELECT instance_id FROM access_credential_targets WHERE id=$1",
                )
                .bind(target_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(unavailable)?
                .ok_or(Error::Forbidden)?;
                instance(&mut tx, instance_id, enabled).await?;
                let version: i64 = sqlx::query_scalar(
                    "SELECT version FROM access_credential_targets WHERE id=$1 FOR UPDATE",
                )
                .bind(target_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?;
                let next = expect(version, expected_version)?;
                sqlx::query(
                    "UPDATE access_credential_targets SET enabled=$2,version=$3 WHERE id=$1",
                )
                .bind(target_id)
                .bind(enabled)
                .bind(next)
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
                audit.instance = Some(instance_id);
                audit.target = Some(target_id);
                (
                    "target",
                    target_id,
                    next,
                    None,
                    expected_version,
                    "target_update",
                )
            }
            Command::CredentialGrant {
                user_id,
                instance_id,
                target_id,
                purpose,
                granted,
                expected_version,
            } => {
                let scope = crate::credentials::Scope {
                    instance_id,
                    upstream_target_id: target_id,
                };
                if !scope.valid(purpose) {
                    return Err(Error::InvalidInput);
                }
                let row = human(&mut tx, user_id).await?;
                let next = expect(
                    row.try_get("management_version").map_err(unavailable)?,
                    expected_version,
                )?;
                if granted
                    && !matches!(
                        row.try_get::<&str, _>("role").map_err(unavailable)?,
                        "administrator" | "configurator"
                    )
                {
                    return Err(Error::Forbidden);
                }
                instance(&mut tx, instance_id, granted).await?;
                if let Some(target) = target_id {
                    let exists:Option<i64>=sqlx::query_scalar("SELECT id FROM access_credential_targets WHERE id=$1 AND instance_id=$2 AND (enabled OR NOT $3) FOR SHARE").bind(target).bind(instance_id).bind(granted).fetch_optional(&mut *tx).await.map_err(unavailable)?;
                    if exists.is_none() {
                        return Err(Error::Forbidden);
                    }
                }
                if granted {
                    sqlx::query("INSERT INTO access_credential_grants(actor_id,instance_id,target_id,purpose) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING").bind(user_id).bind(instance_id).bind(target_id).bind(purpose.as_str()).execute(&mut *tx).await.map_err(unavailable)?;
                } else {
                    sqlx::query("DELETE FROM access_credential_grants WHERE actor_id=$1 AND instance_id=$2 AND target_id IS NOT DISTINCT FROM $3 AND purpose=$4").bind(user_id).bind(instance_id).bind(target_id).bind(purpose.as_str()).execute(&mut *tx).await.map_err(unavailable)?;
                }
                user_version(&mut tx, user_id, next).await?;
                audit = Audit {
                    instance: Some(instance_id),
                    target: target_id,
                    grantee: Some(user_id),
                    capability: Some(purpose.as_str()),
                    granted: Some(granted),
                };
                (
                    "user",
                    user_id,
                    next,
                    None,
                    expected_version,
                    "credential_grant",
                )
            }
        };
        let operation_id=sqlx::query_scalar("INSERT INTO access_setup_audit(actor_id,operation,object_kind,object_id,instance_id,target_id,grantee_id,capability,granted,expected_version,committed_version) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) RETURNING id")
            .bind(actor.id).bind(operation).bind(kind).bind(id).bind(audit.instance).bind(audit.target).bind(audit.grantee).bind(audit.capability).bind(audit.granted).bind(expected).bind(version).fetch_one(&mut *tx).await.map_err(unavailable)?;
        sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp() WHERE token_digest=$1 AND created_at>clock_timestamp()-interval '12 hours' AND last_seen_at>clock_timestamp()-interval '30 minutes'").bind(&digest).execute(&mut *tx).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(Receipt {
            status: "succeeded",
            operation_id,
            object_kind: kind,
            object_id: id,
            version,
            stable_key: key,
            target_id: audit.target,
        })
    }
    async fn setup_hash(&self, password: Secret) -> Result<Secret, Error> {
        if !(12..=1024).contains(&password.len()) {
            return Err(Error::InvalidInput);
        }
        let permit = self
            .hashing
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::RateLimited)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            crate::hash_password(&password)
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }
}
#[derive(Default)]
struct Audit {
    instance: Option<i64>,
    target: Option<i64>,
    grantee: Option<i64>,
    capability: Option<&'static str>,
    granted: Option<bool>,
}
async fn human(db: &mut PgConnection, id: i64) -> Result<sqlx::postgres::PgRow, Error> {
    sqlx::query(
        "SELECT role,enabled,management_version FROM access_users WHERE id=$1 AND role<>'agent'",
    )
    .bind(id)
    .fetch_optional(db)
    .await
    .map_err(unavailable)?
    .ok_or(Error::Forbidden)
}
async fn instance(db: &mut PgConnection, id: i64, enabled: bool) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT version FROM access_instances WHERE id=$1 AND (enabled OR NOT $2) FOR UPDATE",
    )
    .bind(id)
    .bind(enabled)
    .fetch_optional(db)
    .await
    .map_err(unavailable)?
    .ok_or(Error::Forbidden)
}
async fn user_version(db: &mut PgConnection, id: i64, next: i64) -> Result<(), Error> {
    sqlx::query("UPDATE access_users SET management_version=$2 WHERE id=$1")
        .bind(id)
        .bind(next)
        .execute(db)
        .await
        .map_err(unavailable)?;
    Ok(())
}
async fn limits(db: &mut PgConnection) -> Result<(), Error> {
    sqlx::query("SET LOCAL lock_timeout='3s'")
        .execute(&mut *db)
        .await
        .map_err(unavailable)?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(db)
        .await
        .map_err(unavailable)?;
    Ok(())
}
