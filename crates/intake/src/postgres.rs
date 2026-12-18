//! PostgreSQL 工作单元：只负责事务、版本持久化、幂等和租约，不复制领域判断。
use crate::{Error, domain::*};
use api_manger_access::{Permission, authorization::RequestIdentity};
use api_manger_catalog::Catalog;
use chrono::Utc;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};
#[cfg(feature = "isolated-migration")]
#[path = "migration.rs"]
pub mod migration;

#[derive(Clone)]
pub struct Intake {
    pub(super) pool: PgPool,
    pub(super) identity: Option<RequestIdentity>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateRule {
    pub expected_version: i64,
    pub rule: RuleSpec,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedVersion {
    pub expected_version: i64,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manual {
    pub line_ids: Vec<String>,
    pub max_multiplier: Decimal,
    pub plan: Plan,
}
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobSearch {
    pub rule_id: Option<String>,
    pub site_id: Option<String>,
    pub status: Option<Status>,
    pub source: Option<String>,
    pub page: Option<u32>,
    pub limit: Option<u32>,
}
#[derive(Debug, Serialize)]
pub struct Preview {
    pub total: i64,
    pub page: i64,
    pub limit: i64,
    pub rule_id: String,
    pub rule_version: i64,
    pub matched_groups: i64,
    pub eligible_models: i64,
    pub blocked_models: i64,
    pub items: Vec<PreviewItem>,
    pub simulated: bool,
}
#[derive(Debug, Serialize)]
pub struct Enqueued {
    pub job: Job,
    pub created: bool,
}
#[derive(Debug, Serialize)]
pub struct Excluded {
    pub line_id: String,
    pub reasons: Vec<String>,
    pub conflicts: Vec<String>,
}
#[derive(Debug, Serialize)]
pub struct EnqueueResult {
    pub items: Vec<Enqueued>,
    pub excluded: Vec<Excluded>,
}

pub(super) fn encode(value: &impl Serialize) -> Result<Value, Error> {
    serde_json::to_value(value).map_err(|_| Error::Invalid)
}
pub(super) fn decode<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|_| Error::Unavailable)
}

pub(super) async fn rules_on(conn: &mut PgConnection) -> Result<Vec<Rule>, Error> {
    sqlx::query("SELECT r.id,v.version,v.spec,v.deleted FROM intake_rules r JOIN intake_rule_versions v ON v.rule_id=r.id AND v.version=r.current_version ORDER BY r.id")
        .fetch_all(conn).await?.iter().map(|r| Ok(Rule { id:r.try_get("id")?, version:r.try_get("version")?,
            deleted:r.try_get("deleted")?, spec: decode(r.try_get("spec")?)? })).collect()
}
pub(super) fn find_rule(rules: &[Rule], id: &str) -> Result<Rule, Error> {
    rules
        .iter()
        .find(|r| r.id == id && !r.deleted)
        .cloned()
        .ok_or(Error::NotFound)
}
async fn register_plan(conn: &mut PgConnection, plan: &Plan) -> Result<(), Error> {
    plan.validate()?;
    let spec = encode(plan)?;
    sqlx::query(
        "INSERT INTO intake_plans(key,version,spec) VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
    )
    .bind(&plan.key)
    .bind(plan.version)
    .bind(&spec)
    .execute(&mut *conn)
    .await?;
    let saved: Value =
        sqlx::query_scalar("SELECT spec FROM intake_plans WHERE key=$1 AND version=$2")
            .bind(&plan.key)
            .bind(plan.version)
            .fetch_one(conn)
            .await?;
    if saved != spec {
        return Err(Error::Conflict);
    }
    Ok(())
}

impl Intake {
    pub async fn preflight_actor(&self, conn: &mut PgConnection) -> Result<i64, Error> {
        let actor = self
            .identity
            .as_ref()
            .ok_or(Error::Unauthenticated)?
            .installation(conn, false)
            .await?;
        if actor.role != api_manger_access::Role::Administrator {
            return Err(Error::Forbidden);
        }
        Ok(actor.id)
    }

    pub async fn trial_reviewer(
        &self,
        conn: &mut PgConnection,
        instance: i64,
    ) -> Result<i64, Error> {
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        let actor = identity.installation(conn, true).await?;
        identity
            .instance(conn, instance, Permission::ApproveBind)
            .await?;
        identity
            .instance(conn, instance, Permission::Configure)
            .await?;
        Ok(actor.id)
    }

