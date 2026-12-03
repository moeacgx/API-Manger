//! 仅可信安装方可签发的进程内目录知识假设能力；无 HTTP/Cookie 构造入口。
use super::*;
use api_manger_ops_assistant::{
    knowledge::{Lesson, Reason, Status},
    store::{KnowledgeStore, RegisteredAgent, Write, WriteReceipt},
};
use chrono::{DateTime, Utc};

/// 进程内能力没有 Deserialize/Serialize/Debug、Cookie 或字符串恢复入口。
/// UUID 仅为公开审计标识；知道 UUID 不能构造此对象或绑定证据端口。
pub struct CatalogHypothesisCapability {
    pool: PgPool,
    agent_id: Id,
    selector: Id,
    entry: Option<Id>,
}
impl CatalogHypothesisCapability {
    pub async fn propose(&self, write: Write) -> Result<WriteReceipt, Error> {
        validate_operation(&write)?;
        KnowledgeStore::with_trusted_evidence(self.pool.clone(), HypothesisEvidence(self))
            .propose_agent(self, write)
            .await
    }
    pub async fn revoke(&self) -> Result<(), Error> {
        self.revoke_on(&self.pool).await
    }
    pub async fn revoke_source_use(&self) -> Result<(), Error> {
        self.revoke_source_use_on(&self.pool).await
    }
    /// 独立的受信连接池可用于撤销，身份仍须持有原能力对象。
    pub async fn revoke_on(&self, pool: &PgPool) -> Result<(), Error> {
        revoke(pool, self, true).await
    }
    pub async fn revoke_source_use_on(&self, pool: &PgPool) -> Result<(), Error> {
        revoke(pool, self, false).await
    }
}
fn validate_operation(write: &Write) -> Result<(), Error> {
    if !matches!(
        write.operation,
        api_manger_ops_assistant::store::Operation::Append(
            api_manger_ops_assistant::knowledge::Change {
                lesson: Lesson::ReviewQuality | Lesson::TrialDoesNotProveProfit | Lesson::Unknown,
                status: Status::Hypothesis,
                reason: Reason::AgentSuggestion
            }
        )
    ) {
        return Err(Error::Forbidden);
    }
    Ok(())
}
async fn configure(conn: &mut PgConnection) -> Result<(), Error> {
    sqlx::query("SET LOCAL lock_timeout='3s'")
        .execute(&mut *conn)
        .await
        .map_err(db)?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(conn)
        .await
        .map_err(db)?;
    Ok(())
}
async fn enabled_instance(conn: &mut PgConnection, instance: i64) -> Result<(), Error> {
    let enabled: Option<bool> =
        sqlx::query_scalar("SELECT enabled FROM access_instances WHERE id=$1 FOR SHARE")
            .bind(instance)
            .fetch_optional(conn)
            .await
            .map_err(db)?;
    if enabled != Some(true) {
        return Err(Error::Forbidden);
    }
    Ok(())
}
/// 仅受信安装方调用：显式发放动作和独立来源使用许可；不启动 Agent 或安装路由。
/// 签发新 UUID 是新代次；没有按 UUID 恢复、修改或续期旧代次的接口。
pub async fn grant_catalog_hypothesis(
    pool: PgPool,
    selector_id: &Id,
    entry: Option<Id>,
    expires_at: DateTime<Utc>,
) -> Result<CatalogHypothesisCapability, Error> {
    let mut tx = pool.begin().await.map_err(db)?;
    configure(&mut tx).await?;
    let instance: i64 = sqlx::query_scalar(
        "SELECT instance_id FROM ops_knowledge_catalog_targets WHERE selector::text=$1",
    )
    .bind(selector(selector_id.as_str())?)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?
    .ok_or(Error::Forbidden)?;
    enabled_instance(&mut tx, instance).await?;
    let r = registration(&mut tx, selector_id.as_str()).await?;
    if r.instance_id != instance {
        return Err(Error::Forbidden);
    }
    let target = r.target()?;
    let verified = snapshot(&mut tx, &r, &target, true).await?;
    // 目录质量范围可以保留弱样本，但安装不可把协议夹具认作真实 CatalogTrial。
    if verified
        .snapshot
        .evidence
        .iter()
        .any(|e| e.source != Source::CatalogTrial)
    {
        return Err(Error::Forbidden);
    }
    let (now,activation_end,target_end):(DateTime<Utc>,DateTime<Utc>,DateTime<Utc>)=sqlx::query_as("SELECT clock_timestamp(),a.expires_at,q.expires_at FROM ops_knowledge_catalog_activation a JOIN quality_target_versions q ON q.line_id=$2 AND q.version=$3 WHERE a.selector=$1::text::uuid AND a.enabled FOR SHARE OF a,q")
        .bind(&r.selector).bind(&r.line_id).bind(r.target_version).fetch_optional(&mut *tx).await.map_err(db)?.ok_or(Error::Forbidden)?;
    if expires_at <= now
        || expires_at > activation_end
        || expires_at > target_end
        || expires_at > now + chrono::Duration::hours(1)
    {
        return Err(Error::Expired);
    }
    let agent_id:String=sqlx::query_scalar("INSERT INTO ops_knowledge_agent_authorities(selector,instance_id,target_version,group_id,line_id,request_model,expected_model,mapping_version,entry_id,purpose,expires_at) VALUES($1::text::uuid,$2,$3,$4,$5,$6,$7,$8,$9,'knowledge_hypothesis',$10) RETURNING agent_id::text")
        .bind(&r.selector).bind(r.instance_id).bind(r.target_version).bind(&r.group_id).bind(&r.line_id).bind(&r.request_model).bind(&r.expected_model).bind(&r.mapping_version).bind(entry.as_ref().map(Id::as_str)).bind(expires_at)
        .fetch_one(&mut *tx).await.map_err(db)?;
    sqlx::query("INSERT INTO ops_knowledge_agent_action_grants(agent_id,purpose,expires_at) VALUES($1::text::uuid,'knowledge_hypothesis',$2)").bind(&agent_id).bind(expires_at).execute(&mut *tx).await.map_err(db)?;
    sqlx::query("INSERT INTO ops_knowledge_agent_source_grants(agent_id,purpose,expires_at) VALUES($1::text::uuid,'knowledge_hypothesis_source_use',$2)").bind(&agent_id).bind(expires_at).execute(&mut *tx).await.map_err(db)?;
    for (event, purpose) in [
        ("granted", "knowledge_hypothesis"),
        ("source_granted", "knowledge_hypothesis_source_use"),
    ] {
        sqlx::query("INSERT INTO ops_knowledge_agent_authority_audit(agent_id,selector,event,purpose) VALUES($1::text::uuid,$2::text::uuid,$3,$4)").bind(&agent_id).bind(&r.selector).bind(event).bind(purpose).execute(&mut *tx).await.map_err(db)?;
    }
    let valid: bool = sqlx::query_scalar("SELECT $1>clock_timestamp()")
        .bind(expires_at)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    if !valid {
        return Err(Error::Expired);
    }
    tx.commit().await.map_err(db)?;
    Ok(CatalogHypothesisCapability {
        pool,
        agent_id: Id::new(&agent_id)?,
        selector: selector_id.clone(),
        entry,
    })
}

