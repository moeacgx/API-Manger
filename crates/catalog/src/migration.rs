//! 隔离迁移领域适配；由调用方提供短事务，业务变更和迁移回执必须共同提交。
use crate::{
    Error,
    domain::{normalize_entry, valid_name},
};
use api_manger_access::authorization::RequestIdentity;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Draft {
    Site {
        id: String,
        name: String,
        entry: String,
        source: String,
        old_key: String,
    },
    Group {
        id: String,
        parent: String,
        key: String,
        name: String,
    },
    Line {
        id: String,
        parent: String,
        key: String,
    },
    GroupTags {
        id: String,
        parent: String,
        source: String,
        group_key: String,
        category_key: String,
        tag_keys: Vec<String>,
    },
}

impl Draft {
    pub fn id(&self) -> &str {
        match self {
            Self::Site { id, .. }
            | Self::Group { id, .. }
            | Self::Line { id, .. }
            | Self::GroupTags { id, .. } => id,
        }
    }
    pub fn parent(&self) -> Option<&str> {
        match self {
            Self::Site { .. } => None,
            Self::Group { parent, .. } | Self::Line { parent, .. } => Some(parent),
            Self::GroupTags { .. } => None,
        }
    }
    pub fn order(&self) -> u8 {
        match self {
            Self::Site { .. } => 0,
            Self::Group { .. } => 1,
            Self::Line { .. } => 2,
            Self::GroupTags { .. } => 3,
        }
    }
    fn table(&self) -> &'static str {
        match self {
            Self::Site { .. } => "catalog_sites",
            Self::Group { .. } => "catalog_groups",
            Self::Line { .. } => "catalog_lines",
            Self::GroupTags { .. } => "catalog_groups",
        }
    }

    /// 返回完整当前对象及来源身份；包括未增加版本号的人工变更。
    pub async fn state(&self, conn: &mut PgConnection) -> Result<Option<Value>, Error> {
        let state: Option<Value> = sqlx::query_scalar(&format!(
            "SELECT to_jsonb(o) FROM {} o WHERE id=$1 FOR UPDATE",
            self.table()
        ))
        .bind(self.id())
        .fetch_optional(&mut *conn)
        .await?;
        if let Self::GroupTags { id, .. } = self {
            let Some(row) = state else {
                return Ok(None);
            };
            let tags: Vec<String> = sqlx::query_scalar(
                "SELECT tag_key FROM catalog_group_tags WHERE group_id=$1 ORDER BY tag_key FOR UPDATE",
            )
            .bind(id)
            .fetch_all(&mut *conn)
            .await?;
            let sources: Vec<Value> = sqlx::query_scalar(
                "SELECT to_jsonb(cs) FROM catalog_sources cs JOIN catalog_groups g ON g.site_id=cs.site_id WHERE g.id=$1 ORDER BY cs.id FOR UPDATE OF cs",
            )
            .bind(id)
            .fetch_all(&mut *conn)
            .await?;
            return Ok(Some(json!({"group":row,"tags":tags,"sources":sources})));
        }
        if let Self::Site { id, .. } = self
            && let Some(row) = state
        {
            let aliases: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(i) FROM catalog_identities i WHERE site_id=$1 ORDER BY entry_url FOR UPDATE")
                    .bind(id).fetch_all(&mut *conn).await?;
            let sources: Vec<Value> = sqlx::query_scalar(
                "SELECT to_jsonb(s) FROM catalog_sources s WHERE site_id=$1 ORDER BY id FOR UPDATE",
            )
            .bind(id)
            .fetch_all(conn)
            .await?;
            return Ok(Some(
                json!({"row": row,"aliases":aliases,"sources":sources}),
            ));
        }
        Ok(state)
    }

    /// 有相同身份、同名异址或手工对象时返回固定原因，不覆盖、不认领。
    pub async fn conflict(&self, conn: &mut PgConnection) -> Result<Option<&'static str>, Error> {
        if self.state(conn).await?.is_some() && !matches!(self, Self::GroupTags { .. }) {
            return Ok(Some("object_already_exists"));
        }
        let exists: bool = match self {
            Self::Site {name,entry,..} => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_sites WHERE lower(name)=lower($1) OR entry_url=$2 UNION ALL SELECT 1 FROM catalog_identities WHERE entry_url=$2)")
                .bind(name).bind(entry).fetch_one(conn).await?,
            Self::Group {parent,key,..} => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_groups WHERE site_id=$1 AND upstream_key=$2)")
                .bind(parent).bind(key).fetch_one(conn).await?,
            Self::Line {parent,key,..} => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_lines WHERE group_id=$1 AND model_key=$2)")
                .bind(parent).bind(key).fetch_one(conn).await?,
            Self::GroupTags {
                id,
                source,
                group_key,
                category_key,
                tag_keys,
                ..
            } => {
                let matches: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM catalog_groups g JOIN catalog_sources cs ON cs.site_id=g.site_id WHERE g.id=$1 AND g.upstream_key=$2 AND g.version=1 AND cs.source=$3 AND g.category_key IS NULL AND NOT EXISTS(SELECT 1 FROM catalog_group_tags gt WHERE gt.group_id=g.id)) AND (SELECT count(*)=1 FROM catalog_sources cs JOIN catalog_groups g ON g.site_id=cs.site_id WHERE g.id=$1 AND cs.source=$3)",
                )
                .bind(id)
                .bind(group_key)
                .bind(source)
                .fetch_one(&mut *conn)
                .await?;
                if !matches || tag_keys.is_empty() {
                    return Ok(Some("group_identity_or_classification_conflict"));
                }
                let valid: Vec<String> = sqlx::query_scalar(
                    "SELECT key FROM catalog_tags WHERE key=ANY($1) AND active AND category_key=$2 FOR SHARE",
                )
                .bind(tag_keys)
                .bind(category_key)
                .fetch_all(&mut *conn)
                .await?;
                let category_active: Option<bool> = sqlx::query_scalar(
                    "SELECT active FROM catalog_categories WHERE key=$1 FOR SHARE",
                )
                .bind(category_key)
                .fetch_one(&mut *conn)
                .await?;
                if category_active != Some(true)
                    || valid.len() != tag_keys.len()
                    || tag_keys.iter().any(|key| !valid.contains(key))
                {
                    return Ok(Some("tag_inactive_or_category_conflict"));
                }
                false
            }
        };
        Ok(exists.then_some("manual_or_identity_conflict"))
    }

    /// 仅创建保守草案；当前资格不能从旧输入继承。
    pub async fn create(
        &self,
        conn: &mut PgConnection,
        identity: &RequestIdentity,
    ) -> Result<Value, Error> {
        identity.installation(conn, true).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(20002)")
            .execute(&mut *conn)
            .await?;
        if self.conflict(conn).await?.is_some() {
            return Err(Error::Conflict);
        }
        match self {
            Self::Site {
                id,
                name,
                entry,
                source,
                old_key,
            } => {
                if !valid_name(name) || normalize_entry(entry)? != *entry {
                    return Err(Error::Invalid);
                }
                sqlx::query("INSERT INTO catalog_sites(id,name,entry_url,collected,review_required,authorization_state) VALUES($1,$2,$3,false,true,'unconfigured')")
                    .bind(id).bind(name).bind(entry).execute(&mut *conn).await?;
                sqlx::query("INSERT INTO catalog_identities(entry_url,site_id,confirmed_by) VALUES($1,$2,'entry')")
                    .bind(entry).bind(id).execute(&mut *conn).await?;
                sqlx::query(
                    "INSERT INTO catalog_sources(id,source,stable_id,site_id) VALUES($1,$2,$3,$1)",
                )
                .bind(id)
                .bind(source)
                .bind(old_key)
                .execute(&mut *conn)
                .await?;
            }
            Self::Group {
                id,
                parent,
                key,
                name,
            } => {
                if !valid_name(name) || key.is_empty() {
                    return Err(Error::Invalid);
                }
                sqlx::query("INSERT INTO catalog_groups(id,site_id,upstream_key,name,listed) VALUES($1,$2,$3,$4,false)")
                    .bind(id).bind(parent).bind(key).bind(name).execute(&mut *conn).await?;
            }
            Self::Line { id, parent, key } => {
                if !valid_name(key) {
                    return Err(Error::Invalid);
                }
                sqlx::query("INSERT INTO catalog_lines(id,group_id,model_key,model_name,listed) VALUES($1,$2,$3,$3,false)")
                    .bind(id).bind(parent).bind(key).execute(&mut *conn).await?;
            }
            Self::GroupTags {
                id,
                category_key,
                tag_keys,
                ..
            } => {
                let changed = sqlx::query("UPDATE catalog_groups SET category_key=$2,version=version+1 WHERE id=$1 AND category_key IS NULL AND version=1")
                    .bind(id).bind(category_key).execute(&mut *conn).await?;
                if changed.rows_affected() != 1 {
                    return Err(Error::Conflict);
                }
                for key in tag_keys {
                    sqlx::query("INSERT INTO catalog_group_tags(group_id,tag_key) VALUES($1,$2)")
                        .bind(id)
                        .bind(key)
                        .execute(&mut *conn)
                        .await?;
                }
            }
        }
        identity
            .audit_resource(
                conn,
                None,
                "catalog_write",
                self.id(),
                if matches!(self, Self::GroupTags { .. }) {
                    2
                } else {
                    1
                },
                "committed",
            )
            .await?;
        self.state(conn).await?.ok_or(Error::Unavailable)
    }

    /// 基线内所有已知引用都必须不存在；无法证明未使用时保留原对象。
    pub async fn rollback_reason(
        &self,
        conn: &mut PgConnection,
        written: &Value,
        retractable_children: &[String],
    ) -> Result<Option<&'static str>, Error> {
        if self.state(conn).await?.as_ref() != Some(written) {
            return Ok(Some("edited_or_version_changed"));
        }
        let used: bool = match self {
            Self::Site {id,..} => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_groups WHERE site_id=$1 AND NOT(id=ANY($2)) UNION ALL SELECT 1 FROM intake_jobs WHERE site_id=$1 UNION ALL SELECT 1 FROM catalog_snapshots s JOIN catalog_sources c ON c.id=s.source_id WHERE c.site_id=$1 UNION ALL SELECT 1 FROM catalog_favorites WHERE site_id=$1 UNION ALL SELECT 1 FROM catalog_site_icons WHERE site_id=$1 UNION ALL SELECT 1 FROM catalog_analyses WHERE site_id=$1)")
                .bind(id).bind(retractable_children).fetch_one(conn).await?,
            Self::Group {id,..} => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_lines WHERE group_id=$1 AND NOT(id=ANY($2)) UNION ALL SELECT 1 FROM catalog_group_tags WHERE group_id=$1 UNION ALL SELECT 1 FROM catalog_suggestions WHERE group_id=$1 UNION ALL SELECT 1 FROM catalog_admin_evidence WHERE group_id=$1 UNION ALL SELECT 1 FROM catalog_analyses WHERE group_id=$1)")
                .bind(id).bind(retractable_children).fetch_one(conn).await?,
            Self::Line {id,..} => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_quotes WHERE line_id=$1 UNION ALL SELECT 1 FROM intake_jobs WHERE line_id=$1 UNION ALL SELECT 1 FROM intake_execution_items WHERE line_id=$1 UNION ALL SELECT 1 FROM intake_executions UNION ALL SELECT 1 FROM quality_targets WHERE line_id=$1 UNION ALL SELECT 1 FROM quality_plan_scopes WHERE line_id=$1 UNION ALL SELECT 1 FROM quality_line_budgets WHERE line_id=$1 UNION ALL SELECT 1 FROM quality_jobs WHERE line_id=$1 UNION ALL SELECT 1 FROM quality_artifacts WHERE line_id=$1)")
                .bind(id).fetch_one(conn).await?,
            Self::GroupTags { id, tag_keys, .. } => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM intake_jobs j JOIN catalog_lines l ON l.id=j.line_id WHERE l.group_id=$1 UNION ALL SELECT 1 FROM catalog_suggestions WHERE group_id=$1 UNION ALL SELECT 1 FROM catalog_admin_evidence WHERE group_id=$1 UNION ALL SELECT 1 FROM catalog_analyses WHERE group_id=$1 UNION ALL SELECT 1 FROM intake_executions UNION ALL SELECT 1 FROM intake_rule_versions WHERE spec->'tag_keys' ?| $2::text[])")
                .bind(id).bind(tag_keys).fetch_one(conn).await?,
        };
        Ok(used.then_some("external_use_or_children"))
    }

    /// 调用方必须先证明批次所有权；这里再次锁定并核对对象，绝不执行级联删除。
    pub async fn retract(
        &self,
        conn: &mut PgConnection,
        identity: &RequestIdentity,
        written: &Value,
    ) -> Result<(), Error> {
        identity.installation(conn, true).await?;
        if self.rollback_reason(conn, written, &[]).await?.is_some() {
            return Err(Error::Conflict);
        }
        if let Self::GroupTags { id, tag_keys, .. } = self {
            sqlx::query("DELETE FROM catalog_group_tags WHERE group_id=$1 AND tag_key=ANY($2)")
                .bind(id)
                .bind(tag_keys)
                .execute(&mut *conn)
                .await?;
            let changed = sqlx::query("UPDATE catalog_groups SET category_key=NULL,version=version+1 WHERE id=$1 AND version=2")
                .bind(id)
                .execute(&mut *conn)
                .await?;
            if changed.rows_affected() != 1 {
                return Err(Error::Conflict);
            }
            identity
                .audit_resource(conn, None, "catalog_write", self.id(), 3, "committed")
                .await?;
            return Ok(());
        }
        if let Self::Site { id, .. } = self {
            sqlx::query("DELETE FROM catalog_sources WHERE id=$1 AND site_id=$1")
                .bind(id)
                .execute(&mut *conn)
                .await?;
            sqlx::query("DELETE FROM catalog_identities WHERE site_id=$1")
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
        sqlx::query(&format!(
            "DELETE FROM {} WHERE id=$1 AND version=1",
            self.table()
        ))
        .bind(self.id())
        .execute(&mut *conn)
        .await?;
        identity
            .audit_resource(conn, None, "catalog_write", self.id(), 1, "committed")
            .await?;
        Ok(())
    }
}
