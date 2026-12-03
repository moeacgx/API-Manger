//! 同事务授权适配器：只读并锁定 access 权威事实，不复制角色或信任调用者 Actor。
use super::{
    CredentialStore, Envelope, Failure, Pending, Purpose, Reason, Receipt, Reference, Scope,
};
use crate::postgres::PostgresStore;
use sqlx::{PgConnection, Row};

fn unavailable(_: sqlx::Error) -> Reason {
    Reason::Unavailable
}

async fn identity(db: &mut PgConnection, digest: &str) -> Result<(i64, String), Reason> {
    let actor = crate::authorization::lock_digest(db, digest)
        .await
        .map_err(|error| match error {
            crate::Error::Unauthenticated => Reason::Unauthenticated,
            crate::Error::Forbidden => Reason::Forbidden,
            _ => Reason::Unavailable,
        })?;
    let role = match actor.role {
        crate::Role::Administrator => "administrator",
        crate::Role::Configurator => "configurator",
        crate::Role::Reader => "reader",
        crate::Role::Approver => "approver",
        crate::Role::Agent => "agent",
    };
    Ok((actor.id, role.into()))
}

pub(super) async fn scope_authorized(
    db: &mut PgConnection,
    actor: &(i64, String),
    scope: Scope,
    purpose: Option<Purpose>,
) -> Result<(), Reason> {
    if !matches!(actor.1.as_str(), "administrator" | "configurator") {
        return Err(Reason::Forbidden);
    }
    let instance: Option<i64> =
        sqlx::query_scalar("SELECT id FROM access_instances WHERE id=$1 AND enabled FOR SHARE")
            .bind(scope.instance_id)
            .fetch_optional(&mut *db)
            .await
            .map_err(unavailable)?;
    if instance.is_none() {
        return Err(Reason::Forbidden);
    }
    let grant: Option<i64> = sqlx::query_scalar("SELECT actor_id FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='configure' FOR SHARE")
        .bind(actor.0).bind(scope.instance_id).fetch_optional(&mut *db).await.map_err(unavailable)?;
    if grant.is_none() {
        return Err(Reason::Forbidden);
    }
    if let Some(target_id) = scope.upstream_target_id {
        let target: Option<i64> = sqlx::query_scalar("SELECT id FROM access_credential_targets WHERE id=$1 AND instance_id=$2 AND enabled FOR SHARE")
            .bind(target_id).bind(scope.instance_id).fetch_optional(&mut *db).await.map_err(unavailable)?;
        if target.is_none() {
            return Err(Reason::Forbidden);
        }
    }
    if let Some(purpose) = purpose {
        let grant: Option<i64> = sqlx::query_scalar("SELECT actor_id FROM access_credential_grants WHERE actor_id=$1 AND instance_id=$2 AND target_id IS NOT DISTINCT FROM $3 AND purpose=$4 FOR SHARE")
            .bind(actor.0).bind(scope.instance_id).bind(scope.upstream_target_id).bind(purpose.as_str()).fetch_optional(&mut *db).await.map_err(unavailable)?;
        if grant.is_none() {
            return Err(Reason::Forbidden);
        }
    }
    Ok(())
}
async fn check_version(db: &mut PgConnection, reference: Reference) -> Result<(), Reason> {
    // 每个对象/用途共用事务锁，串行化空槽创建与后续轮换；不同槽互不覆盖。
    let slot = format!(
        "{}:{}:{}",
        reference.purpose.as_str(),
        reference.scope.instance_id,
        reference.scope.upstream_target_id.unwrap_or(0)
    );
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,1481202))")
        .bind(slot)
        .execute(&mut *db)
        .await
        .map_err(unavailable)?;
    let current = sqlx::query("SELECT id,version FROM access_credentials WHERE instance_id=$1 AND target_id IS NOT DISTINCT FROM $2 AND purpose=$3 FOR UPDATE")
        .bind(reference.scope.instance_id).bind(reference.scope.upstream_target_id).bind(reference.purpose.as_str()).fetch_optional(&mut *db).await.map_err(unavailable)?;
    match current {
        None if reference.version == 0 => Ok(()),
        Some(row)
            if row.try_get::<i64, _>("id").map_err(unavailable)? == reference.id
                && row.try_get::<i64, _>("version").map_err(unavailable)? == reference.version
                && reference.version > 0 =>
        {
            Ok(())
        }
        _ => Err(Reason::StaleVersion),
    }
}
async fn begin_tx(pool: &sqlx::PgPool) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, Reason> {
    let mut tx = pool.begin().await.map_err(unavailable)?;
    // 有限锁等待，事务内没有网络验证。客户端掉线时驱动回滚事务。
    sqlx::query("SET LOCAL lock_timeout='3s'")
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?;
    Ok(tx)
}
impl CredentialStore for PostgresStore {
    async fn begin(
        &self,
        digest: Option<&str>,
        mut reference: Reference,
        create: bool,
    ) -> Result<Pending, Failure> {
        let mut tx = begin_tx(&self.pool).await?;
        if create {
            reference.id = sqlx::query_scalar("SELECT nextval('access_credential_ids')")
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?;
        }
        let identity = match digest {
            Some(digest) => identity(&mut tx, digest).await,
            None => Err(Reason::Unauthenticated),
        };
        let actor_id = identity.as_ref().ok().map(|actor| actor.0);
        let result = match identity {
            Ok(actor) => {
                match scope_authorized(&mut tx, &actor, reference.scope, Some(reference.purpose))
                    .await
                {
                    Ok(()) => check_version(&mut tx, reference).await,
                    Err(reason) => Err(reason),
                }
            }
            Err(reason) => Err(reason),
        };
        let result = result.and_then(|()| reference.next());
        let authorization_stamp = if result.is_ok() {
            authorization_stamp(
                &mut tx,
                actor_id.ok_or(Reason::Unauthenticated)?,
                reference.scope,
            )
            .await?
        } else {
            (0, 0, 0)
        };
        let status = result.err().map(Reason::as_str).unwrap_or("validating");
        let id = sqlx::query_scalar("INSERT INTO access_credential_operations(actor_id,credential_id,purpose,instance_id,target_id,expected_version,result,finished_at) VALUES ($1,$2,$3,$4,$5,$6,$7,CASE WHEN $7='validating' THEN NULL ELSE clock_timestamp() END) RETURNING id")
            .bind(actor_id).bind(reference.id).bind(reference.purpose.as_str()).bind(reference.scope.instance_id).bind(reference.scope.upstream_target_id).bind(reference.version).bind(status).fetch_one(&mut *tx).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        match result {
            Ok(committed_reference) => Ok(Pending {
                id,
                actor_id: actor_id.ok_or(Reason::Unauthenticated)?,
                reference,
                committed_reference,
                authorization_stamp,
                require_install_permit: false,
            }),
            Err(reason) => Err(Failure {
                operation_id: Some(id),
                reason,
            }),
        }
    }