/// 固定锁序：服务身份 → 实例 → 动作许可 → 来源许可 → 目录登记 → 质量资源。
/// 取锁后独立查询真实时间，等待过期的旧 WHERE 判定不能复用。
async fn lock_scope(
    conn: &mut PgConnection,
    cap: &CatalogHypothesisCapability,
    target: &Target,
    entry: Option<&Id>,
) -> Result<Registration, Error> {
    if target_selector(target)? != cap.selector.as_str()
        || entry.is_some_and(|id| cap.entry.as_ref().is_some_and(|e| e != id))
    {
        return Err(Error::Forbidden);
    }
    let row=sqlx::query("SELECT selector::text,instance_id,target_version,group_id,line_id,request_model,expected_model,mapping_version,entry_id,purpose FROM ops_knowledge_agent_authorities WHERE agent_id=$1::text::uuid FOR SHARE")
        .bind(cap.agent_id.as_str()).fetch_optional(&mut *conn).await.map_err(db)?.ok_or(Error::Forbidden)?;
    let instance: i64 = row.try_get("instance_id").map_err(db)?;
    enabled_instance(conn, instance).await?;
    for table in [
        "ops_knowledge_agent_action_grants",
        "ops_knowledge_agent_source_grants",
    ] {
        let present: Option<String> = sqlx::query_scalar(&format!(
            "SELECT agent_id::text FROM {table} WHERE agent_id=$1::text::uuid FOR SHARE"
        ))
        .bind(cap.agent_id.as_str())
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?;
        if present.is_none() {
            return Err(Error::Forbidden);
        }
    }
    let r = registration(conn, cap.selector.as_str()).await?;
    if r.target()? != *target
        || r.instance_id != instance
        || row.try_get::<String, _>("selector").map_err(db)? != r.selector
        || row.try_get::<i64, _>("target_version").map_err(db)? != r.target_version
        || row.try_get::<String, _>("group_id").map_err(db)? != r.group_id
        || row.try_get::<String, _>("line_id").map_err(db)? != r.line_id
        || row.try_get::<String, _>("request_model").map_err(db)? != r.request_model
        || row.try_get::<String, _>("expected_model").map_err(db)? != r.expected_model
        || row.try_get::<String, _>("mapping_version").map_err(db)? != r.mapping_version
        || row.try_get::<String, _>("purpose").map_err(db)? != "knowledge_hypothesis"
        || row
            .try_get::<Option<String>, _>("entry_id")
            .map_err(db)?
            .as_deref()
            != cap.entry.as_ref().map(Id::as_str)
    {
        return Err(Error::Forbidden);
    }
    let active:bool=sqlx::query_scalar("SELECT a.revoked_at IS NULL AND a.expires_at>clock_timestamp() AND g.revoked_at IS NULL AND g.expires_at>clock_timestamp() AND g.purpose='knowledge_hypothesis' AND s.revoked_at IS NULL AND s.expires_at>clock_timestamp() AND s.purpose='knowledge_hypothesis_source_use' AND x.enabled AND x.expires_at>clock_timestamp() FROM ops_knowledge_agent_authorities a JOIN ops_knowledge_agent_action_grants g USING(agent_id) JOIN ops_knowledge_agent_source_grants s USING(agent_id) JOIN ops_knowledge_catalog_activation x ON x.selector=a.selector WHERE a.agent_id=$1::text::uuid")
        .bind(cap.agent_id.as_str()).fetch_one(conn).await.map_err(db)?;
    if !active {
        return Err(Error::Forbidden);
    }
    Ok(r)
}
impl RegisteredAgent for CatalogHypothesisCapability {
    async fn lock_proposer(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        entry: &Id,
    ) -> Result<Id, Error> {
        lock_scope(conn, self, target, Some(entry)).await?;
        Ok(self.agent_id.clone())
    }
}
/// 私有证据端口绑定真实能力；不能只用可见审计 UUID 构造来源使用权。
struct HypothesisEvidence<'a>(&'a CatalogHypothesisCapability);
impl VerifiedEvidence for HypothesisEvidence<'_> {
    async fn lock_snapshot(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, Error> {
        if access.purpose() != EvidencePurpose::KnowledgeHypothesisSourceUse
            || access.principal() != &Principal::RegisteredAgent(self.0.agent_id.clone())
        {
            return Err(Error::Forbidden);
        }
        let r = lock_scope(conn, self.0, target, None).await?;
        let verified = snapshot(conn, &r, target, true).await?;
        if verified
            .snapshot
            .evidence
            .iter()
            .any(|e| e.source != Source::CatalogTrial)
        {
            return Err(Error::Forbidden);
        }
        lock_scope(conn, self.0, target, None).await?;
        Ok(verified)
    }
}
async fn revoke(pool: &PgPool, cap: &CatalogHypothesisCapability, all: bool) -> Result<(), Error> {
    let mut tx = pool.begin().await.map_err(db)?;
    configure(&mut tx).await?;
    let key:Option<String>=sqlx::query_scalar("SELECT selector::text FROM ops_knowledge_agent_authorities WHERE agent_id=$1::text::uuid FOR UPDATE")
        .bind(cap.agent_id.as_str()).fetch_optional(&mut *tx).await.map_err(db)?;
    if key.as_deref() != Some(cap.selector.as_str()) {
        return Err(Error::Forbidden);
    }
    for table in [
        "ops_knowledge_agent_action_grants",
        "ops_knowledge_agent_source_grants",
    ] {
        sqlx::query(&format!(
            "SELECT agent_id FROM {table} WHERE agent_id=$1::text::uuid FOR UPDATE"
        ))
        .bind(cap.agent_id.as_str())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    }
    let table = if all {
        "ops_knowledge_agent_authorities"
    } else {
        "ops_knowledge_agent_source_grants"
    };
    let changed=sqlx::query(&format!("UPDATE {table} SET revoked_at=clock_timestamp() WHERE agent_id=$1::text::uuid AND revoked_at IS NULL")).bind(cap.agent_id.as_str()).execute(&mut *tx).await.map_err(db)?.rows_affected();
    if all {
        for table in [
            "ops_knowledge_agent_action_grants",
            "ops_knowledge_agent_source_grants",
        ] {
            sqlx::query(&format!("UPDATE {table} SET revoked_at=clock_timestamp() WHERE agent_id=$1::text::uuid AND revoked_at IS NULL")).bind(cap.agent_id.as_str()).execute(&mut *tx).await.map_err(db)?;
        }
    }
    if changed > 0 {
        sqlx::query("INSERT INTO ops_knowledge_agent_authority_audit(agent_id,selector,event,purpose) VALUES($1::text::uuid,$2::text::uuid,$3,$4)")
            .bind(cap.agent_id.as_str()).bind(cap.selector.as_str()).bind(if all{"agent_revoked"}else{"source_revoked"}).bind(if all{"knowledge_hypothesis"}else{"knowledge_hypothesis_source_use"}).execute(&mut *tx).await.map_err(db)?;
    }
    tx.commit().await.map_err(db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_manger_ops_assistant::{knowledge::Change, store::Operation};
    fn write() -> Write {
        Write {
            id: Id::new("entry").unwrap(),
            target: Target {
                instance: Id::new("1").unwrap(),
                channel: Id::new("catalog-trial:one").unwrap(),
                group: Id::new("group").unwrap(),
                model: Id::new("model").unwrap(),
            },
            expected_head: 0,
            expected_business_version: 1,
            expected_evidence_version: 1,
            operation: Operation::Append(Change {
                lesson: Lesson::ReviewQuality,
                status: Status::Hypothesis,
                reason: Reason::AgentSuggestion,
            }),
        }
    }
    #[test]
    fn fixed_catalog_hypothesis_contract_has_no_human_or_business_actions() {
        assert_eq!(validate_operation(&write()), Ok(()));
        for lesson in [Lesson::CheckTraffic, Lesson::ReconcileCost] {
            let mut w = write();
            w.operation = Operation::Append(Change {
                lesson,
                status: Status::Hypothesis,
                reason: Reason::AgentSuggestion,
            });
            assert_eq!(validate_operation(&w), Err(Error::Forbidden));
        }
        for status in [
            Status::ObservedSupport,
            Status::Reviewed,
            Status::Invalidated,
            Status::NeedsCheck,
        ] {
            let mut w = write();
            w.operation = Operation::Append(Change {
                lesson: Lesson::ReviewQuality,
                status,
                reason: Reason::AgentSuggestion,
            });
            assert_eq!(validate_operation(&w), Err(Error::Forbidden));
        }
        let mut w = write();
        w.operation = Operation::Rollback { source: 1 };
        assert_eq!(validate_operation(&w), Err(Error::Forbidden));
        w.operation = Operation::Append(Change {
            lesson: Lesson::ReviewQuality,
            status: Status::Hypothesis,
            reason: Reason::UserConfirmation,
        });
        assert_eq!(validate_operation(&w), Err(Error::Forbidden));
    }
    #[tokio::test]
    async fn capability_cannot_use_human_port_or_accept_nonhypothesis_without_database() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://invalid@127.0.0.1/unused")
            .unwrap();
        pool.close().await;
        let cap = CatalogHypothesisCapability {
            pool,
            agent_id: Id::new("opaque-audit-only").unwrap(),
            selector: Id::new("selector").unwrap(),
            entry: None,
        };
        let mut w = write();
        w.operation = Operation::Rollback { source: 1 };
        assert!(matches!(cap.propose(w).await, Err(Error::Forbidden)));
    }
}