    pub async fn trial_actor(&self) -> Result<i64, Error> {
        let mut tx = self.transaction(false).await?;
        let actor = self
            .identity
            .as_ref()
            .ok_or(Error::Unauthenticated)?
            .lock(&mut tx)
            .await?;
        if actor.role != api_manger_access::Role::Administrator {
            return Err(Error::Forbidden);
        }
        Ok(actor.id)
    }

    /// Re-evaluate the selected line under the same locks as the quality operation.
    pub async fn trial_facts(
        &self,
        conn: &mut PgConnection,
        id: &str,
        version: i64,
        line: &str,
    ) -> Result<Value, Error> {
        let actor = self
            .identity
            .as_ref()
            .ok_or(Error::Unauthenticated)?
            .installation(conn, true)
            .await?;
        lock_rules(conn, false).await?;
        self.rule_scope(conn, id, version, Permission::Configure)
            .await?;
        Self::review_facts(conn, id, version, line, actor.id).await
    }

    pub async fn review_facts(
        conn: &mut PgConnection,
        id: &str,
        version: i64,
        line: &str,
        owner: i64,
    ) -> Result<Value, Error> {
        lock_rules(conn, false).await?;
        let rules = rules_on(conn).await?;
        let rule = find_rule(&rules, id)?;
        if rule.version != version || !rule.spec.enabled {
            return Err(Error::Conflict);
        }
        let allowed = sqlx::query_scalar::<_,i64>("SELECT u.id FROM intake_rule_scopes sc JOIN access_instances i ON i.id=sc.instance_id AND i.enabled JOIN access_instance_targets t ON t.instance_id=i.id AND t.stable_key=$4 JOIN access_grants p ON p.instance_id=i.id AND p.permission='configure' JOIN access_users u ON u.id=p.actor_id AND u.enabled AND u.role='administrator' WHERE sc.rule_id=$1 AND sc.rule_version=$2 AND u.id=$3 FOR SHARE OF u,i,p,t")
            .bind(id).bind(version).bind(owner).bind(&rule.spec.target.instance_id).fetch_optional(&mut *conn).await?;
        if allowed.is_none() {
            return Err(Error::Forbidden);
        }
        Catalog::lock_intake_line(conn, line).await?;
        let candidate = Catalog::intake_candidate_on(conn, line)
            .await?
            .ok_or(Error::NotFound)?;
        let origin = Catalog::trial_origin(conn, line, owner).await?;
        let now = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *conn)
            .await?;
        let item = preview_item(&rule, &rules, candidate, now)?;
        if !item.eligible || item.suggested_only || item.candidate.quote_id.is_none() {
            return Ok(json!({"blocked":item.reasons}));
        }
        let c = item.candidate;
        Ok(
            json!({"actor":owner,"target":rule.spec.target,"origin":origin,
            "site":c.site_id,"group":c.group_id,"model":c.model_key,"line":line,
            "versions":[c.site_version,c.group_version,c.line_version],"quote":c.quote_id,
            "price":item.effective_multiplier,"tags":c.confirmed_tags}),
        )
    }

    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            identity: None,
        }
    }

    pub fn authorized(pool: PgPool, identity: RequestIdentity) -> Self {
        Self {
            pool,
            identity: Some(identity),
        }
    }
    pub(super) async fn rule_scope(
        &self,
        conn: &mut PgConnection,
        id: &str,
        version: i64,
        permission: Permission,
    ) -> Result<Option<i64>, Error> {
        let Some(identity) = &self.identity else {
            return Ok(None);
        };
        let instance: i64=sqlx::query_scalar("SELECT instance_id FROM intake_rule_scopes WHERE rule_id=$1 AND rule_version=$2 FOR SHARE")
            .bind(id).bind(version).fetch_optional(&mut *conn).await?.ok_or(Error::Forbidden)?;
        identity.instance(conn, instance, permission).await?;
        Ok(Some(instance))
    }
    async fn target_scope(
        &self,
        conn: &mut PgConnection,
        spec: &RuleSpec,
    ) -> Result<Option<i64>, Error> {
        match &self.identity {
            Some(identity) => Ok(Some(
                identity
                    .target(conn, &spec.target.instance_id, Permission::Configure)
                    .await?,
            )),
            None => Ok(None),
        }
    }
    async fn save_scope(
        &self,
        conn: &mut PgConnection,
        rule: &Rule,
        scope: Option<i64>,
        event: &'static str,
    ) -> Result<(), Error> {
        if let (Some(identity), Some(instance)) = (&self.identity, scope) {
            save_authorized_scope(conn, identity, instance, rule, event).await?;
        }
        Ok(())
    }
    pub(super) async fn visible_rules(
        &self,
        conn: &mut PgConnection,
        permission: Permission,
    ) -> Result<Vec<Rule>, Error> {
        let rules = rules_on(conn).await?;
        let Some(identity) = &self.identity else {
            return Ok(rules);
        };
        let instances = identity.instances(conn, permission).await?;
        let scopes: Vec<(String, i64)> = sqlx::query_as(
            "SELECT rule_id,rule_version FROM intake_rule_scopes WHERE instance_id=ANY($1)",
        )
        .bind(instances)
        .fetch_all(conn)
        .await?;
        Ok(rules
            .into_iter()
            .filter(|r| scopes.contains(&(r.id.clone(), r.version)))
            .collect())
    }
    pub(super) async fn transaction(
        &self,
        write: bool,
    ) -> Result<Transaction<'_, Postgres>, Error> {
        let mut tx = self.pool.begin().await?;
        if !write {
            sqlx::query(if self.identity.is_none() {
                "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY"
            } else {
                "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ"
            })
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query("SET LOCAL statement_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL lock_timeout = '2s'")
            .execute(&mut *tx)
            .await?;
        if let Some(identity) = &self.identity {
            identity.lock(&mut tx).await?;
        }
        Ok(tx)
    }

    pub async fn rules(&self) -> Result<Vec<Rule>, Error> {
        let mut tx = self.transaction(false).await?;
        lock_rules(&mut tx, false).await?;
        let result = self
            .visible_rules(&mut tx, Permission::Read)
            .await?
            .into_iter()
            .filter(|r| !r.deleted)
            .collect();
        tx.commit().await?;
        Ok(result)
    }
    pub async fn rule(&self, id: &str) -> Result<Rule, Error> {
        find_rule(&self.rules().await?, id).map_err(|e| {
            if self.identity.is_some() {
                Error::Forbidden
            } else {
                e
            }
        })
    }
    pub async fn create(&self, spec: RuleSpec) -> Result<Rule, Error> {
        spec.validate()?;
        // 新规则必须保存为停用；启用是带预期版本的独立管理员操作。
        if spec.enabled {
            return Err(Error::Invalid);
        }
        let mut tx = self.transaction(true).await?;
        lock_rules(&mut tx, true).await?;
        let scope = self.target_scope(&mut tx, &spec).await?;
        register_plan(&mut tx, &spec.plan).await?;
        let id: String = sqlx::query_scalar("INSERT INTO intake_rules DEFAULT VALUES RETURNING id")
            .fetch_one(&mut *tx)
            .await?;
        let rule = Rule {
            id,
            version: 1,
            deleted: false,
            spec,
        };
        save_version(&mut tx, &rule).await?;
        self.save_scope(&mut tx, &rule, scope, "rule_create")
            .await?;
        tx.commit().await?;
        Ok(rule)
    }
    pub async fn update(&self, id: &str, input: UpdateRule) -> Result<Rule, Error> {
        input.rule.validate()?;
        let mut tx = self.transaction(true).await?;
        lock_rules(&mut tx, true).await?;
        let old = find_rule(
            &self.visible_rules(&mut tx, Permission::Configure).await?,
            id,
        )
        .map_err(|e| {
            if self.identity.is_some() {
                Error::Forbidden
            } else {
                e
            }
        })?;
        self.rule_scope(&mut tx, &old.id, old.version, Permission::Configure)
            .await?;
        let scope = self.target_scope(&mut tx, &input.rule).await?;
        if old.version != input.expected_version {
            return Err(Error::Conflict);
        }
        register_plan(&mut tx, &input.rule.plan).await?;
        let rule = Rule {
            id: old.id,
            version: old.version.checked_add(1).ok_or(Error::Conflict)?,
            deleted: false,
            spec: input.rule,
        };
        save_version(&mut tx, &rule).await?;
        self.save_scope(&mut tx, &rule, scope, "rule_update")
            .await?;
        tx.commit().await?;
        Ok(rule)
    }
    pub async fn delete(&self, id: &str, expected: i64) -> Result<(), Error> {
        let mut tx = self.transaction(true).await?;
        lock_rules(&mut tx, true).await?;
        let mut rule = find_rule(
            &self.visible_rules(&mut tx, Permission::Configure).await?,
            id,
        )
        .map_err(|e| {
            if self.identity.is_some() {
                Error::Forbidden
            } else {
                e
            }
        })?;
        let scope = self
            .rule_scope(&mut tx, &rule.id, rule.version, Permission::Configure)
            .await?;
        if rule.version != expected {
            return Err(Error::Conflict);
        }
        rule.version = rule.version.checked_add(1).ok_or(Error::Conflict)?;
        rule.deleted = true;
        rule.spec.enabled = false;
        save_version(&mut tx, &rule).await?;
        self.save_scope(&mut tx, &rule, scope, "rule_delete")
            .await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn preview(&self, id: &str, query: &Pagination) -> Result<Preview, Error> {
        let (page, limit, offset) = query.values()?;
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            let mut tx = self.transaction(false).await?;
            lock_rules(&mut tx, false).await?;
            let visible = self.visible_rules(&mut tx, Permission::Configure).await?;
            let rules = rules_on(&mut tx).await?;
            let rule = find_rule(&visible, id).map_err(|e| {
                if self.identity.is_some() {
                    Error::Forbidden
                } else {
                    e
                }
            })?;
            self.rule_scope(&mut tx, &rule.id, rule.version, Permission::Configure)
                .await?;
            let actor = match &self.identity {
                Some(identity) => Some(identity.lock(&mut tx).await?.id),
                None => None,
            };
            let now = Utc::now();
            let mut cursor: Option<(String, String)> = None;
            let mut items = Vec::new();
            let (mut total, mut eligible_models, mut matched_groups) = (0, 0, 0);
            let mut last_matched_group: Option<String> = None;
            const BATCH_SIZE: usize = 100;
            loop {
                let candidates = Catalog::intake_page_on(
                    &mut tx,
                    cursor.as_ref().map(|c| (c.0.as_str(), c.1.as_str())),
                    BATCH_SIZE as i64,
                    None,
                )
                .await?;
                if candidates.is_empty() {
                    break;
                }
                // REPEATABLE READ: a short SQL page exhausts this snapshot.
                // Count raw candidates before applying actor visibility below.
                let last_page = candidates.len() < BATCH_SIZE;
                let groups = candidates
                    .iter()
                    .map(|c| c.group_id.clone())
                    .collect::<Vec<_>>();
                let origins = Catalog::intake_origins(&mut tx, &groups, actor).await?;
                for candidate in candidates {
                    cursor = Some((candidate.group_id.clone(), candidate.line_id.clone()));
                    let mut item = preview_item(&rule, &rules, candidate, now)?;
                    let Some((account, key, name)) = origins.get(&item.candidate.group_id) else {
                        continue;
                    };
                    item.account_id = account.clone();
                    item.upstream_key = Some(key.clone());
                    item.candidate.group_name.clone_from(name);
                    let count = item.conflicts.len();
                    item.conflicts
                        .retain(|id| visible.iter().any(|r| &r.id == id));
                    item.hidden_conflict = count != item.conflicts.len();
                    for peer in visible.iter().filter(|r| item.conflicts.contains(&r.id)) {
                        if !item.targets.contains(&peer.spec.target) {
                            item.targets.push(peer.spec.target.clone());
                        }
                    }
                    if item.matched
                        && last_matched_group.as_deref() != Some(&item.candidate.group_id)
                    {
                        matched_groups += 1;
                        last_matched_group = Some(item.candidate.group_id.clone());
                    }
                    if item.eligible {
                        eligible_models += 1;
                    }
                    if total >= offset && items.len() < (limit as usize) {
                        items.push(item);
                    }
                    total += 1;
                }
                if last_page {
                    break;
                }
            }
            // 仅补充本页可见候选的厂商，沿用模型归属优先级，筛选不参与入队资格计算。
            if !items.is_empty() {
                let ids: Vec<&str> = items.iter().map(|item| item.candidate.line_id.as_str()).collect();
                let vendors = sqlx::query_as::<_, (String, String)>(
                    "SELECT l.id,v.name FROM catalog_lines l
                     LEFT JOIN catalog_group_model_vendors mv ON mv.group_id=l.group_id AND mv.model_key=l.model_key
                     LEFT JOIN catalog_latest_model_vendor k ON k.namespace='model_key' AND k.identifier=l.model_key
                     LEFT JOIN catalog_latest_model_vendor n ON n.namespace='public_name' AND n.identifier=l.model_name
                     JOIN catalog_vendors v ON v.active AND v.key=CASE
                       WHEN mv.group_id IS NOT NULL THEN mv.vendor_key
                       WHEN k.identifier IS NOT NULL AND n.identifier IS NOT NULL AND k.vendor_key IS DISTINCT FROM n.vendor_key THEN NULL
                       ELSE coalesce(k.vendor_key,n.vendor_key) END
                     WHERE l.id=ANY($1::text[])",
                )
                .bind(ids)
                .fetch_all(&mut *tx)
                .await?
                .into_iter()
                .collect::<std::collections::HashMap<_, _>>();
                for item in &mut items {
                    item.vendor = vendors.get(&item.candidate.line_id).cloned();
                }
            }
            tx.commit().await?;
            Ok(Preview {
                rule_id: rule.id,
                rule_version: rule.version,
                matched_groups,
                eligible_models,
                blocked_models: total - eligible_models,
                items,
                simulated: true,
                total,
                page,
                limit,
            })
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }
    pub async fn manual(&self, input: Manual) -> Result<EnqueueResult, Error> {
        input.plan.validate()?;
        validate_max(input.max_multiplier)?;
        if input.line_ids.is_empty()
            || input.line_ids.len() > 100
            || input.line_ids.iter().any(|id| id.len() > 200)
        {
            return Err(Error::Invalid);
        }
        let mut tx = self.transaction(true).await?;
        if let Some(identity) = &self.identity {
            identity.installation(&mut tx, true).await?;
        }
        register_plan(&mut tx, &input.plan).await?;
        let mut result = EnqueueResult {
            items: vec![],
            excluded: vec![],
        };
        let ids: std::collections::BTreeSet<_> = input.line_ids.into_iter().collect();
        for id in ids {
            Catalog::lock_intake_line(&mut tx, &id).await?;
            let candidate = Catalog::intake_candidate_on(&mut tx, &id).await?;
            let Some(candidate) = candidate else {
                result.excluded.push(Excluded {
                    line_id: id,
                    reasons: vec!["line_not_found".into()],
                    conflicts: vec![],
                });
                continue;
            };
            let now = Utc::now();
            let qualification = candidate.eligibility(Some(input.max_multiplier), now)?;
            if qualification.eligible {
                match assess_job_at(
                    &mut tx,
                    None,
                    candidate,
                    input.max_multiplier,
                    &input.plan,
                    &[],
                    now,
                )
                .await?
                {
                    Ok(item) => result.items.push(item),
                    Err(excluded) => result.excluded.push(excluded),
                }
            } else {
                result.excluded.push(Excluded {
                    line_id: id,
                    reasons: qualification.reasons.iter().map(|s| (*s).into()).collect(),
                    conflicts: vec![],
                });
            }
        }
        if let Some(identity) = &self.identity {
            for item in &result.items {
                identity
                    .audit_resource(
                        &mut tx,
                        None,
                        "manual_test",
                        &item.job.id,
                        1,
                        if item.created {
                            "committed"
                        } else {
                            "replayed"
                        },
                    )
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(result)
    }
    pub async fn job(&self, id: &str) -> Result<Job, Error> {
        let mut tx = self.transaction(false).await?;
        let row =
            sqlx::query("SELECT payload,status,rule_id,rule_version FROM intake_jobs WHERE id=$1")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(if self.identity.is_some() {
                    Error::Forbidden
                } else {
                    Error::NotFound
                })?;
        if let Some(rule_id) = row.try_get::<Option<String>, _>("rule_id")? {
            self.rule_scope(
                &mut tx,
                &rule_id,
                row.try_get("rule_version")?,
                Permission::Read,
            )
            .await?;
        } else if let Some(identity) = &self.identity {
            identity.installation(&mut tx, false).await?;
        }
        let mut job = job_from_row(&row)?;
        if self.identity.is_some() {
            job.conflicts.clear();
        }
        tx.commit().await?;
        Ok(job)
    }
    pub async fn jobs(&self, search: &JobSearch) -> Result<api_manger_catalog::Page<Job>, Error> {
        let page = i64::from(search.page.unwrap_or(1));
        let limit = i64::from(search.limit.unwrap_or(25));
        if page < 1
            || !(1..=100).contains(&limit)
            || search
                .source
                .as_deref()
                .is_some_and(|s| !matches!(s, "rule" | "manual"))
        {
            return Err(Error::Invalid);
        }
        let mut tx = self.transaction(false).await?;
        let (scoped, instances) = match &self.identity {
            Some(identity) => (true, identity.instances(&mut tx, Permission::Read).await?),
            None => (false, Vec::<i64>::new()),
        };
        let filter = "FROM intake_jobs WHERE ($1::text IS NULL OR rule_id=$1) AND ($2::text IS NULL OR site_id=$2) AND ($3::text IS NULL OR status=$3) AND ($4::text IS NULL OR source=$4) AND (NOT $5 OR source='manual' OR EXISTS(SELECT 1 FROM intake_rule_scopes rs WHERE rs.rule_id=intake_jobs.rule_id AND rs.rule_version=intake_jobs.rule_version AND rs.instance_id=ANY($6)))";
        let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) {filter}"))
            .bind(&search.rule_id)
            .bind(&search.site_id)
            .bind(search.status.map(Status::as_str))
            .bind(&search.source)
            .bind(scoped)
            .bind(&instances)
            .fetch_one(&mut *tx)
            .await?;
        let mut items = sqlx::query(&format!(
            "SELECT payload,status {filter} ORDER BY created_at DESC,id LIMIT $7 OFFSET $8"
        ))
        .bind(&search.rule_id)
        .bind(&search.site_id)
        .bind(search.status.map(Status::as_str))
        .bind(&search.source)
        .bind(scoped)
        .bind(&instances)
        .bind(limit)
        .bind((page - 1) * limit)
        .fetch_all(&mut *tx)
        .await?
        .iter()
        .map(job_from_row)
        .collect::<Result<Vec<_>, _>>()?;
        if scoped {
            for job in &mut items {
                job.conflicts.clear();
            }
        }
        tx.commit().await?;
        Ok(api_manger_catalog::Page {
            items,
            total,
            page,
            limit,
        })
    }
}

async fn save_authorized_scope(
    conn: &mut PgConnection,
    identity: &RequestIdentity,
    instance: i64,
    rule: &Rule,
    event: &'static str,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO intake_rule_scopes(rule_id,rule_version,instance_id) VALUES($1,$2,$3)",
    )
    .bind(&rule.id)
    .bind(rule.version)
    .bind(instance)
    .execute(&mut *conn)
    .await?;
    identity
        .audit_resource(
            conn,
            Some(instance),
            event,
            &rule.id,
            rule.version,
            "committed",
        )
        .await?;
    Ok(())
}

