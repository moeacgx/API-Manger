//! 仅供隔离合成数据库的事务服务；正式产品没有路由或命令入口。
use super::*;
use api_manger_access::{Permission, Role, authorization::RequestIdentity};
use api_manger_intake::postgres::migration as intake_migration;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Row};
#[path = "rules.rs"]
mod rules;
pub use rules::{IsolatedFixtureRegisteredGroups, RegisteredGroup, RegisteredGroups};

#[derive(Clone)]
pub struct IsolatedMigration {
    pool: PgPool,
    identity: RequestIdentity,
    scope: String,
    groups: Option<std::sync::Arc<dyn RegisteredGroups>>,
}

#[derive(Debug, Serialize)]
pub struct Preview {
    pub id: String,
    pub plan_id: String,
    pub scope: String,
    pub control_version: i64,
    pub items: Vec<PlannedItem>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackItem {
    pub key: String,
    pub reason: Option<String>,
    pub object_ref: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct RollbackPreview {
    pub id: String,
    pub items: Vec<RollbackItem>,
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|_| Error::Database)
}

impl IsolatedMigration {
    pub fn new(pool: PgPool, identity: RequestIdentity, scope: String) -> Self {
        Self {
            pool,
            identity,
            scope,
            groups: None,
        }
    }

