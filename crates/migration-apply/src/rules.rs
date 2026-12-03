//! 受信装配提供注册查询；没有默认表、环境变量或客户端自报的隔离证明。
use super::*;
use api_manger_intake::postgres::migration as intake;
use std::{future::Future, pin::Pin, sync::Arc};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RegisteredGroup {
    pub instance_id: i64,
    pub target_key: String,
    pub group_key: String,
    pub catalog_group_id: String,
    pub version: i64,
    pub enabled: bool,
    pub origin: String,
}

/// 必须从现有权威注册表读取并持有共享锁至调用方事务结束。
/// 旧基线仅测试装配提供合成实现；产品默认拒绝，不创建第二套注册真相。
pub trait RegisteredGroups: Send + Sync {
    fn lookup<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        target: &'a str,
        group: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<RegisteredGroup>, Error>> + Send + 'a>>;
}

/// 只用于显式隔离夹具。关联表必须由测试装配建立，并以外键绑定到
/// 候选的实例目标、下游模拟注册及目录分组；产品路由不得注册此适配器。
#[derive(Clone, Copy, Debug, Default)]
pub struct IsolatedFixtureRegisteredGroups;

impl RegisteredGroups for IsolatedFixtureRegisteredGroups {
    fn lookup<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        target: &'a str,
        group: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<RegisteredGroup>, Error>> + Send + 'a>> {
        Box::pin(async move {
            let configured: bool = sqlx::query_scalar(
                "SELECT to_regclass('legacy_migration_fixture_groups') IS NOT NULL",
            )
            .fetch_one(&mut *conn)
            .await?;
            if !configured {
                return Ok(None);
            }
            let row = sqlx::query(
                "SELECT a.instance_id,a.stable_key,d.group_id,g.id AS catalog_group_id,\
                        d.version,(d.enabled AND i.enabled) AS enabled,m.origin \
                 FROM legacy_migration_fixture_groups m \
                 JOIN access_instance_targets a \
                   ON a.stable_key=m.target_key AND a.instance_id=m.instance_id \
                 JOIN downstream_simulation_targets d \
                   ON d.instance_id=m.instance_id AND d.group_id=m.group_key \
                      AND d.stable_key=m.target_key \
                 JOIN access_instances i ON i.id=a.instance_id \
                 JOIN catalog_groups g ON g.id=m.catalog_group_id \
                 WHERE m.target_key=$1 AND m.group_key=$2 \
                 FOR SHARE OF m,a,d,i,g",
            )
            .bind(target)
            .bind(group)
            .fetch_optional(conn)
            .await?;
            row.map(|row| {
                Ok(RegisteredGroup {
                    instance_id: row.try_get("instance_id")?,
                    target_key: row.try_get("stable_key")?,
                    group_key: row.try_get("group_id")?,
                    catalog_group_id: row.try_get("catalog_group_id")?,
                    version: row.try_get("version")?,
                    enabled: row.try_get("enabled")?,
                    origin: row.try_get("origin")?,
                })
            })
            .transpose()
        })
    }
}

impl IsolatedMigration {
    pub fn with_registered_groups(mut self, groups: Arc<dyn RegisteredGroups>) -> Self {
        self.groups = Some(groups);
        self
    }

