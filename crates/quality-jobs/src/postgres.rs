use crate::{Error, domain::*};
use api_manger_access::{Permission, authorization::RequestIdentity};
use chrono::Utc;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};
use std::sync::{Arc, Mutex};

mod candidate_evidence;
mod comparison;
mod history;
mod targets;

#[derive(Serialize, serde::Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct PlanDefaults {
    pub revision: i64,
    pub rounds: i32,
    pub interval_seconds: i32,
    pub minimum_observation_seconds: i32,
}

#[derive(Clone)]
pub struct QualityJobs {
    pub(crate) pool: PgPool,
    pub(crate) identity: Option<RequestIdentity>,
    #[cfg(feature = "trusted-model-test")]
    pub(crate) delegation: Option<Arc<crate::credentials::background::Delegation>>,
    pub(crate) artifact_policy: Option<crate::artifacts::ArtifactPolicy>,
    // 仅轮转起点为进程内提示；队列、预算和栅栏仍全部以数据库为准。
    pub(crate) claim_cursor: Arc<Mutex<String>>,
}
pub(crate) fn encode(v: &impl Serialize) -> Result<Value, Error> {
    serde_json::to_value(v).map_err(|_| Error::Invalid)
}
pub(crate) fn decode<T: DeserializeOwned>(v: Value) -> Result<T, Error> {
    serde_json::from_value(v).map_err(|_| Error::Unavailable)
}
pub(crate) async fn transaction(pool: &PgPool) -> Result<Transaction<'_, Postgres>, Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}
impl QualityJobs {
    pub async fn plan_defaults(&self) -> Result<PlanDefaults, Error> {
        let mut tx = transaction(&self.pool).await?;
        self.actor(&mut tx, false).await?;
        let defaults = sqlx::query_as::<_, PlanDefaults>(
            "SELECT revision,rounds,interval_seconds,minimum_observation_seconds FROM quality_plan_defaults WHERE singleton",
        ).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(defaults)
    }

    pub async fn save_plan_defaults(&self, input: PlanDefaults) -> Result<PlanDefaults, Error> {
        if !(1..=20).contains(&input.rounds)
            || !(1..=86400).contains(&input.interval_seconds)
            || !(0..=604800).contains(&input.minimum_observation_seconds)
            || !(1..9007199254740991).contains(&input.revision)
        {
            return Err(Error::Invalid);
        }
        let mut tx = transaction(&self.pool).await?;
        let actor = self.actor(&mut tx, true).await?;
        let saved = sqlx::query_as::<_, PlanDefaults>(
            "UPDATE quality_plan_defaults SET rounds=$1,interval_seconds=$2,minimum_observation_seconds=$3,
             updated_by=$4,updated_at=clock_timestamp(),revision=revision+1 WHERE singleton AND revision=$5
             RETURNING revision,rounds,interval_seconds,minimum_observation_seconds",
        )
        .bind(input.rounds)
        .bind(input.interval_seconds)
        .bind(input.minimum_observation_seconds)
        .bind(actor)
        .bind(input.revision)
        .fetch_optional(&mut *tx).await?.ok_or(Error::Conflict)?;
        sqlx::query("INSERT INTO quality_plan_defaults_audit(revision,actor_id,rounds,interval_seconds,minimum_observation_seconds) VALUES($1,$2,$3,$4,$5)")
            .bind(saved.revision).bind(actor).bind(saved.rounds).bind(saved.interval_seconds)
            .bind(saved.minimum_observation_seconds).execute(&mut *tx).await?;
        self.actor(&mut tx, true).await?;
        tx.commit().await?;
        Ok(saved)
    }

