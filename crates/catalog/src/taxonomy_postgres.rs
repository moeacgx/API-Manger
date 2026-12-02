use crate::{Catalog, taxonomy::*};
use chrono::Utc;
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
            "category_key"
        } else {
            "NULL::text AS category_key"
        };
        let rows=sqlx::query(&format!("SELECT key,{parent},version,name,description,match_prompt,exclude_prompt,active,positive_examples,negative_examples FROM {} ORDER BY key LIMIT 129",kind.table())).fetch_all(&mut *connection).await?;
        for row in rows {
            rules.push(Rule {
                kind,
                key: row.try_get("key")?,
                category_key: row.try_get("category_key")?,
                version: row.try_get("version")?,
                configuration: RuleConfiguration {
                    name: row.try_get("name")?,
                    description: row.try_get("description")?,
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
    let row=sqlx::query("SELECT g.site_id,s.version site_version,g.version group_version,g.name,g.description FROM catalog_groups g JOIN catalog_sites s ON s.id=g.site_id WHERE g.id=$1")
        .bind(group_id).fetch_one(&mut *connection).await?;
    let site_id: String = row.try_get("site_id")?;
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
    let rows=sqlx::query("SELECT s.id,s.payload,s.url,c.source,s.revision_key FROM catalog_snapshots s JOIN catalog_sources c ON c.id=s.source_id WHERE c.site_id=$1 ORDER BY s.id LIMIT 257")
        .bind(&site_id).fetch_all(&mut *connection).await?;
    let mut external_evidence_ids = Vec::new();
    for row in rows {
        let id: String = row.try_get("id")?;
        let key = format!("snapshot:{id}");
        let payload: Value = row.try_get("payload")?;
        external_evidence_ids.push(key.clone());
        evidence.push(Evidence {
            key,
            kind: EvidenceKind::SupplierClaim,
            text: payload.to_string(),
            provenance: format!(
                "{} | {} | {}",
                row.try_get::<String, _>("source")?,
                row.try_get::<String, _>("revision_key")?,
                row.try_get::<String, _>("url")?
            ),
        });
    }
    let rows=sqlx::query("SELECT id,text,actor,source FROM catalog_admin_evidence WHERE group_id=$1 ORDER BY id LIMIT 257").bind(group_id).fetch_all(&mut *connection).await?;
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
    let mut policy = policy(connection).await?;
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
        site_id,
        site_version: row.try_get("site_version")?,
        group_id: group_id.into(),
        group_version: row.try_get("group_version")?,
        group_name,
        group_description,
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
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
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
        rule.configuration.validate()?;
        let mut tx = self.pool.begin().await?;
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
            (",category_key", ",$9")
        } else {
            ("", "")
        };
        let sql = format!(
            "INSERT INTO {}(key,name,description,match_prompt,exclude_prompt,positive_examples,negative_examples,active{columns}) VALUES($1,$2,$3,$4,$5,$6,$7,$8{values})",
            rule.kind.table()
        );
        let query = sqlx::query(&sql)
            .bind(&rule.key)
            .bind(&c.name)
            .bind(&c.description)
            .bind(&c.match_prompt)
            .bind(&c.exclude_prompt)
            .bind(serde_json::json!(c.positive_examples))
            .bind(serde_json::json!(c.negative_examples))
            .bind(c.active);
        if rule.kind == RuleKind::Tag {
            query.bind(&rule.category_key).execute(&mut *tx).await?;
        } else {
            query.execute(&mut *tx).await?;
        }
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
        sqlx::query(&format!("UPDATE {} SET name=$2,description=$3,match_prompt=$4,exclude_prompt=$5,positive_examples=$6,negative_examples=$7,active=$8 WHERE key=$1",kind.table()))
            .bind(key).bind(c.name).bind(c.description).bind(c.match_prompt).bind(c.exclude_prompt).bind(serde_json::json!(c.positive_examples)).bind(serde_json::json!(c.negative_examples)).bind(c.active).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn update_taxonomy_template(
        &self,
        expected_version: i64,
        template: &str,
        actor: Audit,
    ) -> Result<(), TaxonomyError> {
        let mut tx = self.pool.begin().await?;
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
        tx.commit().await?;
        Ok(())
    }
    pub async fn taxonomy_history(
        &self,
        after_revision: i64,
    ) -> Result<Vec<Revision>, TaxonomyError> {
        let rows = sqlx::query(
            "SELECT * FROM catalog_taxonomy_history WHERE revision>$1 ORDER BY revision LIMIT 100",
        )
        .bind(after_revision)
        .fetch_all(&self.pool)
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
        tx.commit().await?;
        Ok(id)
    }
    /// 不写入请求、建议或审计；在同一个只读快照里生成确切上下文。
    pub async fn preview_taxonomy(&self, group_id: &str) -> Result<Preview, TaxonomyError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
        let result = context(&mut tx, group_id).await?.preview(Utc::now())?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn record_taxonomy_analysis(
        &self,
        preview: &Preview,
        response: &AnalysisOutput,
    ) -> Result<RecordOutcome, TaxonomyError> {
        response.validate(preview, Utc::now())?;
        let mut tx = self.pool.begin().await?;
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
        let current = context(&mut tx, &preview.data.group_id).await?;
        if current != preview.data || current.clone().preview(preview.issued_at)? != *preview {
            return Err(TaxonomyError::Stale);
        }
        response.validate(preview, Utc::now())?;
        let data = serde_json::to_value(&current).map_err(|_| TaxonomyError::Unavailable)?;
        let output = serde_json::to_value(response).map_err(|_| TaxonomyError::Unavailable)?;
        let prior=sqlx::query("SELECT context,response FROM catalog_analyses WHERE group_id=$1 AND context_key=md5($2::jsonb::text)")
            .bind(&current.group_id).bind(&data).fetch_optional(&mut *tx).await?;
        if let Some(prior) = prior {
            if prior.try_get::<Value, _>("context")? != data
                || prior.try_get::<Value, _>("response")? != output
            {
                return Err(TaxonomyError::Conflict);
            }
            return Ok(RecordOutcome::AlreadyRecorded);
        }
        let analysis_id:String=sqlx::query_scalar("INSERT INTO catalog_analyses(group_id,site_id,group_version,site_version,policy_version,context,response,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id")
            .bind(&current.group_id).bind(&current.site_id).bind(current.group_version).bind(current.site_version).bind(current.policy.version).bind(data).bind(output).bind(preview.expires_at).fetch_one(&mut *tx).await?;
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
        tx.commit().await?;
        Ok(RecordOutcome::Recorded)
    }
}

impl Catalog {
    /// 完整候选历史包含一级分类决策；它与人工确认、实测结果独立。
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
                    response: serde_json::from_value(r.try_get("response")?)
                        .map_err(|_| TaxonomyError::Unavailable)?,
                    created_at: r.try_get("created_at")?,
                    expires_at: r.try_get("expires_at")?,
                })
            })
            .collect()
    }
}