async fn save_version(conn: &mut PgConnection, rule: &Rule) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO intake_rule_versions(rule_id,version,spec,deleted) VALUES($1,$2,$3,$4)",
    )
    .bind(&rule.id)
    .bind(rule.version)
    .bind(encode(&rule.spec)?)
    .bind(rule.deleted)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE intake_rules SET current_version=$2 WHERE id=$1")
        .bind(&rule.id)
        .bind(rule.version)
        .execute(conn)
        .await?;
    Ok(())
}
pub(super) fn job_from_row(row: &sqlx::postgres::PgRow) -> Result<Job, Error> {
    let mut job: Job = decode(row.try_get("payload")?)?;
    job.status = decode(Value::String(row.try_get("status")?))?;
    Ok(job)
}
async fn insert_job(
    conn: &mut PgConnection,
    rule: Option<&Rule>,
    candidate: api_manger_catalog::domain::IntakeCandidate,
    max: Decimal,
    plan: &Plan,
    now: chrono::DateTime<Utc>,
) -> Result<Enqueued, Error> {
    let source = if rule.is_some() { "rule" } else { "manual" };
    let key = json!([
        source,
        rule.map(|r| (&r.id, r.version)),
        candidate.line_id,
        plan,
        max.normalize().to_string()
    ])
    .to_string();
    let existing = sqlx::query("SELECT payload,status FROM intake_jobs WHERE dedupe_key=$1")
        .bind(&key)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(row) = existing {
        return Ok(Enqueued {
            job: job_from_row(&row)?,
            created: false,
        });
    }
    let id: String = sqlx::query_scalar("SELECT gen_random_uuid()::text")
        .fetch_one(&mut *conn)
        .await?;
    let effective_multiplier = candidate
        .eligibility(Some(max), now)?
        .quote
        .effective_multiplier;
    let job = Job {
        id,
        source: source.into(),
        rule_id: rule.map(|r| r.id.clone()),
        rule_version: rule.map(|r| r.version),
        rule_snapshot: rule.cloned(),
        candidate,
        max_multiplier: max,
        effective_multiplier,
        plan: plan.clone(),
        status: Status::Queued,
        reasons: vec![],
        conflicts: vec![],
        completed_rounds: 0,
        evidence: vec![],
        simulated: true,
        label: "模拟测试 · 仅供流程验证，非真实质量证据".into(),
        created_at: now,
    };
    let inserted = sqlx::query("INSERT INTO intake_jobs(id,dedupe_key,source,rule_id,rule_version,site_id,line_id,status,payload) VALUES($1,$2,$3,$4,$5,$6,$7,'queued',$8) ON CONFLICT(dedupe_key) DO NOTHING")
        .bind(&job.id).bind(&key).bind(source).bind(&job.rule_id).bind(job.rule_version).bind(&job.candidate.site_id).bind(&job.candidate.line_id).bind(encode(&job)?).execute(&mut *conn).await?;
    if inserted.rows_affected() == 0 {
        let row = sqlx::query("SELECT payload,status FROM intake_jobs WHERE dedupe_key=$1")
            .bind(key)
            .fetch_one(conn)
            .await?;
        return Ok(Enqueued {
            job: job_from_row(&row)?,
            created: false,
        });
    }
    Ok(Enqueued { job, created: true })
}

