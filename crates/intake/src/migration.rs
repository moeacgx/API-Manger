//! 隔离迁移的事务端口：只保存停用规则和版本化墓碑，不创建执行或任务。
use super::*;

pub async fn state(conn: &mut PgConnection, id: &str) -> Result<Option<Value>, Error> {
    lock_rules(conn, true).await?;
    let row: Option<Value> =
        sqlx::query_scalar("SELECT to_jsonb(r) FROM intake_rules r WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(row) = row else { return Ok(None) };
    let versions: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(v) FROM intake_rule_versions v WHERE rule_id=$1 ORDER BY version FOR SHARE")
        .bind(id).fetch_all(&mut *conn).await?;
    let scopes: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(s) FROM intake_rule_scopes s WHERE rule_id=$1 ORDER BY rule_version FOR SHARE")
        .bind(id).fetch_all(conn).await?;
    Ok(Some(
        json!({"rule":row,"versions":versions,"scopes":scopes}),
    ))
}

pub async fn create(
    conn: &mut PgConnection,
    identity: &RequestIdentity,
    instance: i64,
    id: &str,
    spec: &RuleSpec,
) -> Result<Value, Error> {
    spec.validate()?;
    if spec.enabled || spec.allow_suggested_tags || !id.starts_with("legacy_rule_") {
        return Err(Error::Invalid);
    }
    identity.installation(conn, true).await?;
    if identity
        .target(conn, &spec.target.instance_id, Permission::Configure)
        .await?
        != instance
    {
        return Err(Error::Forbidden);
    }
    if state(conn, id).await?.is_some() {
        return Err(Error::Conflict);
    }
    register_plan(conn, &spec.plan).await?;
    sqlx::query("INSERT INTO intake_rules(id) VALUES($1)")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    let rule = Rule {
        id: id.into(),
        version: 1,
        deleted: false,
        spec: spec.clone(),
    };
    save_version(conn, &rule).await?;
    save_authorized_scope(conn, identity, instance, &rule, "rule_create").await?;
    state(conn, id).await?.ok_or(Error::Unavailable)
}

pub async fn rollback_reason(
    conn: &mut PgConnection,
    id: &str,
    written: &Value,
) -> Result<Option<&'static str>, Error> {
    if state(conn, id).await?.as_ref() != Some(written)
        || written["rule"]["current_version"] != 1
        || written["versions"].as_array().is_none_or(|v| v.len() != 1)
        || written["versions"][0]["deleted"] != false
        || written["versions"][0]["spec"]["enabled"] != false
    {
        return Ok(Some("rule_edited_or_not_disabled"));
    }
    let used: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM intake_jobs WHERE rule_id=$1 UNION ALL SELECT 1 FROM intake_executions WHERE rule_id=$1)")
        .bind(id).fetch_one(conn).await?;
    Ok(used.then_some("rule_used"))
}

/// 调用方以同事务账本证明本批所有权；历史版本与审计永久保留。
pub async fn retract(
    conn: &mut PgConnection,
    identity: &RequestIdentity,
    instance: i64,
    id: &str,
    written: &Value,
) -> Result<(), Error> {
    identity.installation(conn, true).await?;
    let spec: RuleSpec = decode(written["versions"][0]["spec"].clone())?;
    if identity
        .target(conn, &spec.target.instance_id, Permission::Configure)
        .await?
        != instance
        || written["scopes"][0]["instance_id"] != instance
    {
        return Err(Error::Forbidden);
    }
    if rollback_reason(conn, id, written).await?.is_some() {
        return Err(Error::Conflict);
    }
    let rule = Rule {
        id: id.into(),
        version: 2,
        deleted: true,
        spec,
    };
    save_version(conn, &rule).await?;
    save_authorized_scope(conn, identity, instance, &rule, "rule_delete").await
}