    pub fn worker(pool: PgPool) -> Self {
        Self {
            pool,
            identity: None,
            artifact_policy: None,
            #[cfg(feature = "trusted-model-test")]
            delegation: None,
            claim_cursor: Arc::default(),
        }
    }
    pub fn authorized(pool: PgPool, identity: RequestIdentity) -> Self {
        Self {
            pool,
            identity: Some(identity),
            artifact_policy: None,
            #[cfg(feature = "trusted-model-test")]
            delegation: None,
            claim_cursor: Arc::default(),
        }
    }
    pub(crate) async fn actor(&self, conn: &mut PgConnection, write: bool) -> Result<i64, Error> {
        Ok(self
            .identity
            .as_ref()
            .ok_or(Error::Unauthenticated)?
            .installation(conn, write)
            .await?
            .id)
    }
    pub(crate) async fn scope(
        &self,
        conn: &mut PgConnection,
        key: &str,
        version: i64,
        write: bool,
    ) -> Result<(), Error> {
        let ids:Vec<i64>=sqlx::query_scalar("SELECT DISTINCT instance_id FROM quality_plan_scopes WHERE plan_key=$1 AND version=$2 AND instance_id IS NOT NULL ORDER BY instance_id")
            .bind(key).bind(version).fetch_all(&mut *conn).await?;
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        for id in ids {
            identity
                .instance(
                    conn,
                    id,
                    if write {
                        Permission::Configure
                    } else {
                        Permission::Read
                    },
                )
                .await?;
        }
        Ok(())
    }
    pub async fn save(&self, key: &str, input: SavePlan) -> Result<Value, Error> {
        if !api_manger_catalog::domain::valid_key(key) || input.expected_version < 0 {
            return Err(Error::Invalid);
        }
        input.spec.validate()?;
        let mut tx = transaction(&self.pool).await?;
        let actor = self.actor(&mut tx, true).await?;
        if input.expected_version > 0 {
            self.scope(&mut tx, key, input.expected_version, true)
                .await?;
        }
        // 先按实例 ID 加锁，再锁计划；与会话/实例基础模块的锁序一致。
        let mut scopes = Vec::new();
        for selection in &input.spec.selections {
            let group: Option<String> =
                sqlx::query_scalar("SELECT group_id FROM catalog_lines WHERE id=$1")
                    .bind(&selection.line_id)
                    .fetch_optional(&mut *tx)
                    .await?;
            if group.as_deref() != Some(selection.group_id.as_str()) {
                return Err(Error::Invalid);
            }
            let instance:Option<i64>=sqlx::query_scalar("SELECT v.instance_id FROM quality_targets t JOIN quality_target_versions v ON v.line_id=t.line_id AND v.version=t.current_version WHERE t.line_id=$1")
                .bind(&selection.line_id).fetch_optional(&mut *tx).await?.flatten();
            scopes.push((selection.line_id.clone(), instance));
        }
        let mut instances: Vec<_> = scopes.iter().filter_map(|(_, s)| *s).collect();
        instances.sort();
        instances.dedup();
        for id in instances {
            self.identity
                .as_ref()
                .ok_or(Error::Unauthenticated)?
                .instance(&mut tx, id, Permission::Configure)
                .await?;
        }
        if input.expected_version == 0 {
            let r=sqlx::query("INSERT INTO quality_plans(key,current_version,owner_id) VALUES($1,1,$2) ON CONFLICT DO NOTHING").bind(key).bind(actor).execute(&mut *tx).await?;
            if r.rows_affected() != 1 {
                return Err(Error::Conflict);
            }
        }
        let current: Option<i64> =
            sqlx::query_scalar("SELECT current_version FROM quality_plans WHERE key=$1 FOR UPDATE")
                .bind(key)
                .fetch_optional(&mut *tx)
                .await?;
        let current = current.ok_or(Error::NotFound)?;
        if input.expected_version > 0 && current != input.expected_version {
            return Err(Error::Conflict);
        }
        let version = input
            .expected_version
            .checked_add(1)
            .ok_or(Error::Invalid)?;
        sqlx::query("INSERT INTO quality_plan_versions(plan_key,version,spec) VALUES($1,$2,$3)")
            .bind(key)
            .bind(version)
            .bind(encode(&input.spec)?)
            .execute(&mut *tx)
            .await?;
        for (line, instance) in scopes {
            sqlx::query("INSERT INTO quality_plan_scopes(plan_key,version,line_id,instance_id) VALUES($1,$2,$3,$4)").bind(key).bind(version).bind(line).bind(instance).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE quality_plans SET current_version=$2,next_due_at=clock_timestamp() WHERE key=$1").bind(key).bind(version).execute(&mut *tx).await?;
        // 旧领取立即失效；迟到结果无法覆盖新证据，已预留请求仍保守计费。
        sqlx::query("UPDATE quality_jobs SET status='superseded',reason='plan_changed',fence=fence+1,lease_until=NULL WHERE plan_key=$1 AND status IN ('queued','running')").bind(key).execute(&mut *tx).await?;
        audit(&mut tx, actor, key, version, "save", key).await?;
        tx.commit().await?;
        Ok(json!({"key":key,"version":version,"spec":input.spec}))
    }
    pub async fn plan(&self, key: &str) -> Result<Value, Error> {
        let mut tx = transaction(&self.pool).await?;
        self.actor(&mut tx, false).await?;
        let row=sqlx::query("SELECT p.*,v.spec,v.created_at FROM quality_plans p JOIN quality_plan_versions v ON v.plan_key=p.key AND v.version=p.current_version WHERE p.key=$1").bind(key).fetch_optional(&mut *tx).await?.ok_or(Error::NotFound)?;
        self.scope(&mut tx, key, row.try_get("current_version")?, false)
            .await?;
        let value = json!({"key":key,"version":row.try_get::<i64,_>("current_version")?,"spec":row.try_get::<Value,_>("spec")?,"reserved":reserved(&row)?});
        tx.commit().await?;
        Ok(value)
    }
    /// 上限 100，按稳定键游标；每个返回项独立校验范围。
    pub async fn plans(&self, after: &str) -> Result<Value, Error> {
        let mut tx = transaction(&self.pool).await?;
        self.actor(&mut tx, false).await?;
        let rows = sqlx::query(
            "SELECT key,current_version FROM quality_plans WHERE key>$1 ORDER BY key LIMIT 100",
        )
        .bind(after)
        .fetch_all(&mut *tx)
        .await?;
        let mut items = Vec::new();
        let mut next = None;
        for row in rows {
            let key: String = row.try_get("key")?;
            let version: i64 = row.try_get("current_version")?;
            next = Some(key.clone());
            match self.scope(&mut tx, &key, version, false).await {
                Ok(()) => items.push(json!({"key":key,"version":version})),
                Err(Error::Forbidden) => {}
                Err(e) => return Err(e),
            }
        }
        tx.commit().await?;
        Ok(json!({"items":items,"next_after":next,"limit":100}))
    }
    /// An intake click authorizes only the named line, never siblings or a periodic run.
    pub async fn intake_trial(
        &self,
        conn: &mut PgConnection,
        key: &str,
        version: i64,
        line: &str,
        group: &str,
        model: &str,
    ) -> Result<Value, Error> {
        let actor = self.actor(conn, true).await?;
        self.scope(conn, key, version, true).await?;
        let (current, spec) = lock_plan(conn, key).await?;
        if current != version
            || !spec.enabled
            || spec.periodic_seconds.is_some()
            || spec.rounds < 2
            || spec.selections.len() != 1
            || spec.selections[0].line_id != line
            || spec.selections[0].group_id != group
        {
            return Ok(json!({"blocked":"plan_scope_changed"}));
        }
        let Some(target) = load_target(conn, line).await? else {
            return Ok(json!({"blocked":"target_not_registered"}));
        };
        if target.source != Source::AuthorizedTrial
            || target.binding.expected_model != model
            || target.binding.group_id != group
            || !snapshot_in_scope(conn, key, version, line, &target).await?
            || !crate::worker::worker_authority(conn, actor, target.instance_id).await?
            || !crate::worker::credential_authority(conn, actor, &target).await?
        {
            return Ok(json!({"blocked":"trial_not_authorized"}));
        }
        if let Some(reason) = current_target(conn, &target, false).await? {
            return Ok(json!({"blocked":reason}));
        }
        let operation_key = format!("intake:{}", version);
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM quality_operations WHERE plan_key=$1 AND operation_key=$2)",
        )
        .bind(key)
        .bind(&operation_key)
        .fetch_one(&mut *conn)
        .await?;
        if exists {
            return Err(Error::Conflict);
        }
        let op = enqueue_on(conn, key, version, &spec, &operation_key, actor, false).await?;
        audit(conn, actor, key, version, "enqueue", &op).await?;
        let job: String =
            sqlx::query_scalar("SELECT id FROM quality_jobs WHERE operation_id=$1 AND line_id=$2")
                .bind(op)
                .bind(line)
                .fetch_one(conn)
                .await?;
        Ok(json!({"job_id":job}))
    }

    pub async fn enqueue(&self, key: &str, input: Enqueue) -> Result<Value, Error> {
        if input.operation_key.starts_with("intake:") {
            return Err(Error::Invalid);
        }
        if !text(&input.operation_key) || input.operation_key.starts_with("periodic:") {
            return Err(Error::Invalid);
        }
        let mut tx = transaction(&self.pool).await?;
        let actor = self.actor(&mut tx, true).await?;
        self.scope(&mut tx, key, input.expected_version, true)
            .await?;
        let (version, spec) = lock_plan(&mut tx, key).await?;
        if version != input.expected_version {
            return Err(Error::Conflict);
        }
        let id = enqueue_on(
            &mut tx,
            key,
            version,
            &spec,
            &input.operation_key,
            actor,
            false,
        )
        .await?;
        audit(&mut tx, actor, key, version, "enqueue", &id).await?;
        let value = operation_on(&mut tx, &id).await?;
        tx.commit().await?;
        Ok(value)
    }
    pub async fn job(&self, id: &str) -> Result<Value, Error> {
        let mut tx = transaction(&self.pool).await?;
        self.actor(&mut tx, false).await?;
        let row = sqlx::query("SELECT * FROM quality_jobs WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::NotFound)?;
        self.scope(
            &mut tx,
            row.try_get("plan_key")?,
            row.try_get("plan_version")?,
            false,
        )
        .await?;
        let value = job_value(&mut tx, &row).await?;
        tx.commit().await?;
        Ok(value)
    }
    pub async fn cancel(&self, id: &str, input: Cancel) -> Result<Value, Error> {
        let mut tx = transaction(&self.pool).await?;
        let actor = self.actor(&mut tx, true).await?;
        let row = sqlx::query("SELECT plan_key,plan_version FROM quality_jobs WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::NotFound)?;
        let key: String = row.try_get("plan_key")?;
        let version: i64 = row.try_get("plan_version")?;
        self.scope(&mut tx, &key, version, true).await?;
        lock_plan(&mut tx, &key).await?;
        let row=sqlx::query("UPDATE quality_jobs SET status='cancelled',reason='administrator_cancelled',fence=fence+1,lease_until=NULL WHERE id=$1 AND fence=$2 AND status IN ('queued','running') RETURNING *").bind(id).bind(input.expected_fence).fetch_optional(&mut *tx).await?.ok_or(Error::Conflict)?;
        audit(&mut tx, actor, &key, version, "cancel", id).await?;
        let value = job_value(&mut tx, &row).await?;
        tx.commit().await?;
        Ok(value)
    }
    pub async fn history(&self, key: &str, query: History) -> Result<Value, Error> {
        query.validate()?;
        let mut tx = transaction(&self.pool).await?;
        self.actor(&mut tx, false).await?;
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM quality_plan_versions WHERE plan_key=$1)",
        )
        .bind(key)
        .fetch_one(&mut *tx)
        .await?;
        if !exists {
            return Err(Error::NotFound);
        }
        if query.site_id.is_some() {
            // 渠道参数不能绕过撤权版本，也不能按错误/空页探测其站点归属。
            // 先按实例 ID 加锁，再读取目录；仅取去重实例，不加载全部历史版本。
            let instances: Vec<i64> = sqlx::query_scalar(
                "SELECT DISTINCT instance_id FROM quality_plan_scopes WHERE plan_key=$1 AND instance_id IS NOT NULL ORDER BY instance_id",
            )
            .bind(key)
            .fetch_all(&mut *tx)
            .await?;
            let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
            for instance in instances {
                identity
                    .instance(&mut tx, instance, Permission::Read)
                    .await?;
            }
        }
        // 保留逐行版本门禁；无渠道参数时仍只鉴权实际返回的最多 100 项。
        let rows = sqlx::query(history::QUERY)
            .bind(key)
            .bind(query.after.unwrap_or(0))
            .bind(query.from)
            .bind(query.until)
            .bind(query.source.map(Source::as_str))
            .bind(query.limit.unwrap_or(50))
            .bind(&query.site_id)
            .fetch_all(&mut *tx)
            .await?;
        let mut items = Vec::new();
        let mut next = None;
        for row in rows {
            self.scope(&mut tx, key, row.try_get("plan_version")?, false)
                .await?;
            let id: i64 = row.try_get("id")?;
            next = Some(id);
            let snapshot = scoped_snapshot(
                &mut tx,
                key,
                row.try_get("plan_version")?,
                row.try_get("line_id")?,
                Some(row.try_get("snapshot")?),
            )
            .await?;
            let (snapshot, source, evidence, catalog) = match snapshot {
                Some(snapshot) => {
                    let catalog = history::catalog(&mut tx, &snapshot).await?;
                    (
                        crate::presentation::snapshot(&snapshot),
                        json!(snapshot.source),
                        crate::presentation::evidence(
                            &row.try_get::<Value, _>("evidence")?,
                            &snapshot,
                        ),
                        catalog,
                    )
                }
                None => (Value::Null, Value::Null, Value::Null, Value::Null),
            };
            let outcome = if snapshot.is_null() {
                "insufficient_evidence"
            } else {
                row.try_get::<&str, _>("outcome")?
            };
            items.push(json!({"id":id,"job_id":row.try_get::<String,_>("job_id")?,"line_id":row.try_get::<String,_>("line_id")?,"round":row.try_get::<i32,_>("round")?,"source":source,"outcome":outcome,"snapshot":snapshot,"evidence":evidence,"catalog":catalog,"recorded_at":row.try_get::<chrono::DateTime<Utc>,_>("recorded_at")?}));
        }
        tx.commit().await?;
        Ok(json!({"items":items,"next_after":next,"limit":query.limit.unwrap_or(50)}))
    }
    pub async fn operation(&self, id: &str) -> Result<Value, Error> {
        let mut tx = transaction(&self.pool).await?;
        self.actor(&mut tx, false).await?;
        let row = sqlx::query("SELECT plan_key,plan_version FROM quality_operations WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::NotFound)?;
        self.scope(
            &mut tx,
            row.try_get("plan_key")?,
            row.try_get("plan_version")?,
            false,
        )
        .await?;
        let value = operation_on(&mut tx, id).await?;
        tx.commit().await?;
        Ok(value)
    }
    /// #4 的只读候选接口；返回待确认，不执行批准或同步。
    pub async fn candidate(&self, id: &str) -> Result<Value, Error> {
        let mut result = self.candidate_for_approval(id).await?;
        if !result["candidate"].is_null() {
            let snapshot: TargetSnapshot = decode(result["candidate"]["snapshot"].clone())?;
            result["candidate"]["snapshot"] = crate::presentation::snapshot(&snapshot);
        }
        Ok(result)
    }
    /// 仅服务端审批调用；内部版本引用不得直接映射到浏览器响应。
    pub async fn candidate_for_approval(&self, id: &str) -> Result<Value, Error> {
        let mut tx = transaction(&self.pool).await?;
        self.actor(&mut tx, false).await?;
        let result = Self::review_candidate(&mut tx, id, Some(self)).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn intake_evidence(
        conn: &mut PgConnection,
        id: &str,
        owner: i64,
    ) -> Result<Value, Error> {
        let owned: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM intake_trials t JOIN quality_jobs j ON j.id=t.job_id AND j.line_id=t.line_id AND j.plan_key=t.plan_key AND j.plan_version=t.plan_version JOIN quality_operations o ON o.id=j.operation_id AND o.actor_id=t.actor_id WHERE t.job_id=$1 AND t.actor_id=$2 AND t.stopped_at IS NULL AND j.status='completed' AND j.reason='rounds_completed' AND NOT EXISTS(SELECT FROM quality_jobs newer WHERE newer.line_id=j.line_id AND newer.plan_key=j.plan_key AND newer.created_at>=j.created_at AND newer.id<>j.id))")
            .bind(id).bind(owner).fetch_one(&mut *conn).await?;
        if !owned {
            return Err(Error::Forbidden);
        }
        Self::review_candidate(conn, id, None).await
    }

    async fn review_candidate(
        tx: &mut PgConnection,
        id: &str,
        reader: Option<&Self>,
    ) -> Result<Value, Error> {
        let row = sqlx::query("SELECT * FROM quality_jobs WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::NotFound)?;
        let key: String = row.try_get("plan_key")?;
        let version: i64 = row.try_get("plan_version")?;
        if let Some(service) = reader {
            service.scope(tx, &key, version, false).await?;
        }
        let snapshot = scoped_snapshot(
            tx,
            &key,
            version,
            row.try_get("line_id")?,
            row.try_get("snapshot")?,
        )
        .await?;
        if snapshot.is_none() && row.try_get::<Option<Value>, _>("snapshot")?.is_some() {
            return Ok(json!({"status":"scope_changed","candidate":null,"automatic_sync":false}));
        }
        let actor: i64 = sqlx::query_scalar("SELECT actor_id FROM quality_operations WHERE id=$1")
            .bind(row.try_get::<String, _>("operation_id")?)
            .fetch_one(&mut *tx)
            .await?;
        let authority = crate::worker::worker_authority(
            tx,
            actor,
            snapshot.as_ref().and_then(|s| s.instance_id),
        )
        .await?;
        let authority = if let Some(snapshot) = &snapshot {
            authority && crate::worker::credential_authority(tx, actor, snapshot).await?
        } else {
            false
        };
        let (current, spec) = lock_plan(tx, &key).await?;
        let mut reason = "insufficient_evidence";
        let mut evidence_ids = Vec::new();
        if let Some(snapshot) = snapshot {
            if snapshot.source != Source::AuthorizedTrial {
                reason = "synthetic_evidence";
            } else if !authority {
                reason = "scope_revoked";
            } else if current != version || !spec.enabled {
                reason = "plan_changed";
            } else if let Some(blocked) = current_target(tx, &snapshot, false).await? {
                reason = blocked;
            } else if spec.selections.iter().any(|s| {
                s.line_id == snapshot.binding.line_id
                    && s.checks.iter().any(|c| {
                        matches!(
                            c.kind,
                            api_manger_quality::CheckKind::HtmlDrawing
                                | api_manger_quality::CheckKind::ImageGeneration
                        )
                    })
            }) {
                // 当前尚无受信独立作品复核端口，不能借助其它通过项签发资格。
                reason = "manual_review_required";
            } else if row.try_get::<&str, _>("status")? == "completed" && spec.rounds >= 2 {
                // 额外取一条哨兵，防止最多二十轮的计划隐藏多余轮次；查询仍有界。
                let rounds=sqlx::query("SELECT id,round,evidence,source,outcome,snapshot FROM quality_rounds WHERE job_id=$1 ORDER BY round LIMIT 21").bind(id).fetch_all(&mut *tx).await?;
                let evidence = rounds
                    .iter()
                    .map(|round| {
                        Ok(candidate_evidence::CandidateRound {
                            number: round.try_get("round")?,
                            source: round.try_get("source")?,
                            outcome: round.try_get("outcome")?,
                            snapshot: round.try_get("snapshot")?,
                            evidence: round.try_get("evidence")?,
                        })
                    })
                    .collect::<Result<Vec<_>, Error>>()?;
                if candidate_evidence::eligible(
                    &spec,
                    &key,
                    version,
                    row.try_get("line_id")?,
                    &row.try_get::<Value, _>("snapshot")?,
                    &evidence,
                ) {
                    evidence_ids = rounds
                        .iter()
                        .map(|r| r.try_get::<i64, _>("id"))
                        .collect::<Result<Vec<_>, _>>()?;
                    reason = "pending_confirmation";
                }
            }
        }
        let qualifies = reason == "pending_confirmation";
        let proof = if qualifies {
            json!({"job_id":id,"line_id":row.try_get::<String,_>("line_id")?,"plan_key":key,"plan_version":version,"rule_version":RULE_VERSION,"evidence_ids":evidence_ids,"snapshot":row.try_get::<Value,_>("snapshot")?,"automatic_sync":false})
        } else {
            Value::Null
        };
        Ok(json!({"status":reason,"candidate":proof,"automatic_sync":false}))
    }
}

pub(crate) async fn lock_plan(
    conn: &mut PgConnection,
    key: &str,
) -> Result<(i64, PlanSpec), Error> {
    let row=sqlx::query("SELECT p.current_version,v.spec FROM quality_plans p JOIN quality_plan_versions v ON v.plan_key=p.key AND v.version=p.current_version WHERE p.key=$1 FOR UPDATE OF p").bind(key).fetch_optional(conn).await?.ok_or(Error::NotFound)?;
    Ok((
        row.try_get("current_version")?,
        decode(row.try_get("spec")?)?,
    ))
}
pub(crate) async fn enqueue_on(
    conn: &mut PgConnection,
    key: &str,
    version: i64,
    spec: &PlanSpec,
    operation_key: &str,
    actor: i64,
    periodic: bool,
) -> Result<String, Error> {
    if let Some(row)=sqlx::query("SELECT id,plan_version,periodic FROM quality_operations WHERE plan_key=$1 AND operation_key=$2").bind(key).bind(operation_key).fetch_optional(&mut *conn).await? {
        if row.try_get::<i64,_>("plan_version")?!=version || row.try_get::<bool,_>("periodic")?!=periodic {return Err(Error::Conflict)}
        return Ok(row.try_get("id")?);
    }
    let id:String=sqlx::query_scalar("INSERT INTO quality_operations(plan_key,plan_version,operation_key,actor_id,periodic) VALUES($1,$2,$3,$4,$5) RETURNING id")
        .bind(key).bind(version).bind(operation_key).bind(actor).bind(periodic).fetch_one(&mut *conn).await?;
    for selection in &spec.selections {
        let unresolved = unresolved_on(conn, key, &selection.line_id, "").await?;
        let mut snapshot = load_target(conn, &selection.line_id).await?;
        let scope_changed = if let Some(snapshot) = &snapshot {
            !snapshot_in_scope(conn, key, version, &selection.line_id, snapshot).await?
        } else {
            false
        };
        if scope_changed {
            snapshot = None;
        }
        let block = if scope_changed {
            Some("scope_changed")
        } else if unresolved {
            Some("prior_unknown")
        } else if !spec.enabled {
            Some("plan_disabled")
        } else if let Some(snapshot) = &snapshot {
            current_target(conn, snapshot, periodic).await?
        } else {
            Some("target_not_registered")
        };
        sqlx::query("INSERT INTO quality_jobs(operation_id,plan_key,plan_version,line_id,target_version,snapshot,status,reason) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(&id).bind(key).bind(version).bind(&selection.line_id).bind(snapshot.as_ref().map(|s|s.registration_version)).bind(snapshot.as_ref().map(encode).transpose()?)
            .bind(if block.is_some(){"blocked"}else{"queued"}).bind(block.unwrap_or("scheduled")).execute(&mut *conn).await?;
    }
    // 仅新定时操作记录排队命令，与作业及调度到期更新同事务；阻断回执不代表出站。
    // 同键复用已在上方返回，不能回填旧操作；手动入口保留原有命令重放审计。
    if periodic {
        audit(conn, actor, key, version, "enqueue", &id).await?;
    }
    Ok(id)
}
pub(crate) async fn load_target(
    conn: &mut PgConnection,
    line: &str,
) -> Result<Option<TargetSnapshot>, Error> {
    let row=sqlx::query("SELECT v.snapshot,v.instance_id,v.version,v.expires_at FROM quality_targets t JOIN quality_target_versions v ON v.line_id=t.line_id AND v.version=t.current_version WHERE t.line_id=$1 FOR SHARE OF t,v").bind(line).fetch_optional(conn).await?;
    row.map(|row| {
        let s: TargetSnapshot = decode(row.try_get("snapshot")?)?;
        if s.registration_version != row.try_get::<i64, _>("version")?
            || s.instance_id != row.try_get::<Option<i64>, _>("instance_id")?
            || s.binding.line_id != line
            || s.expires_at != row.try_get::<chrono::DateTime<Utc>, _>("expires_at")?
        {
            return Err(Error::Unavailable);
        }
        Ok(s)
    })
    .transpose()
}
pub(crate) async fn current_target(
    conn: &mut PgConnection,
    snapshot: &TargetSnapshot,
    periodic: bool,
) -> Result<Option<&'static str>, Error> {
    if let Some(reason) = snapshot.blocked(periodic, Utc::now()) {
        return Ok(Some(reason));
    }
    let current = load_target(conn, &snapshot.binding.line_id).await?;
    if current.as_ref() != Some(snapshot) {
        return Ok(Some("registration_changed"));
    }
    let row=sqlx::query("SELECT l.version line_version,l.group_id,l.current_quote_id,l.listed,g.version classification_version,g.listed group_listed,s.id site_id,s.version site_version,s.collected,s.review_required,s.authorization_state,q.rank_ready,q.rank_multiplier IS NOT NULL AND q.rank_multiplier>0 AS quote_positive,q.currency,q.billing_unit,q.checked_at,q.valid_until FROM catalog_lines l JOIN catalog_groups g ON g.id=l.group_id JOIN catalog_sites s ON s.id=g.site_id LEFT JOIN catalog_quotes q ON q.id=l.current_quote_id WHERE l.id=$1 FOR SHARE OF l,g,s")
        .bind(&snapshot.binding.line_id).fetch_optional(conn).await?.ok_or(Error::NotFound)?;
    if row.try_get::<i64, _>("site_version")? != snapshot.site_version
        || row.try_get::<i64, _>("line_version")? != snapshot.line_version
        || row.try_get::<i64, _>("classification_version")? != snapshot.classification_version
        || row.try_get::<&str, _>("group_id")? != snapshot.binding.group_id
        || row.try_get::<&str, _>("site_id")? != snapshot.site_id
    {
        return Ok(Some("catalog_changed"));
    }
    if !row.try_get::<bool, _>("listed")?
        || !row.try_get::<bool, _>("group_listed")?
        || !row.try_get::<bool, _>("collected")?
        || row.try_get::<bool, _>("review_required")?
        || row.try_get::<&str, _>("authorization_state")? != "authorized"
    {
        return Ok(Some("authorization_denied"));
    }
    if row.try_get::<Option<&str>, _>("current_quote_id")? != Some(snapshot.quote_id.as_str())
        || row.try_get::<Option<bool>, _>("rank_ready")? != Some(true)
        || !row.try_get::<bool, _>("quote_positive")?
        || row.try_get::<Option<&str>, _>("currency")? != Some("CNY")
        || row.try_get::<Option<&str>, _>("billing_unit")? != Some("token_reference")
        || row
            .try_get::<Option<chrono::DateTime<Utc>>, _>("checked_at")?
            .is_none_or(|checked_at| checked_at > Utc::now())
        || row
            .try_get::<Option<chrono::DateTime<Utc>>, _>("valid_until")?
            .is_none_or(|v| v <= Utc::now())
    {
        return Ok(Some("quote_unverified"));
    }
    Ok(None)
}
pub(crate) fn reserved(row: &sqlx::postgres::PgRow) -> Result<Budget, Error> {
    Ok(Budget {
        requests: row.try_get("requests_reserved")?,
        tokens: row.try_get("tokens_reserved")?,
        cost_micros_cny: row.try_get("cost_reserved")?,
    })
}
async fn job_value(conn: &mut PgConnection, row: &sqlx::postgres::PgRow) -> Result<Value, Error> {
    let snapshot = scoped_snapshot(
        conn,
        row.try_get("plan_key")?,
        row.try_get("plan_version")?,
        row.try_get("line_id")?,
        row.try_get("snapshot")?,
    )
    .await?;
    Ok(
        json!({"id":row.try_get::<String,_>("id")?,"plan_key":row.try_get::<String,_>("plan_key")?,"plan_version":row.try_get::<i64,_>("plan_version")?,"line_id":row.try_get::<String,_>("line_id")?,"round":row.try_get::<i32,_>("round")?,"status":row.try_get::<String,_>("status")?,"reason":row.try_get::<String,_>("reason")?,"fence":row.try_get::<i64,_>("fence")?,"snapshot":snapshot.as_ref().map(crate::presentation::snapshot),"reserved":reserved(row)?}),
    )
}
async fn operation_on(conn: &mut PgConnection, id: &str) -> Result<Value, Error> {
    let rows =
        sqlx::query("SELECT * FROM quality_jobs WHERE operation_id=$1 ORDER BY line_id LIMIT 32")
            .bind(id)
            .fetch_all(&mut *conn)
            .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push(job_value(conn, &row).await?);
    }
    Ok(json!({"id":id,"type":"formal_quality","items":items}))
}