/// 所有规则变更使用同一排他锁；复核用共享锁，防止新冲突规则插入。
pub(super) async fn lock_rules(conn: &mut PgConnection, exclusive: bool) -> Result<(), Error> {
    let sql = if exclusive {
        "SELECT pg_advisory_xact_lock(30003)"
    } else {
        "SELECT pg_advisory_xact_lock_shared(30003)"
    };
    sqlx::query(sql).execute(conn).await?;
    Ok(())
}

/// 重用旧任务前必须再核对其快照，旧终态不代表本次复核通过。
pub(super) async fn assess_job_at(
    conn: &mut PgConnection,
    rule: Option<&Rule>,
    candidate: api_manger_catalog::domain::IntakeCandidate,
    max: Decimal,
    plan: &Plan,
    rules: &[Rule],
    now: chrono::DateTime<Utc>,
) -> Result<Result<Enqueued, Excluded>, Error> {
    if let Err(failure) = admission_at(&candidate, rule, rules, max, now)? {
        return Ok(Err(Excluded {
            line_id: candidate.line_id,
            reasons: failure.reasons,
            conflicts: failure.conflicts,
        }));
    }

    // 新任务只会在资格和规则复核全部通过后插入；唯一键处理并发重试。
    let enqueued = insert_job(conn, rule, candidate.clone(), max, plan, now).await?;
    // 重用任务必须对比其原快照与固定判定时刻的当前事实。历史终态保持原样。
    let (reasons, existing_conflicts) = revalidate(&enqueued.job, &candidate, rules, now)?;
    if !reasons.is_empty() {
        return Ok(Err(Excluded {
            line_id: candidate.line_id,
            reasons,
            conflicts: existing_conflicts,
        }));
    }
    Ok(Ok(enqueued))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pagination {
    pub page: Option<u32>,
    pub limit: Option<u32>,
}
impl Pagination {
    pub fn values(&self) -> Result<(i64, i64, i64), Error> {
        let page = i64::from(self.page.unwrap_or(1));
        let limit = i64::from(self.limit.unwrap_or(25));
        if page < 1 || !(1..=100).contains(&limit) {
            return Err(Error::Invalid);
        }
        Ok((page, limit, (page - 1) * limit))
    }
}
