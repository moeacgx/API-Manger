//! 管理员展示资料：稳定实体、原版本 CAS，成功变更才记录审计与活动。
use crate::{Catalog, Error};
use api_manger_access::Role;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};

pub const MAX_METADATA_VERSION: i64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MetadataKind {
    Site,
    Group,
    Line,
}
impl MetadataKind {
    fn table(self) -> &'static str {
        match self {
            Self::Site => "catalog_sites",
            Self::Group => "catalog_groups",
            Self::Line => "catalog_lines",
        }
    }
    fn name_column(self) -> &'static str {
        if self == Self::Line {
            "model_name"
        } else {
            "name"
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Metadata {
    pub id: String,
    pub kind: MetadataKind,
    pub version: i64,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_mode: Option<&'static str>,
}

pub enum MetadataIcon {
    Preserve,
    Automatic,
    /// 由 HTTP 层复用发现纯 codec 真解码并重编码后提供。
    Custom {
        bytes: Vec<u8>,
        width: u32,
        height: u32,
    },
}

pub fn metadata_name(value: &str) -> Result<String, Error> {
    // 先拒绝控制字符，避免首尾换行被 trim 隐藏。
    if value.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    let value = value.trim();
    if value.is_empty() || value.len() > 320 || value.chars().count() > 80 {
        return Err(Error::Invalid);
    }
    Ok(value.to_owned())
}

pub(crate) async fn lock_metadata(
    conn: &mut PgConnection,
    kind: MetadataKind,
    id: &str,
) -> Result<Metadata, Error> {
    // 冻结父级后再锁子级，并再次核对所属关系，沿用站点→分组→线路锁序。
    let mut group = None;
    let mut site = None;
    if kind == MetadataKind::Line {
        let row = sqlx::query("SELECT l.group_id,g.site_id FROM catalog_lines l JOIN catalog_groups g ON g.id=l.group_id WHERE l.id=$1")
            .bind(id).fetch_optional(&mut *conn).await?.ok_or(Error::NotFound)?;
        group = Some(row.try_get::<String, _>("group_id")?);
        site = Some(row.try_get::<String, _>("site_id")?);
    } else if kind == MetadataKind::Group {
        site = Some(
            sqlx::query_scalar::<_, String>("SELECT site_id FROM catalog_groups WHERE id=$1")
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?
                .ok_or(Error::NotFound)?,
        );
    }
    if let Some(site) = &site {
        sqlx::query("SELECT id FROM catalog_sites WHERE id=$1 FOR SHARE")
            .bind(site)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(Error::Conflict)?;
    }
    if let Some(group) = &group {
        sqlx::query("SELECT id FROM catalog_groups WHERE id=$1 AND site_id=$2 FOR SHARE")
            .bind(group)
            .bind(&site)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(Error::Conflict)?;
    }
    let scope = match kind {
        MetadataKind::Site => "",
        MetadataKind::Group => " AND site_id=$2",
        MetadataKind::Line => " AND group_id=$2",
    };
    let sql = format!(
        "SELECT id,version,{} AS display_name FROM {} WHERE id=$1{scope} FOR UPDATE",
        kind.name_column(),
        kind.table()
    );
    let mut query = sqlx::query(&sql).bind(id);
    if kind != MetadataKind::Site {
        query = query.bind(if kind == MetadataKind::Group {
            &site
        } else {
            &group
        });
    }
    let row = query
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(Error::NotFound)?;
    let custom: bool = if kind == MetadataKind::Site {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_manual_icons WHERE site_id=$1)")
            .bind(id)
            .fetch_one(&mut *conn)
            .await?
    } else {
        false
    };
    let version = row.try_get("version")?;
    if !(1..=MAX_METADATA_VERSION).contains(&version) {
        return Err(Error::Conflict);
    }
    Ok(Metadata {
        id: row.try_get("id")?,
        kind,
        version,
        display_name: row.try_get("display_name")?,
        icon_mode: (kind == MetadataKind::Site).then_some(if custom {
            "custom"
        } else {
            "automatic"
        }),
    })
}

impl Catalog {
    pub(crate) async fn metadata_transaction(
        &self,
    ) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, Error> {
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await?;
        if identity.lock(&mut tx).await?.role != Role::Administrator {
            return Err(Error::Forbidden);
        }
        Ok(tx)
    }