    pub(super) async fn rule_proof(
        &self,
        conn: &mut PgConnection,
        draft: &RuleDraft,
    ) -> Result<(Value, Option<&'static str>), Error> {
        let Some(groups) = &self.groups else {
            return Ok((Value::Null, Some("registered_group_lookup_unavailable")));
        };
        let spec = &draft.reviewed.spec;
        spec.validate()?;
        if spec.enabled || spec.allow_suggested_tags {
            return Err(Error::Input);
        }
        let mapped: Option<i64> = sqlx::query_scalar(
            "SELECT instance_id FROM access_instance_targets WHERE stable_key=$1 FOR SHARE",
        )
        .bind(&spec.target.instance_id)
        .fetch_optional(&mut *conn)
        .await?;
        let scope: i64 = sqlx::query_scalar(
            "SELECT instance_id FROM legacy_migration_controls WHERE scope=$1 FOR SHARE",
        )
        .bind(&self.scope)
        .fetch_one(&mut *conn)
        .await?;
        let Some(instance) = mapped else {
            return Ok((Value::Null, Some("target_mapping_missing")));
        };
        if instance != scope
            || !self
                .identity
                .instances(conn, Permission::Configure)
                .await?
                .contains(&instance)
        {
            return Err(Error::Forbidden);
        }
        let Some(registration) = groups
            .lookup(conn, &spec.target.instance_id, &spec.target.group_id)
            .await?
        else {
            return Ok((Value::Null, Some("registered_group_missing")));
        };
        if registration.instance_id != instance
            || registration.target_key != spec.target.instance_id
            || registration.group_key != spec.target.group_id
        {
            return Ok((Value::Null, Some("registered_group_scope_conflict")));
        }
        let url = url::Url::parse(&registration.origin).map_err(|_| Error::Forbidden)?;
        if !matches!(url.scheme(), "https" | "http")
            || !url
                .host_str()
                .is_some_and(|host| host.ends_with(".invalid"))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(Error::Forbidden);
        }
        if !registration.enabled || registration.version != draft.reviewed.registration_version {
            return Ok((
                Value::Null,
                Some("registration_disabled_or_version_changed"),
            ));
        }
        let group: Option<Value> =
            sqlx::query_scalar("SELECT to_jsonb(g) FROM catalog_groups g WHERE id=$1 FOR SHARE")
                .bind(&registration.catalog_group_id)
                .fetch_optional(&mut *conn)
                .await?;
        let Some(group) = group else {
            return Ok((Value::Null, Some("confirmed_tag_group_missing")));
        };
        let site: Value =
            sqlx::query_scalar("SELECT to_jsonb(s) FROM catalog_sites s WHERE id=$1 FOR SHARE")
                .bind(group["site_id"].as_str())
                .fetch_one(&mut *conn)
                .await?;
        let site_url = site["entry_url"]
            .as_str()
            .and_then(|entry| url::Url::parse(entry).ok());
        if site_url.as_ref().is_none_or(|url| {
            !matches!(url.scheme(), "https" | "http")
                || !url
                    .host_str()
                    .is_some_and(|host| host.ends_with(".invalid"))
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
        }) {
            return Ok((Value::Null, Some("catalog_origin_not_isolated")));
        }
        let tags: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(t) FROM catalog_tags t JOIN catalog_group_tags gt ON gt.tag_key=t.key WHERE gt.group_id=$1 AND t.key=ANY($2) ORDER BY t.key FOR SHARE OF t,gt")
            .bind(&registration.catalog_group_id).bind(&spec.tag_keys).fetch_all(&mut *conn).await?;
        let category: Option<Value> = sqlx::query_scalar(
            "SELECT to_jsonb(c) FROM catalog_categories c WHERE key=$1 FOR SHARE",
        )
        .bind(group["category_key"].as_str())
        .fetch_optional(&mut *conn)
        .await?;
        if tags.len() != spec.tag_keys.len()
            || category.as_ref().is_none_or(|c| c["active"] != true)
            || tags
                .iter()
                .any(|tag| tag["active"] != true || tag["category_key"] != group["category_key"])
        {
            return Ok((Value::Null, Some("tags_not_active_confirmed_same_category")));
        }
        let plan: Option<Value> = sqlx::query_scalar(
            "SELECT spec FROM intake_plans WHERE key=$1 AND version=$2 FOR SHARE",
        )
        .bind(&spec.plan.key)
        .bind(spec.plan.version)
        .fetch_optional(&mut *conn)
        .await?;
        if plan.as_ref() != Some(&json!(spec.plan)) {
            return Ok((Value::Null, Some("simulation_plan_missing_or_conflicting")));
        }
        Ok((
            json!({"registration":registration,"group":group,"site":site,"tags":tags,"category":category,"plan":plan}),
            None,
        ))
    }

    pub(super) async fn rule_preview(
        &self,
        conn: &mut PgConnection,
        draft: &RuleDraft,
    ) -> Result<(Value, Option<String>), Error> {
        let (proof, reason) = self.rule_proof(conn, draft).await?;
        let state = intake::state(conn, &draft.id).await?;
        let reason = reason.or_else(|| state.is_some().then_some("rule_identity_already_exists"));
        Ok((
            json!({"proof":proof,"state":state}),
            reason.map(str::to_owned),
        ))
    }

    pub(super) async fn rule_rollback_reason(
        &self,
        conn: &mut PgConnection,
        draft: &RuleDraft,
        written: &Value,
    ) -> Result<Option<String>, Error> {
        let (proof, reason) = self.rule_proof(conn, draft).await?;
        if let Some(reason) = reason {
            return Ok(Some(reason.into()));
        }
        if proof != written["proof"] {
            return Ok(Some("rule_proof_changed".into()));
        }
        Ok(intake::rollback_reason(conn, &draft.id, &written["state"])
            .await?
            .map(str::to_owned))
    }
}
