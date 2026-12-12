//! 知识适配器只读复用质量登记栅栏；只查元数据，不读取或解密凭据正文。
use crate::{
    Error,
    domain::{Source, TargetSnapshot},
    postgres::current_target,
};
use sqlx::PgConnection;

pub async fn check_current(
    conn: &mut PgConnection,
    snapshot: &TargetSnapshot,
    job_id: &str,
) -> Result<(), Error> {
    if snapshot.source == Source::Simulation {
        // 模拟登记不得进入当前知识确认；历史仍可在独立披露许可下展示。
        return Err(Error::Forbidden);
    }
    let producer: Option<i64> = sqlx::query_scalar("SELECT o.actor_id FROM quality_jobs j JOIN quality_operations o ON o.id=j.operation_id AND o.plan_key=j.plan_key AND o.plan_version=j.plan_version WHERE j.id=$1 FOR SHARE OF j,o")
        .bind(job_id).fetch_optional(&mut *conn).await?;
    let Some(producer) = producer else {
        return Err(Error::Forbidden);
    };
    if !crate::worker::worker_authority(conn, producer, snapshot.instance_id).await?
        || !crate::worker::credential_authority(conn, producer, snapshot).await?
    {
        return Err(Error::Forbidden);
    }
    if current_target(conn, snapshot, false).await?.is_some() {
        return Err(Error::Forbidden);
    }
    if snapshot.source == Source::AuthorizedTrial {
        let (Some(instance), Some(target), Some(id), Some(version)) = (
            snapshot.instance_id,
            snapshot.upstream_target_id,
            snapshot.credential_id,
            snapshot.credential_version,
        ) else {
            return Err(Error::Forbidden);
        };
        let enabled:Option<bool>=sqlx::query_scalar("SELECT enabled FROM access_credential_targets WHERE id=$1 AND instance_id=$2 FOR SHARE")
            .bind(target).bind(instance).fetch_optional(&mut *conn).await?;
        let actual:Option<i64>=sqlx::query_scalar("SELECT version FROM access_credentials WHERE id=$1 AND instance_id=$2 AND target_id=$3 AND purpose='model_test' AND NOT revoked FOR SHARE")
            .bind(id).bind(instance).bind(target).fetch_optional(conn).await?;
        if enabled != Some(true) || actual != Some(version) {
            return Err(Error::Forbidden);
        }
    }
    Ok(())
}
