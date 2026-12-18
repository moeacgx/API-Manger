use crate::{Catalog, taxonomy::*};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, Row};

fn invalid(message: &str) -> TaxonomyError {
    TaxonomyError::Invalid(message.into())
}
async fn audit(connection: &mut PgConnection, audit: &Audit) -> Result<(), TaxonomyError> {
    audit.validate()?;
    sqlx::query("SELECT set_config('catalog.audit_actor',$1,true),set_config('catalog.audit_source',$2,true)")
        .bind(&audit.actor).bind(&audit.source).execute(connection).await?;
    Ok(())
}
async fn policy(connection: &mut PgConnection) -> Result<Policy, TaxonomyError> {
    let row = sqlx::query("SELECT version,template FROM catalog_taxonomy_policy WHERE singleton")
        .fetch_one(&mut *connection)
        .await?;
    let mut rules = Vec::new();
    for kind in [RuleKind::Category, RuleKind::Tag] {
        let parent = if kind == RuleKind::Tag {
            "category_key, group_match"
        } else {
            "NULL::text AS category_key,NULL::jsonb AS group_match"
        };
        let rows=sqlx::query(&format!("SELECT key,{parent},version,name,description,include_keywords,exclude_keywords,match_prompt,exclude_prompt,active,positive_examples,negative_examples FROM {} ORDER BY key LIMIT 129",kind.table())).fetch_all(&mut *connection).await?;
        for row in rows {
            rules.push(Rule {
                kind,
                key: row.try_get("key")?,
                category_key: row.try_get("category_key")?,
                version: row.try_get("version")?,
                configuration: RuleConfiguration {
                    group_match: row
                        .try_get::<Option<Value>, _>("group_match")?
                        .map(serde_json::from_value)
                        .transpose()
                        .map_err(|_| invalid("分组标签匹配配置无效"))?,
                    name: row.try_get("name")?,
                    description: row.try_get("description")?,
                    include_keywords: serde_json::from_value(row.try_get("include_keywords")?)
                        .map_err(|_| invalid("存量纳入词格式无效"))?,
                    exclude_keywords: serde_json::from_value(row.try_get("exclude_keywords")?)
                        .map_err(|_| invalid("存量排除词格式无效"))?,
                    match_prompt: row.try_get("match_prompt")?,
                    exclude_prompt: row.try_get("exclude_prompt")?,
                    active: row.try_get("active")?,
                    positive_examples: serde_json::from_value(row.try_get("positive_examples")?)
                        .map_err(|_| invalid("存量正例格式无效"))?,
                    negative_examples: serde_json::from_value(row.try_get("negative_examples")?)
                        .map_err(|_| invalid("存量反例格式无效"))?,
                },
            });
        }
    }
    if rules.len() > MAX_RULES {
        return Err(invalid("规则总数超过 128，请先规划分批分析合同"));
    }
    Ok(Policy {
        version: row.try_get("version")?,
        template: row.try_get("template")?,
        rules,
    })
}
async fn context(connection: &mut PgConnection, group_id: &str) -> Result<Context, TaxonomyError> {
    let row=sqlx::query("SELECT g.site_id,g.upstream_key,s.version site_version,g.version group_version,g.name,g.description,g.category_key,ARRAY(SELECT tag_key FROM catalog_group_tags WHERE group_id=g.id ORDER BY tag_key) confirmed_tag_keys FROM catalog_groups g JOIN catalog_sites s ON s.id=g.site_id WHERE g.id=$1")
        .bind(group_id).fetch_one(&mut *connection).await?;
    let site_id: String = row.try_get("site_id")?;
    let group_key: String = row.try_get("upstream_key")?;
    let group_name: String = row.try_get("name")?;
    let group_description: String = row.try_get("description")?;
    let models_value: Value = sqlx::query_scalar("SELECT catalog_taxonomy_models($1)")
        .bind(group_id)
        .fetch_one(&mut *connection)
        .await?;
    let models: Vec<Model> =
        serde_json::from_value(models_value).map_err(|_| TaxonomyError::Unavailable)?;
    let mut evidence = Vec::new();
    if !group_name.trim().is_empty() {
        evidence.push(Evidence {
            key: format!("group:{group_id}:name"),
            kind: EvidenceKind::GroupName,
            text: group_name.clone(),
            provenance: "upstream_group".into(),
        });
    }
    if !group_description.trim().is_empty() {
        evidence.push(Evidence {
            key: format!("group:{group_id}:description"),
            kind: EvidenceKind::GroupDescription,
            text: group_description.clone(),
            provenance: "upstream_group".into(),
        });
    }
    for model in &models {
        evidence.push(Evidence {
            key: format!("model:{}", model.id),
            kind: EvidenceKind::Model,
            text: format!("{}: {}", model.key, model.name),
            provenance: "catalog_model_list".into(),
        });
    }
    // 只检查每个来源的最新版本；历史正文继续由来源历史分页接口提供。
    let rows=sqlx::query("WITH latest AS (SELECT DISTINCT ON(c.id) c.source,c.stable_id,s.id,s.payload FROM catalog_sources c JOIN catalog_snapshots s ON s.source_id=c.id WHERE c.site_id=$1 ORDER BY c.id,s.snapshot_order DESC) SELECT * FROM latest ORDER BY id DESC LIMIT 64")
        .bind(&site_id).fetch_all(&mut *connection).await?;
    let mut external_evidence_ids = Vec::new();
    for row in rows {
        let id: String = row.try_get("id")?;
        let key = format!("snapshot:{id}");
        let payload: Value = row.try_get("payload")?;
        let projection = safe_catalog_source(&payload);
        let model_names = models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>();
        let group_match = projection["fields"]["groups"]["value"]
            .as_array()
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["key"].as_str() == Some(group_key.as_str()))
            });
        let model_match = projection["fields"]["declared_models"]["value"]
            .as_array()
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item["name"]
                        .as_str()
                        .is_some_and(|name| model_names.contains(&name))
                })
            });
        let detected_match = projection["fields"]["detected_models"]["value"]
            .as_array()
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.as_str()
                        .is_some_and(|name| model_names.contains(&name))
                })
            });
        if !(group_match || model_match || detected_match) {
            continue;
        }
        external_evidence_ids.push(key.clone());
        evidence.push(Evidence {
            key,
            kind: EvidenceKind::SupplierClaim,
            text: safe_source_projection(&payload).to_string(),
            provenance: "catalog_snapshot_projection_v1".into(),
        });
    }
    let rows=sqlx::query("SELECT id,text,actor,source FROM catalog_admin_evidence WHERE group_id=$1 ORDER BY created_at DESC,id DESC LIMIT 64").bind(group_id).fetch_all(&mut *connection).await?;
    for row in rows {
        let key = format!("administrator:{}", row.try_get::<String, _>("id")?);
        external_evidence_ids.push(key.clone());
        evidence.push(Evidence {
            key,
            kind: EvidenceKind::Administrator,
            text: row.try_get("text")?,
            provenance: format!(
                "{} | {}",
                row.try_get::<String, _>("actor")?,
                row.try_get::<String, _>("source")?
            ),
        });
    }
    external_evidence_ids.sort();
    let mut policy = policy(&mut *connection).await?;
    let categories: Vec<_> = policy
        .rules
        .iter()
        .filter(|r| r.kind == RuleKind::Category && r.configuration.active)
        .map(|r| r.key.clone())
        .collect();
    policy.rules.retain(|r| {
        r.configuration.active
            && (r.kind == RuleKind::Category
                || r.category_key
                    .as_ref()
                    .is_some_and(|k| categories.contains(k)))
    });
    Ok(Context {
        schema: CONTEXT_VERSION.into(),
        source_digest: sqlx::query_scalar("SELECT catalog_taxonomy_source_digest($1,$2)")
            .bind(group_id)
            .bind(&site_id)
            .fetch_one(&mut *connection)
            .await?,
        site_id,
        site_version: row.try_get("site_version")?,
        group_id: group_id.into(),
        group_version: row.try_get("group_version")?,
        group_name,
        group_description,
        confirmed_category_key: row.try_get("category_key")?,
        confirmed_tag_keys: row.try_get("confirmed_tag_keys")?,
        models,
        external_evidence_ids,
        evidence,
        policy,
    })
}

