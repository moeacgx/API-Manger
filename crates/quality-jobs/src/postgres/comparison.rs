//! 与历史证据共用事务授权；先核验完整计划版本，后筛选渠道，禁止权限旁路。
use super::*;
use crate::comparison::{self, ComparisonQuery, MAX_ROUNDS, Record};

// LIMIT 在明细展开之前执行；多取一行只用来拒绝超限，绝不输出截断排行。
const QUERY: &str = r#"
WITH bounded AS MATERIALIZED (
    SELECT r.id,r.job_id,r.round,r.recorded_at,r.source,
           CASE WHEN octet_length(r.evidence::text)<=262144 THEN r.evidence END evidence,
           CASE WHEN octet_length(r.snapshot::text)<=16384 THEN r.snapshot END snapshot,
           j.line_id,j.target_version
    FROM quality_rounds r JOIN quality_jobs j ON j.id=r.job_id
    WHERE j.plan_key=$1 AND j.plan_version=$2
      AND r.recorded_at >= $3 AND r.recorded_at < $4
    ORDER BY r.id LIMIT $5
)
SELECT b.*,
       COALESCE(t.snapshot=b.snapshot AND t.instance_id IS NOT DISTINCT FROM scope.instance_id
           AND b.snapshot->'instance_id'=COALESCE(to_jsonb(scope.instance_id),'null'::jsonb)
           AND b.snapshot->>'registration_version'=b.target_version::text
           AND scope.line_id IS NOT NULL, false) identity_valid,
       s.id channel_id,s.name channel_name,g.id group_id,g.name group_name
FROM bounded b
LEFT JOIN quality_plan_scopes scope ON scope.plan_key=$1 AND scope.version=$2 AND scope.line_id=b.line_id
LEFT JOIN quality_target_versions t ON t.line_id=b.line_id AND t.version=b.target_version
LEFT JOIN catalog_lines l ON l.id=b.line_id AND l.group_id=b.snapshot->'binding'->>'group_id'
LEFT JOIN catalog_groups g ON g.id=l.group_id AND g.site_id=b.snapshot->>'site_id'
LEFT JOIN catalog_sites s ON s.id=g.site_id
ORDER BY b.id
"#;

impl QualityJobs {
    pub async fn channel_comparison(
        &self,
        key: &str,
        query: ComparisonQuery,
    ) -> Result<Value, Error> {
        query.validate()?;
        if !api_manger_catalog::domain::valid_key(key) {
            return Err(Error::Invalid);
        }
        let mut tx = transaction(&self.pool).await?;
        self.actor(&mut tx, false).await?;
        // 仍持有用户、会话、实例和授权锁。任何筛选（包括空页）均不能避开撤权。
        self.scope(&mut tx, key, query.plan_version, false).await?;
        let spec: Value = sqlx::query_scalar(
            "SELECT spec FROM quality_plan_versions WHERE plan_key=$1 AND version=$2",
        )
        .bind(key)
        .bind(query.plan_version)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::NotFound)?;
        let spec: PlanSpec = decode(spec)?;
        spec.validate().map_err(|_| Error::Unavailable)?;
        let observed_at: chrono::DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *tx)
            .await?;
        let rows = sqlx::query(QUERY)
            .bind(key)
            .bind(query.plan_version)
            .bind(query.from)
            .bind(query.until)
            .bind((MAX_ROUNDS + 1) as i64)
            .fetch_all(&mut *tx)
            .await?;
        if rows.len() > MAX_ROUNDS {
            return Err(Error::Invalid);
        }
        let mut records = Vec::with_capacity(rows.len());
        for row in rows {
            let snapshot: Option<TargetSnapshot> = row
                .try_get::<Option<Value>, _>("snapshot")?
                .and_then(|value| serde_json::from_value(value).ok());
            let Some(snapshot) = snapshot else {
                records.push(None);
                continue;
            };
            let line: &str = row.try_get("line_id")?;
            if !row.try_get::<bool, _>("identity_valid")?
                || snapshot.binding.line_id != line
                || row.try_get::<&str, _>("source")? != snapshot.source.as_str()
                || !spec.selections.iter().any(|selection| {
                    selection.line_id == line && selection.group_id == snapshot.binding.group_id
                })
            {
                records.push(None);
                continue;
            }
            let round: i32 = row.try_get("round")?;
            let raw: Value = row
                .try_get::<Option<Value>, _>("evidence")?
                .unwrap_or(Value::Null);
            let (evidence, speed_checks) =
                if evidence_matches(&raw, &snapshot, key, query.plan_version, round) {
                    (
                        crate::presentation::evidence(&raw, &snapshot),
                        comparison::read_speed_checks(&raw),
                    )
                } else {
                    (Value::Null, Vec::new())
                };
            records.push(Some(Record {
                id: row.try_get("id")?,
                job_id: row.try_get("job_id")?,
                round,
                recorded_at: row.try_get("recorded_at")?,
                binding: snapshot.binding,
                source: snapshot.source,
                channel_id: row.try_get("channel_id")?,
                channel_name: row.try_get("channel_name")?,
                group_id: row.try_get("group_id")?,
                group_name: row.try_get("group_name")?,
                evidence,
                speed_checks,
            }));
        }
        let response = comparison::build(key, &query, records, observed_at)?;
        tx.commit().await?;
        Ok(response)
    }
}

fn evidence_matches(
    raw: &Value,
    snapshot: &TargetSnapshot,
    key: &str,
    version: i64,
    round: i32,
) -> bool {
    let version_text = version.to_string();
    raw["binding"] == json!(snapshot.binding)
        && raw["source"] == snapshot.source.as_str()
        && raw["plan_key"] == key
        && raw["plan_version"].as_str() == Some(version_text.as_str())
        && raw["round"] == round
        && raw["checks"].as_array().is_some_and(|checks| {
            checks.len() <= 7
                && checks.iter().all(|check| {
                    check["samples"]
                        .as_array()
                        .is_some_and(|samples| samples.len() <= 32)
                })
        })
}