pub(crate) async fn snapshot_in_scope(
    conn: &mut PgConnection,
    key: &str,
    version: i64,
    line: &str,
    snapshot: &TargetSnapshot,
) -> Result<bool, Error> {
    let row=sqlx::query("SELECT s.instance_id,v.spec FROM quality_plan_scopes s JOIN quality_plan_versions v ON v.plan_key=s.plan_key AND v.version=s.version WHERE s.plan_key=$1 AND s.version=$2 AND s.line_id=$3")
        .bind(key).bind(version).bind(line).fetch_optional(conn).await?;
    let Some(row) = row else { return Ok(false) };
    let spec: PlanSpec = decode(row.try_get("spec")?)?;
    Ok(
        snapshot.instance_id == row.try_get::<Option<i64>, _>("instance_id")?
            && snapshot.binding.line_id == line
            && spec
                .selections
                .iter()
                .any(|s| s.line_id == line && s.group_id == snapshot.binding.group_id),
    )
}

async fn scoped_snapshot(
    conn: &mut PgConnection,
    key: &str,
    version: i64,
    line: &str,
    value: Option<Value>,
) -> Result<Option<TargetSnapshot>, Error> {
    let Some(value) = value else { return Ok(None) };
    let snapshot: TargetSnapshot = decode(value)?;
    if snapshot_in_scope(conn, key, version, line, &snapshot).await? {
        Ok(Some(snapshot))
    } else {
        Ok(None)
    }
}