impl Catalog {
    /// 只读管理员策略详情；不装配 HTTP，认证与授权由组合候选提供。
    pub async fn taxonomy_policy(&self) -> Result<Policy, TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        self.authorize_taxonomy(&mut tx, false, fixture_audit())
            .await?;
        let result = policy(&mut tx).await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn create_taxonomy_rule(
        &self,
        expected_policy_version: i64,
        rule: Rule,
        actor: Audit,
    ) -> Result<(), TaxonomyError> {
        if !valid_rule_key(&rule.key)
            || rule.version != 1
            || (rule.kind == RuleKind::Tag) != rule.category_key.is_some()
        {
            return Err(invalid("稳定键、初始版本或父分类无效"));
        }
        if rule.kind != RuleKind::Tag && rule.configuration.group_match.is_some() {
            return Err(invalid("分组匹配仅适用于细标签"));
        }
        rule.configuration.validate()?;
        let mut tx = self.pool.begin().await?;
        let actor = self.authorize_taxonomy(&mut tx, true, actor).await?;
        audit(&mut tx, &actor).await?;
        let current: i64 = sqlx::query_scalar(
            "SELECT version FROM catalog_taxonomy_policy WHERE singleton FOR UPDATE",
        )
        .fetch_one(&mut *tx)
        .await?;
        if expected_policy_version != current {
            return Err(TaxonomyError::Conflict);
        }
        let p = policy(&mut tx).await?;
        if p.rules.len() >= MAX_RULES {
            return Err(invalid("规则总数已达 128"));
        }
        if rule.kind == RuleKind::Tag
            && !p.rules.iter().any(|r| {
                r.kind == RuleKind::Category
                    && r.configuration.active
                    && Some(&r.key) == rule.category_key.as_ref()
            })
        {
            return Err(invalid("父分类不存在或已停用"));
        }
        validate_rule_template(&rule, &p.template)?;
        let c = &rule.configuration;
        let (columns, values) = if rule.kind == RuleKind::Tag {
            (",category_key,group_match", ",$11,$12")
        } else {
            ("", "")
        };
        let sql = format!(
            "INSERT INTO {}(key,name,description,include_keywords,exclude_keywords,match_prompt,exclude_prompt,positive_examples,negative_examples,active{columns}) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10{values})",
            rule.kind.table()
        );
        let query = sqlx::query(&sql)
            .bind(&rule.key)
            .bind(&c.name)
            .bind(&c.description)
            .bind(serde_json::json!(c.include_keywords))
            .bind(serde_json::json!(c.exclude_keywords))
            .bind(&c.match_prompt)
            .bind(&c.exclude_prompt)
            .bind(serde_json::json!(c.positive_examples))
            .bind(serde_json::json!(c.negative_examples))
            .bind(c.active);
        if rule.kind == RuleKind::Tag {
            query
                .bind(&rule.category_key)
                .bind(c.group_match.as_ref().map(sqlx::types::Json))
                .execute(&mut *tx)
                .await?;
        } else {
            query.execute(&mut *tx).await?;
        }
        self.audit_taxonomy(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn update_taxonomy_rule(
        &self,
        kind: RuleKind,
        key: &str,
        expected_version: i64,
        configuration: RuleConfiguration,
        actor: Audit,
    ) -> Result<(), TaxonomyError> {
        configuration.validate()?;
        let mut tx = self.pool.begin().await?;
        let actor = self.authorize_taxonomy(&mut tx, true, actor).await?;
        audit(&mut tx, &actor).await?;
        sqlx::query("SELECT version FROM catalog_taxonomy_policy WHERE singleton FOR UPDATE")
            .fetch_one(&mut *tx)
            .await?;
        let p = policy(&mut tx).await?;
        let old = p
            .rules
            .iter()
            .find(|r| r.kind == kind && r.key == key)
            .ok_or(TaxonomyError::NotFound)?;
        if old.version != expected_version {
            return Err(TaxonomyError::Conflict);
        }
        let updated = Rule {
            configuration: configuration.clone(),
            ..old.clone()
        };
        validate_rule_template(&updated, &p.template)?;
        let c = configuration;
        let options = if kind == RuleKind::Tag {
            ",group_match=$11"
        } else if c.group_match.is_some() {
            return Err(invalid("分组匹配仅适用于细标签"));
        } else {
            ""
        };
        let sql = format!("UPDATE {} SET name=$2,description=$3,include_keywords=$4,exclude_keywords=$5,
            match_prompt=$6,exclude_prompt=$7,positive_examples=$8,negative_examples=$9,active=$10{options}
            WHERE key=$1", kind.table());
        let mut update = sqlx::query(&sql)
            .bind(key)
            .bind(c.name)
            .bind(c.description)
            .bind(serde_json::json!(c.include_keywords))
            .bind(serde_json::json!(c.exclude_keywords))
            .bind(c.match_prompt)
            .bind(c.exclude_prompt)
            .bind(serde_json::json!(c.positive_examples))
            .bind(serde_json::json!(c.negative_examples))
            .bind(c.active);
        if kind == RuleKind::Tag {
            update = update.bind(c.group_match.map(sqlx::types::Json));
        }
        update.execute(&mut *tx).await?;
        self.audit_taxonomy(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn tag_settings(&self) -> Result<(Policy, bool), TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        self.authorize_taxonomy(&mut tx, false, fixture_audit())
            .await?;
        let current = policy(&mut tx).await?;
        let enabled: bool = sqlx::query_scalar(
            "SELECT tag_agent_enabled FROM catalog_taxonomy_policy WHERE singleton",
        )
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok((current, enabled))
    }

    pub async fn set_tag_agent(&self, version: i64, enabled: bool) -> Result<(), TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        let actor = self
            .authorize_taxonomy(&mut tx, true, fixture_audit())
            .await?;
        audit(&mut tx, &actor).await?;
        let next: i64 = sqlx::query_scalar(
            "UPDATE catalog_taxonomy_policy SET tag_agent_enabled=$1,
            version=version+1 WHERE singleton AND version=$2 RETURNING version",
        )
        .bind(enabled)
        .bind(version)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(TaxonomyError::Conflict)?;
        sqlx::query("INSERT INTO catalog_taxonomy_history(revision,kind,rule_key,configuration,actor,source)
            VALUES ($1,'policy','tag_agent',jsonb_build_object('tag_agent_enabled',$2::boolean),$3,$4)")
            .bind(next).bind(enabled).bind(actor.actor).bind(actor.source).execute(&mut *tx).await?;
        self.audit_taxonomy(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// 试填和已有分组都由同一套 SQL 规则判断。传入草稿时只替换同键规则。
    pub async fn suggest_group_tag(
        &self,
        version: i64,
        group: Option<(&str, i64)>,
        trial_name: &str,
        trial_description: &str,
        draft: Option<Rule>,
    ) -> Result<Value, TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        self.authorize_taxonomy_inference(&mut tx).await?;
        let mut policy = policy(&mut tx).await?;
        if policy.version != version {
            return Err(TaxonomyError::Stale);
        }
        let enabled: bool = sqlx::query_scalar(
            "SELECT tag_agent_enabled FROM catalog_taxonomy_policy WHERE singleton",
        )
        .fetch_one(&mut *tx)
        .await?;
        let (name, description, category) = if let Some((id, expected)) = group {
            if draft.is_some() {
                return Err(invalid("试填与已保存分组不能一起提交"));
            }
            let user = self
                .identity
                .as_ref()
                .ok_or(TaxonomyError::Unauthenticated)?
                .lock(&mut tx)
                .await?;
            Self::check_group_owner(&mut tx, id, user.id).await?;
            let row = sqlx::query(
                "SELECT version,catalog_purpose_facts(id)->>'group' AS title, description, category_key,
                EXISTS(SELECT FROM catalog_group_tags t WHERE t.group_id=g.id) AS confirmed
                FROM catalog_groups g WHERE id=$1",
            )
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(TaxonomyError::NotFound)?;
            if row.try_get::<i64, _>("version")? != expected
                || row.try_get::<bool, _>("confirmed")?
            {
                return Err(TaxonomyError::Stale);
            }
            (
                row.try_get::<String, _>("title")?,
                row.try_get::<String, _>("description")?,
                row.try_get::<Option<String>, _>("category_key")?,
            )
        } else {
            if trial_name.trim().is_empty()
                || trial_name.len() > 512
                || trial_description.len() > 4000
            {
                return Err(invalid("请检查组名和描述长度"));
            }
            (trial_name.to_owned(), trial_description.to_owned(), None)
        };
        if let Some(rule) = draft {
            if !valid_rule_key(&rule.key)
                || rule.kind != RuleKind::Tag
                || rule.configuration.group_match.is_none()
            {
                return Err(invalid("请检查标签配置"));
            }
            rule.configuration.validate()?;
            policy
                .rules
                .retain(|r| r.kind != RuleKind::Tag || r.key != rule.key);
            policy.rules.push(rule);
        }
        let mut rows = Vec::new();
        for rule in &policy.rules {
            let c = &rule.configuration;
            let Some(options) = &c.group_match else {
                continue;
            };
            if !c.active
                || (category.is_some() && category != rule.category_key)
                || !policy.rules.iter().any(|parent| {
                    parent.kind == RuleKind::Category
                        && parent.configuration.active
                        && Some(&parent.key) == rule.category_key.as_ref()
                })
            {
                continue;
            }
            rows.push(serde_json::json!({"key":rule.key,"scope":options.scope,"priority":options.priority,
                "field":options.field,"mode":options.mode,"include":c.include_keywords,"exclude":c.exclude_keywords,
                "label":c.name,"hint":c.match_prompt,"negative_hint":c.exclude_prompt,"category":rule.category_key}));
        }
        let result = sqlx::query("SELECT * FROM catalog_group_tag_match($1,$2,$3)")
            .bind(&name)
            .bind(&description)
            .bind(sqlx::types::Json(&rows))
            .fetch_one(&mut *tx)
            .await?;
        let eligible: Vec<String> = result.try_get("eligible")?;
        rows.retain(|r| eligible.iter().any(|k| r["key"] == k.as_str()));
        tx.commit().await?;
        Ok(
            serde_json::json!({"name":name,"description":description,"candidates":rows,"enabled":enabled,
            "tag":result.try_get::<Option<String>,_>("matched_tag")?,"pending":result.try_get::<bool,_>("pending")?,
            "reason":result.try_get::<String,_>("reason")?}),
        )
    }

    pub async fn update_taxonomy_template(
        &self,
        expected_version: i64,
        template: &str,
        actor: Audit,
    ) -> Result<(), TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        let actor = self.authorize_taxonomy(&mut tx, true, actor).await?;
        audit(&mut tx, &actor).await?;
        let current: i64 = sqlx::query_scalar(
            "SELECT version FROM catalog_taxonomy_policy WHERE singleton FOR UPDATE",
        )
        .fetch_one(&mut *tx)
        .await?;
        if current != expected_version {
            return Err(TaxonomyError::Conflict);
        }
        for rule in policy(&mut tx).await?.rules {
            validate_rule_template(&rule, template)?;
        }
        let version:i64=sqlx::query_scalar("UPDATE catalog_taxonomy_policy SET template=$1,version=version+1 WHERE singleton RETURNING version").bind(template).fetch_one(&mut *tx).await?;
        sqlx::query("INSERT INTO catalog_taxonomy_history(revision,kind,rule_key,configuration,actor,source) VALUES($1,'template','taxonomy',$2,$3,$4)")
            .bind(version).bind(serde_json::json!({"template":template})).bind(actor.actor).bind(actor.source).execute(&mut *tx).await?;
        self.audit_taxonomy(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn taxonomy_history(
        &self,
        after_revision: i64,
    ) -> Result<Vec<Revision>, TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        self.authorize_taxonomy(&mut tx, false, fixture_audit())
            .await?;
        let rows = sqlx::query(
            "SELECT * FROM catalog_taxonomy_history WHERE revision>$1 ORDER BY revision LIMIT 100",
        )
        .bind(after_revision)
        .fetch_all(&mut *tx)
        .await?;
        rows.into_iter()
            .map(|r| {
                Ok(Revision {
                    revision: r.try_get("revision")?,
                    kind: r.try_get("kind")?,
                    rule_key: r.try_get("rule_key")?,
                    configuration: r.try_get("configuration")?,
                    actor: r.try_get("actor")?,
                    source: r.try_get("source")?,
                    recorded_at: r.try_get("recorded_at")?,
                })
            })
            .collect()
    }
    pub async fn add_taxonomy_evidence(
        &self,
        group_id: &str,
        expected_version: i64,
        text: &str,
        actor: Audit,
    ) -> Result<String, TaxonomyError> {
        actor.validate()?;
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
            return Err(invalid("管理员证据须非空且不超过 4000 字节"));
        }
        let mut tx = self.pool.begin().await?;
        let actor = self.authorize_taxonomy(&mut tx, true, actor).await?;
        let updated =
            sqlx::query("UPDATE catalog_groups SET version=version+1 WHERE id=$1 AND version=$2")
                .bind(group_id)
                .bind(expected_version)
                .execute(&mut *tx)
                .await?;
        if updated.rows_affected() != 1 {
            return Err(TaxonomyError::Conflict);
        }
        let id=sqlx::query_scalar("INSERT INTO catalog_admin_evidence(group_id,text,actor,source) VALUES($1,$2,$3,$4) RETURNING id")
            .bind(group_id).bind(text).bind(actor.actor).bind(actor.source).fetch_one(&mut *tx).await?;
        self.audit_taxonomy(&mut tx).await?;
        tx.commit().await?;
        Ok(id)
    }
    /// 不写入请求、建议或审计；在同一个只读快照里生成确切上下文。
    pub async fn preview_taxonomy(&self, group_id: &str) -> Result<Preview, TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        self.authorize_taxonomy(&mut tx, false, fixture_audit())
            .await?;
        let result = context(&mut tx, group_id).await?.preview(Utc::now())?;
        tx.commit().await?;
        Ok(result)
    }
    pub(crate) async fn check_group_owner(
        conn: &mut PgConnection,
        id: &str,
        actor: i64,
    ) -> Result<(), TaxonomyError> {
        let denied: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
            SELECT FROM catalog_account_groups ag
            LEFT JOIN catalog_account_directory a ON a.id=ag.account_id AND a.site_id=ag.site_id
            WHERE ag.group_id=$1 AND (a.id IS NULL OR (a.actor_id IS NOT NULL AND a.actor_id<>$2))
        )"#,
        )
        .bind(id)
        .bind(actor)
        .fetch_one(conn)
        .await?;
        if denied {
            return Err(TaxonomyError::Forbidden);
        }
        Ok(())
    }

    /// Persist deterministic local-keyword matches for one stable group ID only.
    /// This path never calls an inference backend and never changes confirmed metadata.
    pub async fn match_local_purpose(
        &self,
        group_id: &str,
        expected_group_version: i64,
        expected_policy_version: i64,
    ) -> Result<RuleMatchResult, TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        self.authorize_taxonomy(&mut tx, true, fixture_audit())
            .await?;
        let actor_id = self
            .identity
            .as_ref()
            .ok_or(TaxonomyError::Unauthenticated)?
            .lock(&mut tx)
            .await?
            .id;
        sqlx::query("SELECT version FROM catalog_taxonomy_policy WHERE singleton FOR SHARE")
            .fetch_one(&mut *tx)
            .await?;
        let site_id: String = sqlx::query_scalar("SELECT site_id FROM catalog_groups WHERE id=$1")
            .bind(group_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(TaxonomyError::NotFound)?;
        sqlx::query("SELECT id FROM catalog_sites WHERE id=$1 FOR SHARE")
            .bind(&site_id)
            .fetch_one(&mut *tx)
            .await?;
        sqlx::query("SELECT id FROM catalog_groups WHERE id=$1 FOR UPDATE")
            .bind(group_id)
            .fetch_one(&mut *tx)
            .await?;
        Self::check_group_owner(&mut tx, group_id, actor_id).await?;
        let mut context = context(&mut tx, group_id).await?;
        // Never match serialized site-wide snapshot fields or unrelated sibling models.
        context
            .evidence
            .retain(|e| matches!(e.kind, EvidenceKind::Model | EvidenceKind::GroupDescription));
        let facts: Value = sqlx::query_scalar("SELECT catalog_purpose_facts($1)")
            .bind(group_id)
            .fetch_one(&mut *tx)
            .await?;
        for field in ["group", "alias", "site"] {
            if let Some(text) = facts[field].as_str().filter(|s| !s.trim().is_empty()) {
                context.evidence.push(Evidence {
                    key: format!("{field}:{group_id}"),
                    kind: if field == "group" {
                        EvidenceKind::GroupName
                    } else {
                        EvidenceKind::SupplierClaim
                    },
                    text: text.to_owned(),
                    provenance: field.into(),
                });
            }
        }
        if context.evidence.len() > MAX_EVIDENCE
            || serde_json::to_vec(&context.evidence)
                .map_err(|_| TaxonomyError::Unavailable)?
                .len()
                > MAX_CONTEXT_BYTES
        {
            return Err(invalid("本组证据过多，无法完整匹配"));
        }
        if context.group_version != expected_group_version
            || context.policy.version != expected_policy_version
        {
            return Err(TaxonomyError::Stale);
        }
        let decisions = match_local_purpose_rules(&context)?;
        let suggestion_state = if decisions.is_empty()
            || decisions
                .iter()
                .any(|decision| decision.verdict != Verdict::NoMatch)
        {
            "needs_review"
        } else {
            "uncategorized"
        };
        let input_digest: String =
            sqlx::query_scalar("SELECT catalog_taxonomy_input_digest($1,$2)")
                .bind(group_id)
                .bind(&site_id)
                .fetch_one(&mut *tx)
                .await?;
        for decision in &decisions {
            sqlx::query("INSERT INTO catalog_group_rule_matches(group_id,rule_kind,rule_key,group_version,policy_version,rule_version,input_digest,verdict,reason,evidence,actor_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) ON CONFLICT DO NOTHING")
                .bind(group_id)
                .bind(match decision.kind { RuleKind::Category => "category", RuleKind::Tag => "tag" })
                .bind(&decision.key)
                .bind(context.group_version)
                .bind(context.policy.version)
                .bind(decision.rule_version)
                .bind(&input_digest)
                .bind(decision.verdict.as_str())
                .bind(&decision.reason)
                .bind(serde_json::to_value(&decision.evidence).map_err(|_| TaxonomyError::Unavailable)?)
                .bind(actor_id)
                .execute(&mut *tx).await?;
        }
        let recorded_at: DateTime<Utc> = sqlx::query_scalar("SELECT COALESCE(max(recorded_at),clock_timestamp()) FROM catalog_group_rule_matches WHERE group_id=$1 AND group_version=$2 AND policy_version=$3 AND input_digest=$4")
            .bind(group_id).bind(context.group_version).bind(context.policy.version).bind(&input_digest)
            .fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(RuleMatchResult {
            group_id: group_id.into(),
            group_version: context.group_version,
            policy_version: context.policy.version,
            suggestion_state: suggestion_state.into(),
            decisions,
            recorded_at,
        })
    }
    pub async fn record_taxonomy_analysis(
        &self,
        preview: &Preview,
        response: &AnalysisOutput,
    ) -> Result<RecordOutcome, TaxonomyError> {
        let request_id = format!("context_{}", preview.context_digest);
        self.record_taxonomy_analysis_request(preview, response, &request_id)
            .await
    }
    pub async fn record_taxonomy_analysis_request(
        &self,
        preview: &Preview,
        response: &AnalysisOutput,
        request_id: &str,
    ) -> Result<RecordOutcome, TaxonomyError> {
        self.record_analysis_inner(preview, response, request_id, None)
            .await
    }
    pub async fn record_installed_analysis(
        &self,
        preview: &Preview,
        response: &AnalysisOutput,
        request_id: &str,
        provider: &str,
    ) -> Result<RecordOutcome, TaxonomyError> {
        if !valid_rule_key(provider) || provider == "deterministic_fixture" {
            return Err(TaxonomyError::Unavailable);
        }
        self.record_analysis_inner(preview, response, request_id, Some(provider))
            .await
    }
    async fn record_analysis_inner(
        &self,
        preview: &Preview,
        response: &AnalysisOutput,
        request_id: &str,
        provider: Option<&str>,
    ) -> Result<RecordOutcome, TaxonomyError> {
        if request_id.is_empty()
            || request_id.len() > 128
            || !request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        {
            return Err(invalid("分析请求键格式无效"));
        }
        response.validate(preview, Utc::now())?;
        let mut tx = self.pool.begin().await?;
        self.authorize_taxonomy(&mut tx, true, fixture_audit())
            .await?;
        // 所有资格读取也先锁政策。提示词修改不能从提交检查与落库之间穿过。
        sqlx::query("SELECT version FROM catalog_taxonomy_policy WHERE singleton FOR SHARE")
            .fetch_one(&mut *tx)
            .await?;
        sqlx::query("SELECT id FROM catalog_sites WHERE id=$1 FOR SHARE")
            .bind(&preview.data.site_id)
            .fetch_one(&mut *tx)
            .await?;
        sqlx::query("SELECT id FROM catalog_groups WHERE id=$1 FOR UPDATE")
            .bind(&preview.data.group_id)
            .fetch_one(&mut *tx)
            .await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,707016))")
            .bind(format!("{}:{}", preview.data.group_id, request_id))
            .execute(&mut *tx)
            .await?;
        let current = context(&mut tx, &preview.data.group_id).await?;
        if current != preview.data || current.clone().preview(preview.issued_at)? != *preview {
            return Err(TaxonomyError::Stale);
        }
        response.validate(preview, Utc::now())?;
        let data = serde_json::to_value(&current).map_err(|_| TaxonomyError::Unavailable)?;
        let mut output = serde_json::to_value(response).map_err(|_| TaxonomyError::Unavailable)?;
        if let Some(provider) = provider {
            output["_provider"] = serde_json::json!(provider);
        }
        let prior=sqlx::query("SELECT context,response FROM catalog_analyses WHERE group_id=$1 AND request_id=$2 FOR UPDATE")
            .bind(&current.group_id).bind(request_id).fetch_optional(&mut *tx).await?;
        if let Some(prior) = prior {
            if prior.try_get::<Value, _>("context")? != data
                || (provider.is_none() && prior.try_get::<Value, _>("response")? != output)
            {
                return Err(TaxonomyError::Conflict);
            }
            return Ok(RecordOutcome::AlreadyRecorded);
        }
        let analysis_id:String=sqlx::query_scalar("INSERT INTO catalog_analyses(group_id,site_id,group_version,site_version,policy_version,context,response,expires_at,request_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id")
            .bind(&current.group_id).bind(&current.site_id).bind(current.group_version).bind(current.site_version).bind(current.policy.version).bind(data).bind(output).bind(preview.expires_at).bind(request_id).fetch_one(&mut *tx).await?;
        for decision in response
            .decisions
            .iter()
            .filter(|d| d.kind == RuleKind::Tag)
        {
            let evidence: Vec<_> = current
                .evidence
                .iter()
                .filter(|e| decision.evidence_keys.contains(&e.key))
                .collect();
            sqlx::query("INSERT INTO catalog_suggestions(group_id,tag_key,verdict,confidence,reason,evidence,analysis_id,rule_version,evidence_keys) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)")
                .bind(&current.group_id).bind(&decision.key).bind(decision.verdict.as_str()).bind(i16::from(decision.confidence)).bind(&decision.reason).bind(serde_json::to_string(&evidence).map_err(|_|TaxonomyError::Unavailable)?)
                .bind(&analysis_id).bind(decision.rule_version).bind(serde_json::json!(decision.evidence_keys)).execute(&mut *tx).await?;
        }
        self.audit_taxonomy(&mut tx).await?;
        tx.commit().await?;
        Ok(RecordOutcome::Recorded)
    }
}

