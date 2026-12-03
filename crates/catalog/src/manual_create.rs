//! 人工新增只接受当前父级上下文；不复用可上架、可重放的夹具写入路径。
use crate::{
    Catalog, Error, MAX_METADATA_VERSION, MetadataKind, metadata::lock_metadata, metadata_name,
};
use serde::{Deserialize, Serialize};
use sqlx::Row;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ManualKind {
    Group,
    Line,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManualCreate {
    pub expected_parent_version: i64,
    pub stable_key: String,
    pub display_name: String,
}

impl ManualCreate {
    /// 稳定键不可 trim、折叠大小写或重新编码；显示名称使用既有规则。
    pub fn validate(&self) -> Result<String, Error> {
        if !(1..=MAX_METADATA_VERSION).contains(&self.expected_parent_version)
            || self.stable_key.is_empty()
            || self.stable_key.len() > 200
            || self.stable_key.trim() != self.stable_key
            || self.stable_key.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
        metadata_name(&self.display_name)
    }
}

#[derive(Debug, Serialize)]
pub struct ManualCreated {
    pub kind: ManualKind,
    pub id: String,
    pub parent_id: String,
    pub parent_version: i64,
    pub stable_key: String,
    pub display_name: String,
    pub version: i64,
    pub listed: bool,
}

impl Catalog {
    pub async fn create_manual(
        &self,
        kind: ManualKind,
        parent_id: &str,
        input: &ManualCreate,
    ) -> Result<ManualCreated, Error> {
        let name = input.validate()?;
        // 必须有 Cookie 身份；该短事务先重新锁定用户和会话、核验管理员。
        let mut tx = self.metadata_transaction().await?;
        let parent_kind = match kind {
            ManualKind::Group => MetadataKind::Site,
            ManualKind::Line => MetadataKind::Group,
        };
        // 复用站点→分组的锁序，并在父级锁后复核所属站点和当前安全版本。
        let parent = lock_metadata(&mut tx, parent_kind, parent_id).await?;
        if parent.version != input.expected_parent_version {
            return Err(Error::Conflict);
        }
        // 唯一约束处理同父键竞争。没有 upsert，也不改父级资料版本。
        // 分组的空描述与 publication tracking 由现有默认值和事务触发器提供。
        let sql = match kind {
            ManualKind::Group => {
                "INSERT INTO catalog_groups(site_id,upstream_key,name,listed,version) VALUES($1,$2,$3,false,1) RETURNING id,site_id AS parent_id,upstream_key AS stable_key,name AS display_name,version,listed"
            }
            ManualKind::Line => {
                "INSERT INTO catalog_lines(group_id,model_key,model_name,listed,version) VALUES($1,$2,$3,false,1) RETURNING id,group_id AS parent_id,model_key AS stable_key,model_name AS display_name,version,listed"
            }
        };
        let row = sqlx::query(sql)
            .bind(&parent.id)
            .bind(&input.stable_key)
            .bind(&name)
            .fetch_one(&mut *tx)
            .await?;
        let created = ManualCreated {
            kind,
            id: row.try_get("id")?,
            parent_id: row.try_get("parent_id")?,
            parent_version: parent.version,
            stable_key: row.try_get("stable_key")?,
            display_name: row.try_get("display_name")?,
            version: row.try_get("version")?,
            listed: row.try_get("listed")?,
        };
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        // 审计只记录真实实体 ID、版本、操作者和固定结果；不记录键、名称或会话。
        identity
            .audit_resource(
                &mut tx,
                None,
                "catalog_write",
                &created.id,
                created.version,
                "committed",
            )
            .await?;
        identity.activity(&mut tx).await?;
        tx.commit().await?;
        Ok(created)
    }
}