    async fn tx(&self) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, Error> {
        if !matches!(
            self.pool.connect_options().get_host(),
            "127.0.0.1" | "::1" | "localhost"
        ) {
            return Err(Error::Forbidden);
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await?;
        let database: String = sqlx::query_scalar("SELECT current_database()")
            .fetch_one(&mut *tx)
            .await?;
        if database != "migration_ledger_fixture" {
            return Err(Error::Forbidden);
        }
        Ok(tx)
    }

    async fn guard(
        &self,
        conn: &mut PgConnection,
        require_enabled: bool,
        version: Option<i64>,
    ) -> Result<(i64, i64), Error> {
        let actor = self.identity.lock(conn).await?;
        if actor.role != Role::Administrator {
            return Err(Error::Forbidden);
        }
        let row = sqlx::query("SELECT instance_id,enabled,version FROM legacy_migration_controls WHERE scope=$1 FOR SHARE")
            .bind(&self.scope).fetch_optional(&mut *conn).await?.ok_or(Error::Forbidden)?;
        let current: i64 = row.try_get("version")?;
        let allowed = self.identity.instances(conn, Permission::Configure).await?;
        if !allowed.contains(&row.try_get::<i64, _>("instance_id")?) {
            return Err(Error::Forbidden);
        }
        if require_enabled && !row.try_get::<bool, _>("enabled")? {
            return Err(Error::Disabled);
        }
        if version.is_some_and(|v| v != current) {
            return Err(Error::Conflict);
        }
        let applied: Vec<(i64, Vec<u8>, bool)> = sqlx::query_as(
            "SELECT version,checksum,success FROM _sqlx_migrations ORDER BY version FOR SHARE",
        )
        .fetch_all(&mut *conn)
        .await?;
        if !contract::matches(&applied) {
            return Err(Error::Conflict);
        }
        Ok((actor.id, current))
    }

    fn synthetic(input: &[u8]) -> Result<(), Error> {
        fn visit(value: &Value) -> Result<(), Error> {
            match value {
                Value::Object(fields) => {
                    for (key, child) in fields {
                        if key.to_ascii_lowercase().contains("url")
                            && let Some(raw) = child.as_str()
                        {
                            let url = url::Url::parse(raw).map_err(|_| Error::Input)?;
                            if !matches!(url.scheme(), "http" | "https")
                                || !url
                                    .host_str()
                                    .is_some_and(|host| host.ends_with(".invalid"))
                            {
                                return Err(Error::Forbidden);
                            }
                        }
                        visit(child)?;
                    }
                }
                Value::Array(values) => {
                    for child in values {
                        visit(child)?;
                    }
                }
                _ => {}
            }
            Ok(())
        }
        let value: Value = serde_json::from_slice(input).map_err(|_| Error::Input)?;
        visit(&value)
    }

    async fn preview_on(
        &self,
        conn: &mut PgConnection,
        mut plan: Plan,
        version: i64,
    ) -> Result<Preview, Error> {
        sqlx::query("SELECT pg_advisory_xact_lock(20002)")
            .execute(&mut *conn)
            .await?;
        for item in &mut plan.items {
            if let Some(rule) = &item.rule {
                let (state, reason) = self.rule_preview(conn, rule).await?;
                item.expected = Some(state);
                item.reason = reason;
            }
            if let Some(draft) = &item.draft {
                item.expected = draft.state(conn).await?;
                if let Some(reason) = draft.conflict(conn).await? {
                    item.reason = Some(reason.into());
                }
            }
        }
        let id = hash(&(&plan, version, SCHEMA_VERSION));
        Ok(Preview {
            id,
            plan_id: plan.plan_id,
            scope: plan.scope,
            control_version: version,
            items: plan.items,
        })
    }

    /// 只读预演：事务最终回滚，不登记批次、不刷新会话、不写目录。
    pub async fn preview(&self, input: &[u8]) -> Result<Preview, Error> {
        let plan = prepare(input, &self.scope)?;
        Self::synthetic(input)?;
        let mut tx = self.tx().await?;
        let (_, version) = self.guard(&mut tx, true, None).await?;
        let preview = self.preview_on(&mut tx, plan, version).await?;
        tx.rollback().await?;
        Ok(preview)
    }

    /// 申请写许可：重算输入、检查当前预演、绑定批准集和当前管理员。
    pub async fn approve(
        &self,
        input: &[u8],
        mut approval: Approval,
    ) -> Result<Vec<Receipt>, Error> {
        let plan = prepare(input, &self.scope)?;
        Self::synthetic(input)?;
        approval.approved_item_keys.sort();
        if approval.operation_key.is_empty()
            || approval.operation_key.len() > 128
            || approval.approved_item_keys.is_empty()
            || approval.approved_item_keys.len() > MAX_APPROVED_ITEMS
            || approval.approved_item_keys.windows(2).any(|p| p[0] == p[1])
        {
            return Err(Error::Limit);
        }
        let input_sha256 = hash(&input);
        let request_hash = hash(&(&plan.plan_id, &self.scope, &approval, &input_sha256));
        let mut tx = self.tx().await?;
        let (actor, version) = self.guard(&mut tx, true, None).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(20021)")
            .execute(&mut *tx)
            .await?;
        if let Some(row) = sqlx::query("SELECT approval_sha256,scope,control_version,actor_id FROM legacy_migration_batches WHERE operation_key=$1 FOR UPDATE")
            .bind(&approval.operation_key).fetch_optional(&mut *tx).await? {
            if row.try_get::<String,_>("approval_sha256")? != request_hash || row.try_get::<String,_>("scope")? != self.scope
                || row.try_get::<i64,_>("control_version")? != version || row.try_get::<i64,_>("actor_id")? != actor { return Err(Error::Conflict); }
            let receipts = Self::receipts_on(&mut tx,&approval.operation_key).await?;
            tx.commit().await?;
            return Ok(receipts);
        }
        let preview = self.preview_on(&mut tx, plan, version).await?;
        if preview.id != approval.preview_id {
            return Err(Error::Conflict);
        }
        let selected: Vec<_> = preview
            .items
            .into_iter()
            .filter(|i| approval.approved_item_keys.contains(&i.key))
            .collect();
        if selected.len() != approval.approved_item_keys.len() {
            return Err(Error::Approval);
        }
        if !selected
            .iter()
            .any(|item| (item.draft.is_some() || item.rule.is_some()) && item.reason.is_none())
        {
            return Err(Error::Approval);
        }
        // 父对象也必须在本次明确批准集内；绝不默默补充批准范围。
        let ids: BTreeSet<_> = selected
            .iter()
            .filter_map(|i| i.draft.as_ref().map(Draft::id))
            .collect();
        for item in &selected {
            if item
                .draft
                .as_ref()
                .and_then(Draft::parent)
                .is_some_and(|p| !ids.contains(p))
            {
                return Err(Error::Approval);
            }
        }
        sqlx::query("INSERT INTO legacy_migration_batches(operation_key,plan_id,input_sha256,approved_item_keys,scope,control_version,actor_id,approval_sha256,preview_id,status) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,'applying')")
            .bind(&approval.operation_key).bind(&preview.plan_id).bind(&input_sha256).bind(json!(approval.approved_item_keys))
            .bind(&self.scope).bind(version).bind(actor).bind(request_hash).bind(preview.id).execute(&mut *tx).await?;
        for (ordinal, item) in selected.iter().enumerate() {
            let receipt = Receipt {
                key: item.key.clone(),
                outcome: "pending".into(),
                reason: None,
                object_ref: item
                    .draft
                    .as_ref()
                    .map(|d| d.id().into())
                    .or_else(|| item.rule.as_ref().map(|r| r.id.clone())),
                before_version: None,
                after_version: None,
                old_keys: item.old_keys.clone(),
                written: None,
            };
            sqlx::query("INSERT INTO legacy_migration_receipts(operation_key,item_key,item_sha256,ordinal,planned,outcome,receipt) VALUES($1,$2,$3,$4,$5,'pending',$6)")
                .bind(&approval.operation_key).bind(&item.key).bind(hash(item)).bind(ordinal as i32).bind(json!(item)).bind(json!(receipt)).execute(&mut *tx).await?;
        }
        let receipts = Self::receipts_on(&mut tx, &approval.operation_key).await?;
        tx.commit().await?;
        Ok(receipts)
    }

    async fn batch_guard(
        &self,
        conn: &mut PgConnection,
        operation: &str,
        write: bool,
    ) -> Result<String, Error> {
        let (actor, version) = self.guard(conn, write, None).await?;
        let row = sqlx::query("SELECT scope,control_version,actor_id,status FROM legacy_migration_batches WHERE operation_key=$1 FOR UPDATE")
            .bind(operation).fetch_optional(&mut *conn).await?.ok_or(Error::Approval)?;
        if row.try_get::<String, _>("scope")? != self.scope
            || row.try_get::<i64, _>("control_version")? != version
            || row.try_get::<i64, _>("actor_id")? != actor
        {
            return Err(Error::Conflict);
        }
        Ok(row.try_get("status")?)
    }

    async fn receipts_on(conn: &mut PgConnection, operation: &str) -> Result<Vec<Receipt>, Error> {
        sqlx::query_scalar::<_,Value>("SELECT receipt FROM legacy_migration_receipts WHERE operation_key=$1 ORDER BY ordinal LIMIT 100")
            .bind(operation).fetch_all(conn).await?.into_iter().map(decode).collect()
    }
    /// 已完成证据在撤权、版本漂移后仍留在数据库；此读取仍要求当前访问权限。
    pub async fn receipts(&self, operation: &str) -> Result<Vec<Receipt>, Error> {
        let mut tx = self.tx().await?;
        self.guard(&mut tx, false, None).await?;
        let scope: Option<String> =
            sqlx::query_scalar("SELECT scope FROM legacy_migration_batches WHERE operation_key=$1")
                .bind(operation)
                .fetch_optional(&mut *tx)
                .await?;
        if scope.as_deref() != Some(&self.scope) {
            return Err(Error::Forbidden);
        }
        let receipts = Self::receipts_on(&mut tx, operation).await?;
        tx.rollback().await?;
        Ok(receipts)
    }

    async fn failure(
        conn: &mut PgConnection,
        operation: &str,
        key: Option<&str>,
        code: &str,
    ) -> Result<(), Error> {
        sqlx::query(
            "INSERT INTO legacy_migration_failures(operation_key,item_key,code) VALUES($1,$2,$3)",
        )
        .bind(operation)
        .bind(key)
        .bind(code)
        .execute(conn)
        .await?;
        Ok(())
    }

    async fn advance_one(&self, operation: &str) -> Result<bool, Error> {
        let mut tx = self.tx().await?;
        let status = self.batch_guard(&mut tx, operation, true).await?;
        if status != "applying" {
            tx.rollback().await?;
            return Ok(false);
        }
        let row = sqlx::query("SELECT planned,ordinal FROM legacy_migration_receipts WHERE operation_key=$1 AND outcome='pending' ORDER BY ordinal LIMIT 1 FOR UPDATE")
            .bind(operation).fetch_optional(&mut *tx).await?;
        let Some(row) = row else {
            sqlx::query("UPDATE legacy_migration_batches SET status='complete',updated_at=clock_timestamp() WHERE operation_key=$1").bind(operation).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(false);
        };
        let item: PlannedItem = decode(row.try_get("planned")?)?;
        let ordinal: i32 = row.try_get("ordinal")?;
        let mut receipt = Receipt {
            key: item.key.clone(),
            outcome: if item.evidence["status"] == "skipped" {
                "skipped"
            } else {
                "review"
            }
            .into(),
            reason: item.reason.clone(),
            object_ref: None,
            before_version: None,
            after_version: None,
            old_keys: item.old_keys.clone(),
            written: None,
        };
        if let Some(draft) = &item.draft {
            sqlx::query("SELECT pg_advisory_xact_lock(20002)")
                .execute(&mut *tx)
                .await?;
            let current = draft.state(&mut tx).await?;
            let mut conflict = item.reason.clone();
            if current != item.expected {
                conflict = Some("version_drift".into());
            }
            if conflict.is_none() {
                conflict = draft.conflict(&mut tx).await?.map(str::to_owned);
            }
            if conflict.is_none()
                && let Some(parent) = draft.parent()
            {
                let parent_kind = match draft {
                    Draft::Group { .. } => "site",
                    Draft::Line { .. } => "group",
                    _ => return Err(Error::Approval),
                };
                let parent_row = sqlx::query("SELECT planned,receipt FROM legacy_migration_receipts WHERE operation_key=$1 AND object_ref=$2 AND planned->'draft'->>'kind'=$3 AND outcome='applied' AND rollback_state IS NULL")
                        .bind(operation).bind(parent).bind(parent_kind).fetch_optional(&mut *tx).await?;
                if let Some(parent_row) = parent_row {
                    let parent_item: PlannedItem = decode(parent_row.try_get("planned")?)?;
                    let parent_receipt: Receipt = decode(parent_row.try_get("receipt")?)?;
                    let parent_draft = parent_item.draft.ok_or(Error::Database)?;
                    if parent_draft.state(&mut tx).await? != parent_receipt.written {
                        conflict = Some("parent_version_drift".into());
                    }
                } else {
                    conflict = Some("parent_not_applied".into());
                }
            }
            if let Some(reason) = conflict {
                receipt.outcome = "conflict".into();
                receipt.reason = Some(reason.clone());
                Self::failure(&mut tx, operation, Some(&item.key), &reason).await?;
                sqlx::query(
                    "UPDATE legacy_migration_batches SET status='paused' WHERE operation_key=$1",
                )
                .bind(operation)
                .execute(&mut *tx)
                .await?;
            } else {
                let written = draft.create(&mut tx, &self.identity).await?;
                receipt.after_version = Some(match draft {
                    Draft::GroupTags { .. } => written["group"]["version"]
                        .as_i64()
                        .ok_or(Error::Database)?,
                    _ => 1,
                });
                receipt.written = Some(written);
                receipt.outcome = "applied".into();
                receipt.reason = None;
                receipt.object_ref = Some(draft.id().into());
            }
        }
        if let Some(rule) = &item.rule {
            let (current, reason) = self.rule_preview(&mut tx, rule).await?;
            let conflict = item.reason.clone().or(reason).or_else(|| {
                (Some(&current) != item.expected.as_ref()).then(|| "rule_proof_changed".into())
            });
            if let Some(reason) = conflict {
                receipt.outcome = "conflict".into();
                receipt.reason = Some(reason.clone());
                Self::failure(&mut tx, operation, Some(&item.key), &reason).await?;
                sqlx::query(
                    "UPDATE legacy_migration_batches SET status='paused' WHERE operation_key=$1",
                )
                .bind(operation)
                .execute(&mut *tx)
                .await?;
            } else {
                let instance = current["proof"]["registration"]["instance_id"]
                    .as_i64()
                    .ok_or(Error::Database)?;
                let state = intake_migration::create(
                    &mut tx,
                    &self.identity,
                    instance,
                    &rule.id,
                    &rule.reviewed.spec,
                )
                .await?;
                receipt.written = Some(json!({"state":state,"proof":current["proof"]}));
                receipt.outcome = "applied".into();
                receipt.reason = None;
                receipt.object_ref = Some(rule.id.clone());
                receipt.after_version = Some(1);
            }
        }
        sqlx::query("UPDATE legacy_migration_receipts SET outcome=$3,object_ref=$4,after_version=$5,reason_code=$6,receipt=$7,updated_at=clock_timestamp() WHERE operation_key=$1 AND item_key=$2 AND outcome='pending'")
            .bind(operation).bind(&item.key).bind(&receipt.outcome).bind(&receipt.object_ref).bind(receipt.after_version).bind(&receipt.reason).bind(json!(receipt)).execute(&mut *tx).await?;
        sqlx::query("UPDATE legacy_migration_batches SET cursor_key=$2,updated_at=clock_timestamp() WHERE operation_key=$1")
            .bind(operation).bind(ordinal+1).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(receipt.outcome != "conflict")
    }

    /// 每个对象一个短事务；最多处理 20 个，进程重启直接由持久回执续办。
    pub async fn step(&self, operation: &str, limit: usize) -> Result<Vec<Receipt>, Error> {
        if !(1..=MAX_STEP).contains(&limit) {
            return Err(Error::Limit);
        }
        for _ in 0..limit {
            match self.advance_one(operation).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    // 原事务（包括对象创建）已经回滚，只追加固定失败码，不泄漏 SQL 或输入。
                    if error == Error::Database {
                        let mut tx = self.tx().await?;
                        self.batch_guard(&mut tx, operation, true).await?;
                        let pending: Option<String> = sqlx::query_scalar("SELECT item_key FROM legacy_migration_receipts WHERE operation_key=$1 AND outcome='pending' ORDER BY ordinal LIMIT 1")
                            .bind(operation).fetch_optional(&mut *tx).await?;
                        Self::failure(&mut tx, operation, pending.as_deref(), "transaction_failed")
                            .await?;
                        tx.commit().await?;
                    }
                    return Err(error);
                }
            }
        }
        self.receipts(operation).await
    }