impl Catalog {
    /// 完整候选历史包含一级分类决策；它与人工确认、实测结果独立。
    #[cfg(feature = "postgres-integration")]
    pub async fn taxonomy_analyses(
        &self,
        group_id: &str,
    ) -> Result<Vec<AnalysisRecord>, TaxonomyError> {
        let rows=sqlx::query("SELECT id,context,response,created_at,expires_at FROM catalog_analyses WHERE group_id=$1 ORDER BY created_at DESC,id DESC LIMIT 100")
            .bind(group_id).fetch_all(&self.pool).await?;
        rows.into_iter()
            .map(|r| {
                Ok(AnalysisRecord {
                    id: r.try_get("id")?,
                    context: serde_json::from_value(r.try_get("context")?)
                        .map_err(|_| TaxonomyError::Unavailable)?,
                    response: serde_json::from_value(public_response(r.try_get("response")?))
                        .map_err(|_| TaxonomyError::Unavailable)?,
                    created_at: r.try_get("created_at")?,
                    expires_at: r.try_get("expires_at")?,
                })
            })
            .collect()
    }
}

fn fixture_audit() -> Audit {
    Audit {
        actor: "internal_fixture".into(),
        source: "fixture".into(),
    }
}

/// 白名单只接受有来源状态的已解析分类、分组名与模型名；不复制任意嵌套字段。
pub fn safe_source_projection(payload: &Value) -> Value {
    fn short(v: &Value) -> Option<String> {
        v.as_str().filter(|s| s.len() <= 200).map(str::to_owned)
    }
    fn published<'a>(p: &'a Value, k: &str) -> Option<&'a Value> {
        let v = p.get(k)?;
        (v.get("state")?.as_str()? == "reported")
            .then(|| v.get("value"))
            .flatten()
    }
    let payload = payload.get("fields").unwrap_or(payload);
    let category = published(payload, "category").and_then(short);
    let models = published(payload, "declared_models")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .take(64)
                .filter_map(|m| short(&m["name"]))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let groups = published(payload, "groups")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .take(64)
                .filter_map(|g| {
                    Some(serde_json::json!({"key":short(&g["key"])?,"name":short(&g["name"])}))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    serde_json::json!({"category":category,"declared_models":models,"groups":groups,"kind":"supplier_claim","projection":"catalog.source.v1"})
}
impl Catalog {
    async fn authorize_taxonomy(
        &self,
        connection: &mut PgConnection,
        write: bool,
        fallback: Audit,
    ) -> Result<Audit, TaxonomyError> {
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *connection)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *connection)
            .await?;
        if let Some(identity) = &self.identity {
            let actor = identity.installation(connection, write).await?;
            return Ok(Audit {
                actor: format!("user:{}", actor.id),
                source: "installation:cookie:taxonomy.v1".into(),
            });
        }
        // 无身份调用仅留给本模块集成夹具，不开放正式 HTTP 或 Worker 后门。
        if cfg!(any(test, feature = "postgres-integration")) {
            return Ok(fallback);
        }
        Err(TaxonomyError::Unauthenticated)
    }
    async fn authorize_taxonomy_inference(
        &self,
        connection: &mut PgConnection,
    ) -> Result<(), TaxonomyError> {
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *connection)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *connection)
            .await?;
        if let Some(identity) = &self.identity {
            let actor = identity.lock(connection).await?;
            if actor.role != api_manger_access::Role::Administrator {
                return Err(TaxonomyError::Forbidden);
            }
            return Ok(());
        }
        if cfg!(any(test, feature = "postgres-integration")) {
            return Ok(());
        }
        Err(TaxonomyError::Unauthenticated)
    }
    async fn audit_taxonomy(&self, connection: &mut PgConnection) -> Result<(), TaxonomyError> {
        if let Some(identity) = &self.identity {
            let version: i64 =
                sqlx::query_scalar("SELECT version FROM catalog_taxonomy_policy WHERE singleton")
                    .fetch_one(&mut *connection)
                    .await?;
            identity
                .audit_resource(
                    connection,
                    None,
                    "taxonomy_write",
                    "installation:taxonomy",
                    version,
                    "committed",
                )
                .await?;
        }
        Ok(())
    }
    pub(crate) async fn create_legacy_taxonomy_tag(
        &self,
        input: crate::CreateTag,
    ) -> Result<crate::Tag, crate::Error> {
        let mut tx = self.pool.begin().await?;
        let actor = self
            .authorize_taxonomy(&mut tx, true, fixture_audit())
            .await?;
        audit(&mut tx, &actor).await?;
        sqlx::query("SELECT version FROM catalog_taxonomy_policy WHERE singleton FOR UPDATE")
            .fetch_one(&mut *tx)
            .await?;
        let p = policy(&mut tx).await?;
        let rule = Rule {
            kind: RuleKind::Tag,
            key: input.key.clone(),
            category_key: Some(input.category_key.clone()),
            version: 1,
            configuration: RuleConfiguration {
                group_match: None,
                name: input.name,
                description: input.description,
                include_keywords: vec![],
                exclude_keywords: vec![],
                match_prompt: input.match_prompt,
                exclude_prompt: input.exclude_prompt,
                positive_examples: vec![],
                negative_examples: vec![],
                active: true,
            },
        };
        if !valid_rule_key(&rule.key)
            || p.rules.len() >= MAX_RULES
            || !p.rules.iter().any(|r| {
                r.kind == RuleKind::Category
                    && r.configuration.active
                    && r.key == input.category_key
            })
        {
            return Err(crate::Error::Invalid);
        }
        validate_rule_template(&rule, &p.template)?;
        let c = rule.configuration;
        let tag=sqlx::query_as("INSERT INTO catalog_tags(key,name,category_key,description,match_prompt,exclude_prompt) VALUES($1,$2,$3,$4,$5,$6) RETURNING key,name,category_key,active,description,match_prompt,exclude_prompt")
            .bind(rule.key).bind(c.name).bind(input.category_key).bind(c.description).bind(c.match_prompt).bind(c.exclude_prompt).fetch_one(&mut *tx).await?;
        self.audit_taxonomy(&mut tx).await?;
        tx.commit().await?;
        Ok(tag)
    }
    /// 当前状态和历史元数据；永远不返回 Context/通用 snapshot payload。
    pub async fn taxonomy_analysis_page(
        &self,
        group_id: &str,
        after: Option<&str>,
    ) -> Result<Value, TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        self.authorize_taxonomy(&mut tx, false, fixture_audit())
            .await?;
        sqlx::query("SELECT id FROM catalog_groups WHERE id=$1")
            .bind(group_id)
            .fetch_one(&mut *tx)
            .await?;
        let rows=sqlx::query("SELECT a.id,a.response,a.created_at,a.expires_at,a.policy_version,a.group_version,ARRAY(SELECT tag_key FROM catalog_current_suggestions s WHERE s.analysis_id=a.id ORDER BY tag_key) current_tags FROM catalog_analyses a WHERE group_id=$1 AND ($2::text IS NULL OR a.id COLLATE \"C\">$2 COLLATE \"C\") ORDER BY a.id COLLATE \"C\" LIMIT 51")
            .bind(group_id).bind(after).fetch_all(&mut *tx).await?;
        let has_more = rows.len() > 50;
        let items=rows.iter().take(50).map(|r|Ok(serde_json::json!({"id":r.try_get::<String,_>("id")?,"record_kind":"candidate_suggestion","provider":saved_provider(&r.try_get::<Value,_>("response")?),"response":public_response(r.try_get::<Value,_>("response")?),"created_at":r.try_get::<chrono::DateTime<Utc>,_>("created_at")?,"expires_at":r.try_get::<chrono::DateTime<Utc>,_>("expires_at")?,"policy_version":r.try_get::<i64,_>("policy_version")?,"group_version":r.try_get::<i64,_>("group_version")?,"current_tag_keys":r.try_get::<Vec<String>,_>("current_tags")?}))).collect::<Result<Vec<_>,TaxonomyError>>()?;
        let next = if has_more {
            items.last().and_then(|v| v.get("id")).cloned()
        } else {
            None
        };
        Ok(serde_json::json!({"items":items,"next_after":next,"limit":50}))
    }
}