    async fn finish(
        &self,
        digest: &str,
        pending: Pending,
        outcome: Result<Envelope, Reason>,
    ) -> Result<Receipt, Failure> {
        // 提交结果未知或存储不可用时仍返回已有操作号，供运维对账，不宣称替换成功。
        finish(self, digest, pending, outcome, None)
            .await
            .map_err(|reason| Failure {
                operation_id: Some(pending.id),
                reason,
            })
    }

    async fn finish_verified(
        &self,
        digest: &str,
        pending: Pending,
        outcome: Result<Envelope, Reason>,
        permit: Option<super::installation::PatPermit>,
    ) -> Result<Receipt, Failure> {
        finish(self, digest, pending, outcome, permit)
            .await
            .map_err(|reason| Failure {
                operation_id: Some(pending.id),
                reason,
            })
    }

    async fn load(&self, digest: &str, reference: Reference) -> Result<Envelope, Reason> {
        let mut tx = begin_tx(&self.pool).await?;
        let actor = identity(&mut tx, digest).await?;
        scope_authorized(&mut tx, &actor, reference.scope, Some(reference.purpose)).await?;
        let row = sqlx::query("SELECT key_version,nonce,ciphertext FROM access_credentials WHERE id=$1 AND purpose=$2 AND instance_id=$3 AND target_id IS NOT DISTINCT FROM $4 AND version=$5 AND NOT revoked FOR SHARE")
            .bind(reference.id).bind(reference.purpose.as_str()).bind(reference.scope.instance_id).bind(reference.scope.upstream_target_id).bind(reference.version).fetch_optional(&mut *tx).await.map_err(unavailable)?.ok_or(Reason::StaleVersion)?;
        let envelope = Envelope {
            key_version: row.try_get("key_version").map_err(unavailable)?,
            nonce: row.try_get("nonce").map_err(unavailable)?,
            ciphertext: row.try_get("ciphertext").map_err(unavailable)?,
        };
        sqlx::query(
            "UPDATE access_sessions SET last_seen_at=clock_timestamp() WHERE token_digest=$1",
        )
        .bind(digest)
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(envelope)
    }