/// 调用方须持有稳定计划行锁，保证未知提交、请求意图和新发送的先后顺序。
/// 终止/改版后无完整轮证据的请求意图仍未对账，不能靠换状态或版本消除。
pub(crate) async fn unresolved_on(
    conn: &mut PgConnection,
    key: &str,
    line: &str,
    except: &str,
) -> Result<bool, Error> {
    let query = format!(
        "SELECT EXISTS(SELECT 1 FROM quality_jobs j WHERE j.plan_key=$1 AND j.line_id=$2 AND j.id<>$3 AND (j.status='unknown' OR (j.status NOT IN ('queued','running') AND {UNACCOUNTED_INTENT})))"
    );
    Ok(sqlx::query_scalar(&query)
        .bind(key)
        .bind(line)
        .bind(except)
        .fetch_one(conn)
        .await?)
}

// 已有轮记录不是结算证明：精确轮/栅栏和唯一同名 attempted 样本必须逐项对应。
// 历史 JSON 若缺失、类型不对或重复样本，保守保留意图，不向 HTTP 暴露其它计划。
const UNACCOUNTED_INTENT: &str = r#"
EXISTS (
    SELECT 1 FROM quality_requests r
    WHERE r.job_id=j.id AND NOT EXISTS (
        SELECT 1 FROM quality_rounds e
        WHERE e.job_id=r.job_id AND e.round=r.round AND e.fence=r.fence
          AND (
            SELECT count(*)=1 AND bool_and(
                s->'request_attempted'='true'::jsonb
                AND jsonb_typeof(s->'http_status')='number'
                AND jsonb_typeof(s->'request_started_at_ms')='number'
                AND jsonb_typeof(s->'request_ended_at_ms')='number'
                AND s->'request_ended_at_ms' >= s->'request_started_at_ms'
                AND s->>'reason' NOT IN ('timeout','request_error','upstream_error','incomplete_response','response_too_large')
            )
            FROM jsonb_array_elements(CASE WHEN jsonb_typeof(e.evidence->'checks')='array' THEN e.evidence->'checks' ELSE '[]'::jsonb END) c
            CROSS JOIN LATERAL jsonb_array_elements(CASE WHEN jsonb_typeof(c->'samples')='array' THEN c->'samples' ELSE '[]'::jsonb END) s
            WHERE s->>'sample_id'=r.sample_key
          )
    )
)
"#;