/// 目录显示保留来源的金额、单位和字段出处，扩展字段从不穿过 HTTP 边界。
pub(crate) fn safe_catalog_source(payload: &Value) -> Value {
    fn text(v: &Value) -> Value {
        v.as_str()
            .filter(|s| s.len() <= 2048)
            .map(|s| Value::String(s.into()))
            .unwrap_or(Value::Null)
    }
    fn fields(v: &Value, keys: &[&str]) -> Value {
        let mut o = serde_json::Map::new();
        for k in keys {
            o.insert((*k).into(), text(&v[*k]));
        }
        Value::Object(o)
    }
    fn url(v: &Value) -> Value {
        let Some(raw) = v.as_str().filter(|s| s.len() <= 2048) else {
            return Value::Null;
        };
        let valid = url::Url::parse(raw).ok().is_some_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.has_host()
                && u.username().is_empty()
                && u.password().is_none()
        });
        if !valid {
            return Value::Null;
        }
        Value::String(raw.split(['?', '#']).next().unwrap_or_default().into())
    }
    let mut out = serde_json::Map::new();
    for key in [
        "website_url",
        "api_url",
        "pricing_url",
        "category",
        "declared_models",
        "detected_models",
        "groups",
        "recharge",
    ] {
        let node = &payload.get("fields").unwrap_or(payload)[key];
        let raw = &node["value"];
        let value = match key {
            "website_url" | "api_url" | "pricing_url" => url(raw),
            "category" => text(raw),
            "declared_models" => raw
                .as_array()
                .map(|a| {
                    Value::Array(
                        a.iter()
                            .take(256)
                            .map(|v| {
                                fields(
                                    v,
                                    &[
                                        "name",
                                        "price",
                                        "model_ratio",
                                        "completion_ratio",
                                        "billing_unit",
                                        "currency",
                                    ],
                                )
                            })
                            .collect(),
                    )
                })
                .unwrap_or(Value::Null),
            "detected_models" => raw
                .as_array()
                .map(|a| Value::Array(a.iter().take(256).map(text).collect()))
                .unwrap_or(Value::Null),
            "groups" => raw
                .as_array()
                .map(|a| {
                    Value::Array(
                        a.iter()
                            .take(256)
                            .map(|v| fields(v, &["key", "name", "multiplier"]))
                            .collect(),
                    )
                })
                .unwrap_or(Value::Null),
            "recharge" => fields(
                raw,
                &["paid", "paid_currency", "credited", "credited_currency"],
            ),
            _ => Value::Null,
        };
        out.insert(key.into(),serde_json::json!({"state":text(&node["state"]),"value":value,"source_url":url(&node["source_url"]),"captured_at":text(&node["captured_at"])}));
    }
    serde_json::json!({"claimed_entry_url":url(&payload["claimed_entry_url"]),"fields":out,"projection":"catalog.source.v1"})
}

