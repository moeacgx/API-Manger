//! 历史渠道查询只接受受信登记身份；目录展示必须在已有范围鉴权之后调用。
use super::*;

pub(super) const QUERY: &str = r#"
SELECT r.*,j.line_id,j.plan_version
FROM quality_rounds r JOIN quality_jobs j ON j.id=r.job_id
WHERE j.plan_key=$1 AND r.id>$2
  AND ($3::timestamptz IS NULL OR r.recorded_at >= $3)
  AND ($4::timestamptz IS NULL OR r.recorded_at < $4)
  AND ($5::text IS NULL OR r.source=$5)
  AND ($7::text IS NULL OR EXISTS (
      SELECT 1
      FROM quality_plan_scopes scope
      JOIN quality_plan_versions plan
        ON plan.plan_key=scope.plan_key AND plan.version=scope.version
      JOIN quality_target_versions target
        ON target.line_id=scope.line_id AND target.version=j.target_version
      JOIN catalog_groups g ON g.id=r.snapshot->'binding'->>'group_id'
      JOIN catalog_sites s ON s.id=g.site_id
      WHERE scope.plan_key=j.plan_key AND scope.version=j.plan_version
        AND scope.line_id=j.line_id
        AND target.instance_id IS NOT DISTINCT FROM scope.instance_id
        AND r.snapshot=target.snapshot
        AND r.snapshot->'instance_id'=COALESCE(to_jsonb(scope.instance_id),'null'::jsonb)
        AND r.snapshot->'binding'->>'line_id'=j.line_id
        AND r.snapshot->>'site_id'=s.id AND s.id=$7
        AND EXISTS (
            SELECT 1 FROM jsonb_array_elements(
                CASE WHEN jsonb_typeof(plan.spec->'selections')='array'
                     THEN plan.spec->'selections' ELSE '[]'::jsonb END
            ) selection
            WHERE selection->>'line_id'=j.line_id AND selection->>'group_id'=g.id
        )
  ))
ORDER BY r.id LIMIT $6
"#;

pub(super) async fn catalog(
    conn: &mut PgConnection,
    snapshot: &TargetSnapshot,
) -> Result<Value, Error> {
    // 不按模型名称猜归属，也不把登记快照作为目录 DTO；漂移时保守缺失。
    let row = sqlx::query(
        "SELECT s.id site_id,s.name site_name,g.id group_id,g.name group_name \
         FROM catalog_lines l JOIN catalog_groups g ON g.id=l.group_id \
         JOIN catalog_sites s ON s.id=g.site_id \
         WHERE l.id=$1 AND g.id=$2 AND s.id=$3 FOR SHARE OF l,g,s",
    )
    .bind(&snapshot.binding.line_id)
    .bind(&snapshot.binding.group_id)
    .bind(&snapshot.site_id)
    .fetch_optional(conn)
    .await?;
    row.map(|row| {
        Ok(json!({
            "site_id":row.try_get::<String,_>("site_id")?,
            "site_name":row.try_get::<String,_>("site_name")?,
            "group_id":row.try_get::<String,_>("group_id")?,
            "group_name":row.try_get::<String,_>("group_name")?
        }))
    })
    .transpose()
    .map(|value| value.unwrap_or(Value::Null))
}

impl QualityJobs {
    /// 只返回本页最新一次有可用性样本的线路，按该线路汇总七日数据。
    pub async fn group_availability(
        &self,
        groups: &[String],
        model: Option<&str>,
    ) -> Result<Value, Error> {
        if groups.is_empty()
            || groups.len() > 25
            || groups.iter().any(|g| g.is_empty() || g.len() > 200)
            || model.is_some_and(|m| m.is_empty() || m.len() > 200)
        {
            return Err(Error::Invalid);
        }
        let mut tx = transaction(&self.pool).await?;
        let identity = self.identity.as_ref().ok_or(Error::Unauthenticated)?;
        let actor = identity.installation(&mut tx, false).await?;
        if actor.role != api_manger_access::Role::Administrator {
            return Err(Error::Forbidden);
        }
        let instances = identity.instances(&mut tx, Permission::Read).await?;
        let result: Value = sqlx::query_scalar(include_str!("group_availability.sql"))
            .bind(groups)
            .bind(model)
            .bind(actor.id)
            .bind(&instances)
            .fetch_one(&mut *tx)
            .await?;
        identity.lock(&mut tx).await?;
        tx.commit().await?;
        Ok(result)
    }
}