    async fn register_upstream_target(
        &self,
        digest: &str,
        instance_id: i64,
    ) -> Result<i64, Reason> {
        let mut tx = begin_tx(&self.pool).await?;
        let actor = identity(&mut tx, digest).await?;
        if actor.1 != "administrator" {
            return Err(Reason::Forbidden);
        }
        scope_authorized(
            &mut tx,
            &actor,
            Scope {
                instance_id,
                upstream_target_id: None,
            },
            None,
        )
        .await?;
        let id = sqlx::query_scalar(
            "INSERT INTO access_credential_targets(instance_id) VALUES ($1) RETURNING id",
        )
        .bind(instance_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(id)
    }

    async fn set_grant(
        &self,
        digest: &str,
        grantee_id: i64,
        scope: Scope,
        purpose: Purpose,
        granted: bool,
    ) -> Result<(), Reason> {
        let mut tx = begin_tx(&self.pool).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(1481203)")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        sqlx::query("SELECT id FROM access_users WHERE id=(SELECT actor_id FROM access_sessions WHERE token_digest=$1) OR id=$2 ORDER BY id FOR UPDATE")
            .bind(digest).bind(grantee_id).fetch_all(&mut *tx).await.map_err(unavailable)?;
        let actor = identity(&mut tx, digest).await?;
        if actor.1 != "administrator" {
            return Err(Reason::Forbidden);
        }
        scope_authorized(&mut tx, &actor, scope, None).await?;
        let recipient: Option<i64> = sqlx::query_scalar("SELECT id FROM access_users WHERE id=$1 AND enabled AND role IN ('administrator','configurator') FOR SHARE").bind(grantee_id).fetch_optional(&mut *tx).await.map_err(unavailable)?;
        if recipient.is_none() {
            return Err(Reason::Forbidden);
        }
        if granted {
            sqlx::query("INSERT INTO access_credential_grants(actor_id,instance_id,target_id,purpose) VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING").bind(grantee_id).bind(scope.instance_id).bind(scope.upstream_target_id).bind(purpose.as_str()).execute(&mut *tx).await.map_err(unavailable)?;
        } else {
            sqlx::query("DELETE FROM access_credential_grants WHERE actor_id=$1 AND instance_id=$2 AND target_id IS NOT DISTINCT FROM $3 AND purpose=$4").bind(grantee_id).bind(scope.instance_id).bind(scope.upstream_target_id).bind(purpose.as_str()).execute(&mut *tx).await.map_err(unavailable)?;
        }
        sqlx::query("INSERT INTO access_credential_grant_audit(actor_id,grantee_id,instance_id,target_id,purpose,granted) VALUES ($1,$2,$3,$4,$5,$6)").bind(actor.0).bind(grantee_id).bind(scope.instance_id).bind(scope.upstream_target_id).bind(purpose.as_str()).bind(granted).execute(&mut *tx).await.map_err(unavailable)?;
        sqlx::query("UPDATE access_users SET management_version=management_version+1 WHERE id=$1")
            .bind(grantee_id)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }
}

async fn authorization_stamp(
    db: &mut PgConnection,
    actor: i64,
    scope: Scope,
) -> Result<(i64, i64, i64), Reason> {
    sqlx::query_as("SELECT u.management_version,i.version,coalesce(t.version,0) FROM access_users u CROSS JOIN access_instances i LEFT JOIN access_credential_targets t ON t.id=$3 AND t.instance_id=i.id WHERE u.id=$1 AND i.id=$2")
        .bind(actor).bind(scope.instance_id).bind(scope.upstream_target_id).fetch_one(db).await.map_err(unavailable)
}

impl PostgresStore {
    /// 元数据也通过用途授权；不加载密文、nonce、密钥版本或候选正文。
    pub async fn credential_metadata(
        &self,
        token: &str,
        scope: Scope,
        purpose: Purpose,
    ) -> Result<super::Metadata, Reason> {
        if !scope.valid(purpose) {
            return Err(Reason::InvalidInput);
        }
        let digest = super::digest(token)?;
        let mut tx = begin_tx(&self.pool).await?;
        let actor = identity(&mut tx, &digest).await?;
        scope_authorized(&mut tx, &actor, scope, Some(purpose)).await?;
        let row=sqlx::query("SELECT id,version,revoked FROM access_credentials WHERE instance_id=$1 AND target_id IS NOT DISTINCT FROM $2 AND purpose=$3 FOR SHARE")
            .bind(scope.instance_id).bind(scope.upstream_target_id).bind(purpose.as_str()).fetch_optional(&mut *tx).await.map_err(unavailable)?;
        let metadata = match row {
            Some(row) => super::Metadata {
                status: if row.try_get::<bool, _>("revoked").map_err(unavailable)? {
                    "revoked"
                } else {
                    "present"
                },
                reference: Some(Reference {
                    id: row.try_get("id").map_err(unavailable)?,
                    version: row.try_get("version").map_err(unavailable)?,
                    scope,
                    purpose,
                }),
            },
            None => super::Metadata {
                status: "empty",
                reference: None,
            },
        };
        tx.commit().await.map_err(unavailable)?;
        Ok(metadata)
    }