impl Catalog {
    pub async fn taxonomy_analysis_receipt(
        &self,
        group_id: &str,
        context_digest: &str,
    ) -> Result<Value, TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        self.authorize_taxonomy(&mut tx, false, fixture_audit())
            .await?;
        let row=sqlx::query("SELECT id,expires_at FROM catalog_analyses WHERE group_id=$1 AND response->>'context_digest'=$2 ORDER BY created_at DESC,id DESC LIMIT 1").bind(group_id).bind(context_digest).fetch_one(&mut *tx).await?;
        Ok(
            serde_json::json!({"id":row.try_get::<String,_>("id")?,"expires_at":row.try_get::<chrono::DateTime<Utc>,_>("expires_at")?}),
        )
    }
    pub async fn taxonomy_analysis_request_receipt(
        &self,
        group_id: &str,
        request_id: &str,
    ) -> Result<Value, TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        self.authorize_taxonomy(&mut tx, false, fixture_audit())
            .await?;
        let row = sqlx::query(
            "SELECT id,expires_at FROM catalog_analyses WHERE group_id=$1 AND request_id=$2",
        )
        .bind(group_id)
        .bind(request_id)
        .fetch_one(&mut *tx)
        .await?;
        Ok(
            serde_json::json!({"id":row.try_get::<String,_>("id")?,"expires_at":row.try_get::<chrono::DateTime<Utc>,_>("expires_at")?}),
        )
    }
}