    async fn rollback_on(
        &self,
        conn: &mut PgConnection,
        operation: &str,
    ) -> Result<RollbackPreview, Error> {
        let rows = sqlx::query("SELECT planned,receipt,rollback_state FROM legacy_migration_receipts WHERE operation_key=$1 ORDER BY ordinal DESC LIMIT 100")
            .bind(operation).fetch_all(&mut *conn).await?;
        let mut items = Vec::new();
        let mut removable = Vec::new();
        let mut states = Vec::new();
        for row in rows {
            let item: PlannedItem = decode(row.try_get("planned")?)?;
            let receipt: Receipt = decode(row.try_get("receipt")?)?;
            let state: Option<String> = row.try_get("rollback_state")?;
            let reason = if state.as_deref() == Some("done") {
                Some("already_rolled_back".into())
            } else if receipt.outcome != "applied" {
                Some("not_created_by_batch".into())
            } else if let (Some(rule), Some(written)) = (&item.rule, &receipt.written) {
                states.push(Some(self.rule_preview(conn, rule).await?.0));
                self.rule_rollback_reason(conn, rule, written).await?
            } else if let (Some(draft), Some(written)) = (&item.draft, &receipt.written) {
                states.push(draft.state(conn).await?);
                let reason = draft
                    .rollback_reason(conn, written, &removable)
                    .await?
                    .map(str::to_owned);
                if reason.is_none() {
                    removable.push(draft.id().to_owned());
                }
                reason
            } else {
                Some("ownership_unproven".into())
            };
            items.push(RollbackItem {
                key: item.key,
                reason,
                object_ref: receipt.object_ref,
            });
        }
        Ok(RollbackPreview {
            id: hash(&(operation, &items, states)),
            items,
        })
    }