#[cfg(feature = "trusted-model-test")]
pub(crate) async fn delegated_unresolved_on(
    conn: &mut PgConnection,
    claim: &crate::worker::Claim,
) -> Result<bool, Error> {
    // 目标登记版本不可变且包含完整实例/模型身份；不能按 URL 或显示名称扩散范围。
    // 与同身份的其它委托发送串行，检查任何状态下尚未有确证的已提交意图。
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(jsonb_build_array($1::text,$2::bigint)::text,170317))")
        .bind(&claim.snapshot.binding.line_id).bind(claim.snapshot.registration_version).execute(&mut *conn).await?;
    let query = format!(
        "SELECT EXISTS(SELECT 1 FROM quality_jobs j WHERE j.line_id=$1 AND j.target_version=$2 AND j.id<>$3 AND (j.status='unknown' OR {UNACCOUNTED_INTENT}))"
    );
    Ok(sqlx::query_scalar(&query)
        .bind(&claim.snapshot.binding.line_id)
        .bind(claim.snapshot.registration_version)
        .bind(&claim.id)
        .fetch_one(conn)
        .await?)
}

async fn audit(
    conn: &mut PgConnection,
    actor: i64,
    key: &str,
    version: i64,
    operation: &str,
    resource: &str,
) -> Result<(), Error> {
    sqlx::query("INSERT INTO quality_audit(actor_id,plan_key,version,operation,resource_id) VALUES($1,$2,$3,$4,$5)").bind(actor).bind(key).bind(version).bind(operation).bind(resource).execute(conn).await?;
    Ok(())
}