fn public_response(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.remove("_provider");
    }
    v
}
fn saved_provider(v: &Value) -> &str {
    v.get("_provider")
        .and_then(Value::as_str)
        .unwrap_or("deterministic_fixture")
}
impl Catalog {
    pub async fn prepare_taxonomy_inference(
        &self,
        preview: &Preview,
        key: &str,
    ) -> Result<Option<Value>, TaxonomyError> {
        if key.is_empty()
            || key.len() > 128
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        {
            return Err(invalid("分析请求键格式无效"));
        }
        let mut tx = self.pool.begin().await?;
        self.authorize_taxonomy_inference(&mut tx).await?;
        let current = context(&mut tx, &preview.data.group_id).await?;
        if current != preview.data {
            return Err(TaxonomyError::Stale);
        }
        let row=sqlx::query("SELECT id,context,response,expires_at FROM catalog_analyses WHERE group_id=$1 AND request_id=$2").bind(&current.group_id).bind(key).fetch_optional(&mut *tx).await?;
        if let Some(row) = row {
            if row.try_get::<Value, _>("context")?
                != serde_json::to_value(current).map_err(|_| TaxonomyError::Unavailable)?
            {
                return Err(TaxonomyError::Conflict);
            }
            let expires: chrono::DateTime<Utc> = row.try_get("expires_at")?;
            let output: Value = row.try_get("response")?;
            let result = serde_json::json!({"outcome":"already_recorded","request_id":key,"provider":saved_provider(&output),"measured":false,"response":public_response(output.clone()),"receipt":{"id":row.try_get::<String,_>("id")?,"expires_at":expires}});
            return Ok(Some(result));
        }
        tx.commit().await?;
        Ok(None)
    }
}