    pub async fn rollback_preview(&self, operation: &str) -> Result<RollbackPreview, Error> {
        let mut tx = self.tx().await?;
        self.batch_guard(&mut tx, operation, false).await?;
        let preview = self.rollback_on(&mut tx, operation).await?;
        tx.rollback().await?;
        Ok(preview)
    }

    /// 每次最多撤回 20 项；余下对象需要新只读预演，不能把旧批准跨版本复用。
    pub async fn rollback(
        &self,
        operation: &str,
        preview_id: &str,
        limit: usize,
    ) -> Result<Vec<RollbackItem>, Error> {
        if !(1..=MAX_STEP).contains(&limit) {
            return Err(Error::Limit);
        }
        let mut tx = self.tx().await?;
        self.batch_guard(&mut tx, operation, true).await?;
        let preview = self.rollback_on(&mut tx, operation).await?;
        if preview.id != preview_id {
            return Err(Error::Conflict);
        }
        // 冻结应用状态，后续创建不能与回退交错；这次批准只处理明确预演可撤回的项。
        sqlx::query("UPDATE legacy_migration_batches SET status='rollback_previewed' WHERE operation_key=$1").bind(operation).execute(&mut *tx).await?;
        tx.commit().await?;
        let mut results = Vec::new();
        for mut item in preview
            .items
            .into_iter()
            .filter(|i| {
                i.reason.as_deref() != Some("already_rolled_back")
                    && i.reason.as_deref() != Some("not_created_by_batch")
            })
            .take(limit)
        {
            let mut tx = self.tx().await?;
            self.batch_guard(&mut tx, operation, true).await?;
            let row=sqlx::query("SELECT planned,receipt,rollback_state FROM legacy_migration_receipts WHERE operation_key=$1 AND item_key=$2 FOR UPDATE")
                .bind(operation).bind(&item.key).fetch_one(&mut *tx).await?;
            if row
                .try_get::<Option<String>, _>("rollback_state")?
                .as_deref()
                == Some("done")
            {
                item.reason = Some("already_rolled_back".into());
            }
            if item.reason.is_none() {
                let planned: PlannedItem = decode(row.try_get("planned")?)?;
                let receipt: Receipt = decode(row.try_get("receipt")?)?;
                let written = receipt.written.ok_or(Error::Database)?;
                if let Some(rule) = planned.rule {
                    item.reason = self.rule_rollback_reason(&mut tx, &rule, &written).await?;
                    if item.reason.is_none() {
                        let instance = written["proof"]["registration"]["instance_id"]
                            .as_i64()
                            .ok_or(Error::Database)?;
                        intake_migration::retract(
                            &mut tx,
                            &self.identity,
                            instance,
                            &rule.id,
                            &written["state"],
                        )
                        .await?;
                    }
                } else {
                    let draft = planned.draft.ok_or(Error::Database)?;
                    item.reason = draft
                        .rollback_reason(&mut tx, &written, &[])
                        .await?
                        .map(str::to_owned);
                    if item.reason.is_none() {
                        draft.retract(&mut tx, &self.identity, &written).await?;
                    }
                }
            }
            if item.reason.as_deref() != Some("already_rolled_back") {
                sqlx::query("UPDATE legacy_migration_receipts SET rollback_state=$3,rollback_reason=$4 WHERE operation_key=$1 AND item_key=$2")
                    .bind(operation).bind(&item.key).bind(if item.reason.is_none(){"done"}else{"blocked"}).bind(&item.reason).execute(&mut *tx).await?;
            }
            tx.commit().await?;
            results.push(item);
        }
        let mut tx = self.tx().await?;
        self.batch_guard(&mut tx, operation, true).await?;
        sqlx::query("UPDATE legacy_migration_batches SET status='rolled_back' WHERE operation_key=$1 AND NOT EXISTS(SELECT 1 FROM legacy_migration_receipts WHERE operation_key=$1 AND outcome='applied' AND rollback_state IS DISTINCT FROM 'done')")
            .bind(operation).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(results)
    }
}
