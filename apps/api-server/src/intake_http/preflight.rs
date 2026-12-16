use super::*;
use serde_json::{Value, json};
use sqlx::Row;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Filter {
    job: Option<String>,
    page: Option<u32>,
}

// Pin the decision, directory and quality evidence to one snapshot. Existing
// review services take row locks, so roll back even on the successful read path.
pub(super) async fn list(
    Extension(s): Extension<AppState>,
    Query(q): Query<Filter>,
) -> Result<impl IntoResponse, IntakeHttpError> {
    let page = q.page.unwrap_or(1);
    if page == 0
        || q.job
            .as_ref()
            .is_some_and(|id| id.is_empty() || id.len() > 128)
    {
        return Err(IntakeError::Invalid.into());
    }
    let mut tx = s.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *tx)
        .await?;
    let actor = s.intake.preflight_actor(&mut tx).await?;
    let rows = sqlx::query(r#"WITH allowed AS (
        SELECT t.*,d.decision,d.snapshot,d.review_version AS approved_version,d.decided_at,
          j.target_version, (d.snapshot->'start'=to_jsonb(t.observation_start)
            AND d.snapshot->'end'=to_jsonb(t.observation_end)) AS same_window,
          (SELECT max(recorded_at) FROM quality_rounds qr WHERE qr.job_id=t.job_id
             AND qr.source='authorized_trial' AND qr.outcome='passed') AS last_round,
          (SELECT b.state FROM downstream_binding_intents b
             WHERE b.key_snapshot=jsonb_build_object('downstream_instance',t.target->>'instance_id',
               'target_group',t.target->>'group_id','upstream_line_id',t.line_id,'model_id',t.facts->>'model')
               AND b.result->'simulated'='false'::jsonb
               AND NOT EXISTS(SELECT FROM intake_binding_tasks sim WHERE sim.job_id=b.approval_ref)
             ORDER BY b.updated_at DESC,b.id LIMIT 1) AS intent,
          rv.spec->'target' AS current_target, r.current_version,
          l.current_quote_id, l.model_key, l.group_id AS current_group,
          (t.observation_end=t.observation_start+make_interval(secs=>t.observation_seconds)
           AND t.observation_end<=statement_timestamp() AND t.next_check>statement_timestamp()) AS timely
        FROM intake_trials t JOIN intake_trial_decisions d ON d.job_id=t.job_id AND d.actor_id=t.actor_id
        JOIN intake_rule_scopes sc ON sc.rule_id=t.rule_id AND sc.rule_version=t.rule_version AND sc.instance_id=d.instance_id
        JOIN access_instances inst ON inst.id=sc.instance_id AND inst.enabled
        JOIN access_instance_targets dest ON dest.instance_id=inst.id AND dest.stable_key=t.target->>'instance_id'
        JOIN catalog_account_directory a ON a.id=t.account_id AND (a.actor_id IS NULL OR a.actor_id=t.actor_id)
        JOIN quality_jobs j ON j.id=t.job_id AND j.line_id=t.line_id AND j.plan_key=t.plan_key AND j.plan_version=t.plan_version
        JOIN catalog_lines l ON l.id=t.line_id
        JOIN intake_rules r ON r.id=t.rule_id JOIN intake_rule_versions rv ON rv.rule_id=r.id AND rv.version=r.current_version
        WHERE t.actor_id=$1 AND (($2::text IS NULL AND d.decision='approve') OR t.job_id=$2)
          AND (SELECT count(DISTINCT permission) FROM access_grants WHERE actor_id=$1 AND instance_id=inst.id
               AND permission IN ('read','configure','approve_bind'))=3
          AND EXISTS(SELECT FROM quality_plan_scopes ps JOIN access_instances i ON i.id=ps.instance_id AND i.enabled
            JOIN access_grants g ON g.instance_id=i.id AND g.actor_id=$1 AND g.permission='configure'
            WHERE ps.plan_key=t.plan_key AND ps.version=t.plan_version AND ps.line_id=t.line_id)
    ) SELECT *,count(*) OVER() AS total FROM allowed ORDER BY account_id,facts->>'group',target,job_id LIMIT 20 OFFSET $3"#)
        .bind(actor).bind(&q.job).bind(i64::from(page-1)*20).fetch_all(&mut *tx).await?;
    let total = rows
        .first()
        .map(|r| r.try_get::<i64, _>("total"))
        .transpose()?
        .unwrap_or(0);
    let mut items = Vec::new();
    for row in rows {
        let job: &str = row.try_get("job_id")?;
        let facts: Value = row.try_get("facts")?;
        let saved: Value = row.try_get("snapshot")?;
        let target: Value = row.try_get("target")?;
        let line: &str = row.try_get("line_id")?;
        let version: i64 = row.try_get("rule_version")?;
        let ids: Option<Value> = row.try_get("evidence_ids")?;
        let intent: Option<String> = row.try_get("intent")?;
        let mut reasons = Vec::<String>::new();
        if row.try_get::<&str, _>("decision")? != "approve" {
            reasons.push("已驳回".into());
        }
        if row
            .try_get::<Option<chrono::DateTime<chrono::Utc>>, _>("stopped_at")?
            .is_some()
        {
            reasons.push("人工停止，禁止推进".into());
        }
        if row.try_get::<&str, _>("stage")? != "pending_review"
            || row.try_get::<i64, _>("approved_version")?
                != row.try_get::<i64, _>("review_version")?
        {
            reasons.push("审批对应的待审版本已失效".into());
        }
        if row.try_get::<Option<bool>, _>("timely")? != Some(true)
            || row.try_get::<Option<bool>, _>("same_window")? != Some(true)
            || row.try_get::<Option<chrono::DateTime<chrono::Utc>>, _>("last_round")?
                != row.try_get::<Option<chrono::DateTime<chrono::Utc>>, _>("observation_start")?
        {
            reasons.push("观察期限或后台复核时效不符".into());
        }
        if saved["facts"] != facts
            || saved["target"] != target
            || facts["target"] != target
            || saved["rule"] != row.try_get::<&str, _>("rule_id")?
            || saved["rule_version"] != version
            || saved["plan"] != row.try_get::<&str, _>("plan_key")?
            || saved["plan_version"] != row.try_get::<i64, _>("plan_version")?
            || saved["target_version"].as_i64()
                != row.try_get::<Option<i64>, _>("target_version")?
            || facts["origin"]["account"] != row.try_get::<&str, _>("account_id")?
            || facts["line"] != line
            || facts["model"] != row.try_get::<&str, _>("model_key")?
            || facts["group"] != row.try_get::<&str, _>("current_group")?
        {
            reasons.push("审批快照与账号组、模型或方案不一致".into());
        }
        if row.try_get::<Value, _>("current_target")? != target {
            reasons.push("当前规则目标已变更".into());
        }
        if row.try_get::<i64, _>("current_version")? != version {
            reasons.push("规则版本已变化".into());
        }
        let quote: Option<String> = row.try_get("current_quote_id")?;
        if quote.as_deref() != facts["quote"].as_str() {
            reasons.push("报价已变更".into());
        }
        if reasons.is_empty() {
            match api_manger_intake::Intake::review_facts(
                &mut tx,
                row.try_get("rule_id")?,
                version,
                line,
                actor,
            )
            .await
            {
                Ok(v) if v == facts => (),
                Ok(v) => {
                    if let Some(blocks) = v["blocked"].as_array() {
                        reasons.extend(blocks.iter().filter_map(Value::as_str).map(str::to_owned));
                    }
                    if reasons.is_empty() {
                        reasons.push("账号授权、厂商、标签或折算报价变化".into());
                    }
                }
                Err(IntakeError::Unavailable) => return Err(IntakeError::Unavailable.into()),
                Err(_) => reasons.push("规则、账号许可或归属已失效".into()),
            }
            match api_manger_quality_jobs::QualityJobs::intake_evidence(&mut tx, job, actor).await {
                Ok(v)
                    if v["status"] == "pending_confirmation"
                        && v["candidate"]["job_id"] == job
                        && ids.as_ref() == Some(&v["candidate"]["evidence_ids"])
                        && ids.as_ref() == Some(&saved["evidence_ids"])
                        && v["candidate"]["snapshot"]["binding"]["expected_model"]
                            == facts["model"] =>
                {
                    ()
                }
                Err(api_manger_quality_jobs::Error::Unavailable) => {
                    return Err(IntakeError::Unavailable.into());
                }
                _ => reasons.push("正式轮次、执行授权或方案证据失效".into()),
            }
        }
        let state = if reasons.iter().any(|s| s == "target_conflict")
            || intent.as_deref() == Some("conflict")
        {
            "conflict"
        } else if !reasons.is_empty() {
            "invalid"
        } else if intent.is_some() {
            "unverified"
        } else {
            "proposed"
        };
        items.push(json!({"job":job,"account":facts["origin"]["account"],"group":facts["group"],"upstream":facts["origin"]["upstream"],
            "model":facts["model"],"line":line,"target":target,"price":facts["price"],"state":state,"reasons":reasons,
            "owner":"unknown","dispatchable":false,"rounds":ids,"decision":row.try_get::<&str,_>("decision")?}));
    }
    tx.rollback().await?;
    Ok((
        [("cache-control", "no-store")],
        Json(json!({"items":items,"total":total,"trusted_readback":false})),
    ))
}