    pub async fn metadata(&self, kind: MetadataKind, id: &str) -> Result<Metadata, Error> {
        let mut tx = self.metadata_transaction().await?;
        let result = lock_metadata(&mut tx, kind, id).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn update_metadata(
        &self,
        kind: MetadataKind,
        id: &str,
        expected: i64,
        name: &str,
        icon: MetadataIcon,
    ) -> Result<Metadata, Error> {
        let name = metadata_name(name)?;
        if !(1..=MAX_METADATA_VERSION).contains(&expected)
            || (kind != MetadataKind::Site && !matches!(icon, MetadataIcon::Preserve))
        {
            return Err(Error::Invalid);
        }
        if let MetadataIcon::Custom {
            bytes,
            width,
            height,
        } = &icon
            && (bytes.len() > 262_144
                || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                || !(1..=512).contains(width)
                || !(1..=512).contains(height))
        {
            return Err(Error::Invalid);
        }
        let mut tx = self.metadata_transaction().await?;
        let mut current = lock_metadata(&mut tx, kind, id).await?;
        if current.version != expected {
            return Err(Error::Conflict);
        }
        let icon_changed = match &icon {
            MetadataIcon::Preserve => false,
            MetadataIcon::Automatic => current.icon_mode == Some("custom"),
            MetadataIcon::Custom {
                bytes,
                width,
                height,
            } => {
                let same: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_manual_icons WHERE site_id=$1 AND bytes=$2 AND sha256=$3 AND width=$4 AND height=$5)")
                    .bind(id).bind(bytes).bind(format!("{:x}",Sha256::digest(bytes))).bind(*width as i32).bind(*height as i32).fetch_one(&mut *tx).await?;
                !same
            }
        };
        if name == current.display_name && !icon_changed {
            tx.commit().await?;
            return Ok(current);
        }
        if expected == MAX_METADATA_VERSION {
            return Err(Error::Conflict);
        }
        if icon_changed {
            // 全部手选写入共享同一容量锁；固定唯一槽位也在数据库层严格限制上限。
            sqlx::query("SELECT pg_advisory_xact_lock(20004)")
                .execute(&mut *tx)
                .await?;
            match icon {
                MetadataIcon::Automatic => {
                    sqlx::query("DELETE FROM catalog_manual_icons WHERE site_id=$1")
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                    current.icon_mode = Some("automatic");
                }
                MetadataIcon::Custom {
                    bytes,
                    width,
                    height,
                } => {
                    let slot: Option<i32> = sqlx::query_scalar("SELECT COALESCE((SELECT slot FROM catalog_manual_icons WHERE site_id=$1),(SELECT s FROM generate_series(1,128) s WHERE NOT EXISTS(SELECT 1 FROM catalog_manual_icons i WHERE i.slot=s) ORDER BY s LIMIT 1))")
                        .bind(id).fetch_one(&mut *tx).await?;
                    let slot = slot.ok_or(Error::Conflict)?;
                    sqlx::query("INSERT INTO catalog_manual_icons(site_id,slot,sha256,bytes,width,height) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(site_id) DO UPDATE SET sha256=EXCLUDED.sha256,bytes=EXCLUDED.bytes,width=EXCLUDED.width,height=EXCLUDED.height")
                        .bind(id).bind(slot).bind(format!("{:x}",Sha256::digest(&bytes))).bind(bytes).bind(width as i32).bind(height as i32).execute(&mut *tx).await?;
                    current.icon_mode = Some("custom");
                }
                MetadataIcon::Preserve => {}
            }
        }
        let sql = format!(
            "UPDATE {} SET {}=$2,version=version+1 WHERE id=$1 AND version=$3",
            kind.table(),
            kind.name_column()
        );
        if sqlx::query(&sql)
            .bind(id)
            .bind(&name)
            .bind(expected)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            != 1
        {
            return Err(Error::Conflict);
        }
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        identity
            .audit_resource(
                &mut tx,
                None,
                "catalog_write",
                id,
                expected + 1,
                "committed",
            )
            .await?;
        identity.activity(&mut tx).await?;
        tx.commit().await?;
        current.version += 1;
        current.display_name = name;
        Ok(current)
    }

    pub async fn manual_site_icon(&self, id: &str) -> Result<Option<Vec<u8>>, Error> {
        let row = sqlx::query(
            "SELECT bytes,sha256,width,height FROM catalog_manual_icons WHERE site_id=$1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let bytes: Vec<u8> = row.try_get("bytes")?;
        let digest: String = row.try_get("sha256")?;
        let width: i32 = row.try_get("width")?;
        let height: i32 = row.try_get("height")?;
        Ok((bytes.len() <= 262_144
            && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            && (1..=512).contains(&width)
            && (1..=512).contains(&height)
            && format!("{:x}", Sha256::digest(&bytes)) == digest)
            .then_some(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_names_are_trimmed_bounded_unicode_without_controls() {
        assert_eq!(metadata_name("  合成站点  ").unwrap(), "合成站点");
        assert!(metadata_name(&"😀".repeat(80)).is_ok());
        for value in [
            String::new(),
            " ".into(),
            "\n名称".into(),
            "名\u{7f}称".into(),
            "名\0称".into(),
            "字".repeat(81),
            "😀".repeat(81),
        ] {
            assert_eq!(metadata_name(&value), Err(Error::Invalid));
        }
    }
    #[tokio::test]
    async fn metadata_requires_identity_even_for_catalog_new() {
        let catalog = Catalog::new(
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy_with(sqlx::postgres::PgConnectOptions::new()),
        );
        assert_eq!(
            catalog
                .metadata(MetadataKind::Site, "site")
                .await
                .unwrap_err(),
            Error::Unauthenticated
        );
        assert_eq!(
            catalog
                .update_metadata(
                    MetadataKind::Site,
                    "site",
                    1,
                    "名称",
                    MetadataIcon::Preserve
                )
                .await
                .unwrap_err(),
            Error::Unauthenticated
        );
    }
}