#[cfg(all(test, feature = "postgres-integration"))]
mod periodic_audit_tests {
    use super::*;

    #[tokio::test]
    async fn same_periodic_operation_key_replay_does_not_append_audit_or_jobs() {
        let pool = api_manger_runtime::DatabaseConfig::from_env()
            .expect("仅隔离 PostgreSQL 执行；本地只编译和列名")
            .pool();
        let mut tx = transaction(&pool).await.unwrap();
        let schema = format!("periodic_audit_replay_{}", std::process::id());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(&format!("SET LOCAL search_path TO {schema}"))
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::migrate!("../../migrations")
            .run(&mut *tx)
            .await
            .unwrap();
        let actor: i64 = sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) VALUES('replay-owner','fixture-only','administrator') RETURNING id")
            .fetch_one(&mut *tx).await.unwrap();
        sqlx::raw_sql("INSERT INTO catalog_sites(id,name,entry_url,collected,authorization_state) VALUES('site','合成站点','https://fixture.invalid',true,'authorized');
            INSERT INTO catalog_groups(id,site_id,upstream_key,name,listed,category_key) VALUES('group','site','group','合成组',true,'codex');
            INSERT INTO catalog_lines(id,group_id,model_key,model_name,listed) VALUES('line','group','model','合成模型',true);")
            .execute(&mut *tx).await.unwrap();
        let spec: PlanSpec = decode(json!({
            "name":"固定键重放", "enabled":true,
            "selections":[{"line_id":"line", "group_id":"group", "checks":[{
                "kind":"availability", "required":true, "samples":1, "minimum_samples":1
            }]}],
            "rounds":1, "interval_seconds":1, "minimum_observation_seconds":0,
            "sample_observation_ms":0, "periodic_seconds":60, "maximum_concurrency":1,
            "round_requests":1, "round_timeout_seconds":5, "request_timeout_seconds":1,
            "line_budget":{"requests":1,"tokens":4096,"cost_micros_cny":1},
            "plan_budget":{"requests":1,"tokens":4096,"cost_micros_cny":1},
            "cache_policy":null
        }))
        .unwrap();
        spec.validate().unwrap();
        sqlx::query("INSERT INTO quality_plans(key,current_version,owner_id) VALUES('plan',1,$1)")
            .bind(actor)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("INSERT INTO quality_plan_versions(plan_key,version,spec) VALUES('plan',1,$1)")
            .bind(encode(&spec).unwrap())
            .execute(&mut *tx)
            .await
            .unwrap();
        lock_plan(&mut tx, "plan").await.unwrap();
        // 直接复用调度所调用的事务函数与固定键，不受系统时钟换桶影响。
        let id = enqueue_on(&mut tx, "plan", 1, &spec, "periodic:1:42", actor, true)
            .await
            .unwrap();
        let replay = enqueue_on(&mut tx, "plan", 1, &spec, "periodic:1:42", actor, true)
            .await
            .unwrap();
        assert_eq!(id, replay);
        let counts: (i64, i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM quality_operations),(SELECT count(*) FROM quality_jobs),(SELECT count(*) FROM quality_audit)")
            .fetch_one(&mut *tx).await.unwrap();
        assert_eq!(counts, (1, 1, 1));
        let audit: (i64, String, i64, String, String) = sqlx::query_as(
            "SELECT actor_id,plan_key,version,operation,resource_id FROM quality_audit",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(audit, (actor, "plan".into(), 1, "enqueue".into(), id));
        // 模拟没有可靠排队审计的历史定时操作；复用也不能替旧命令补造事件。
        sqlx::query("INSERT INTO quality_operations(id,plan_key,plan_version,operation_key,actor_id,periodic) VALUES('old-operation','plan',1,'periodic:1:41',$1,true)")
            .bind(actor).execute(&mut *tx).await.unwrap();
        sqlx::query("INSERT INTO quality_jobs(operation_id,plan_key,plan_version,line_id,status,reason) VALUES('old-operation','plan',1,'line','blocked','target_not_registered')")
            .execute(&mut *tx).await.unwrap();
        assert_eq!(
            enqueue_on(&mut tx, "plan", 1, &spec, "periodic:1:41", actor, true)
                .await
                .unwrap(),
            "old-operation"
        );
        let counts: (i64, i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM quality_operations),(SELECT count(*) FROM quality_jobs),(SELECT count(*) FROM quality_audit)")
            .fetch_one(&mut *tx).await.unwrap();
        assert_eq!(counts, (2, 2, 1));
        // 整个 schema、迁移及夹具都随外层事务回滚。
        tx.rollback().await.unwrap();
        pool.close().await;
    }
}