    /// 保留单调版本墓碑，旧候选、旧引用均不能在撤销之后复活。
    pub async fn revoke_credential(
        &self,
        token: &str,
        reference: Reference,
    ) -> Result<super::Receipt, Reason> {
        if !reference.valid() || reference.version == 0 {
            return Err(Reason::InvalidInput);
        }
        let digest = super::digest(token)?;
        let mut tx = begin_tx(&self.pool).await?;
        let actor = identity(&mut tx, &digest).await?;
        scope_authorized(&mut tx, &actor, reference.scope, Some(reference.purpose)).await?;
        check_version(&mut tx, reference).await?;
        let next = reference.next()?;
        sqlx::query("UPDATE access_credentials SET revoked=true,version=$2 WHERE id=$1")
            .bind(reference.id)
            .bind(next.version)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        let operation_id=sqlx::query_scalar("INSERT INTO access_setup_audit(actor_id,operation,object_kind,object_id,instance_id,target_id,capability,expected_version,committed_version) VALUES($1,'credential_revoke','credential',$2,$3,$4,$5,$6,$7) RETURNING id")
            .bind(actor.0).bind(reference.id).bind(reference.scope.instance_id).bind(reference.scope.upstream_target_id).bind(reference.purpose.as_str()).bind(reference.version).bind(next.version).fetch_one(&mut *tx).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(super::Receipt {
            operation_id,
            reference: next,
        })
    }
}

async fn finish(
    store: &PostgresStore,
    digest: &str,
    pending: Pending,
    outcome: Result<Envelope, Reason>,
    permit: Option<super::installation::PatPermit>,
) -> Result<Receipt, Reason> {
    let mut tx = begin_tx(&store.pool).await?;
    let reference = pending.reference;
    let checked = async {
        let actor = identity(&mut tx, digest).await?;
        if actor.0 != pending.actor_id {
            return Err(Reason::Forbidden);
        }
        scope_authorized(&mut tx, &actor, reference.scope, Some(reference.purpose)).await?;
        if authorization_stamp(&mut tx, actor.0, reference.scope).await?
            != pending.authorization_stamp
        {
            return Err(Reason::Forbidden);
        }
        check_version(&mut tx, reference).await?;
        if pending.require_install_permit || permit.is_some() {
            if reference.purpose != Purpose::UpstreamAdmin {
                return Err(Reason::Unproven);
            }
            super::installation::lock_matches(&mut tx, reference.scope, permit.as_ref()).await?;
        }
        Ok(())
    }
    .await;
    let envelope = checked.and(outcome);
    let next_version = pending.committed_reference.version;
    let mut failure = envelope.as_ref().err().copied();
    // 保留授权/许可锁，但可回滚本次信封写入，以便最后一次到期检查失败时只写固定失败回执。
    sqlx::query("SAVEPOINT credential_publish")
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?;
    if let Ok(envelope) = envelope {
        sqlx::query("INSERT INTO access_credentials(id,purpose,instance_id,target_id,version,key_version,nonce,ciphertext) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT (id) DO UPDATE SET version=EXCLUDED.version,key_version=EXCLUDED.key_version,nonce=EXCLUDED.nonce,ciphertext=EXCLUDED.ciphertext,revoked=false")
            .bind(reference.id).bind(reference.purpose.as_str()).bind(reference.scope.instance_id).bind(reference.scope.upstream_target_id).bind(next_version).bind(envelope.key_version).bind(envelope.nonce).bind(envelope.ciphertext).execute(&mut *tx).await.map_err(unavailable)?;
    }
    let updated = sqlx::query("UPDATE access_credential_operations SET result=$1,committed_version=$2,finished_at=clock_timestamp() WHERE id=$3 AND result='validating'")
        .bind(failure.map(Reason::as_str).unwrap_or("succeeded")).bind(if failure.is_none() { Some(next_version) } else { None }).bind(pending.id).execute(&mut *tx).await.map_err(unavailable)?;
    if updated.rows_affected() != 1 {
        return Err(Reason::StaleVersion);
    }
    if failure.is_none()
        && (pending.require_install_permit || permit.is_some())
        && let Err(reason) =
            super::installation::lock_matches(&mut tx, reference.scope, permit.as_ref()).await
    {
        sqlx::query("ROLLBACK TO SAVEPOINT credential_publish")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        let updated = sqlx::query("UPDATE access_credential_operations SET result=$1,committed_version=NULL,finished_at=clock_timestamp() WHERE id=$2 AND result='validating'")
                .bind(reason.as_str()).bind(pending.id).execute(&mut *tx).await.map_err(unavailable)?;
        if updated.rows_affected() != 1 {
            return Err(Reason::StaleVersion);
        }
        failure = Some(reason);
    }
    tx.commit().await.map_err(unavailable)?;
    if let Some(reason) = failure {
        return Err(reason);
    }
    Ok(Receipt {
        operation_id: pending.id,
        reference: pending.committed_reference,
    })
}