#[cfg(test)]
mod projection_tests {
    use super::*;
    #[test]
    fn preserves_source_envelope_and_units_without_generic_snapshot_fields() {
        let raw = serde_json::json!({"claimed_entry_url":"https://source.invalid?token=hidden","fields":{
            "token":"private","tools":["write"],
            "declared_models":{"state":"not_published","value":null},
            "detected_models":{"state":"reported","value":["detected-only"]},
            "groups":{"state":"reported","value":[{"key":"codex","name":"Codex","multiplier":"0.25","secret":"private"}]},
            "recharge":{"state":"reported","value":{"paid":"1","paid_currency":"CNY","credited":"10","credited_currency":"USD"}}
        }});
        let public = safe_catalog_source(&raw);
        assert_eq!(public["claimed_entry_url"], "https://source.invalid");
        assert_eq!(
            public["fields"]["detected_models"]["value"][0],
            "detected-only"
        );
        assert_eq!(
            public["fields"]["declared_models"]["state"],
            "not_published"
        );
        assert_eq!(public["fields"]["groups"]["value"][0]["multiplier"], "0.25");
        assert_eq!(
            public["fields"]["recharge"]["value"]["paid_currency"],
            "CNY"
        );
        assert!(!public.to_string().contains("private"));
        assert!(!public.to_string().contains("hidden"));
        assert!(!public.to_string().contains("tools"));
        let provider = safe_source_projection(&raw);
        assert_eq!(provider["groups"][0]["key"], "codex");
        assert!(!provider.to_string().contains("private"));
        assert!(!provider.to_string().contains("tools"));
    }
}
