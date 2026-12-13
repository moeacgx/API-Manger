use super::*;
use serde_json::{Value, json};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Start {
    rule_id: String,
    rule_version: i64,
    line_id: String,
    quote_id: String,
    plan_key: String,
    plan_version: i64,
    observation_seconds: i32,
}

impl From<sqlx::Error> for IntakeHttpError {
    fn from(e: sqlx::Error) -> Self { Self(e.into()) }
}

pub(super) async fn start(Extension(s): Extension<AppState>, Json(i): Json<Start>)
    -> Result<Json<Value>,IntakeHttpError> {
    submit(&s,i,None).await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Batch {
    account_id: String,
    group_id: String,
    items: Vec<Value>,
}

pub(super) async fn batch(Extension(s): Extension<AppState>, Json(batch): Json<Batch>)
    -> Result<Json<Value>,IntakeHttpError> {
    if !(1..=16).contains(&batch.items.len()) || batch.account_id.is_empty() || batch.group_id.is_empty() {
        return Err(IntakeError::Invalid.into());
    }
    s.intake.trial_actor().await?;
    let mut results = Vec::new();
    let mut scope = None;
    let mut seen = std::collections::BTreeSet::new();
    for raw in batch.items {
        let Ok(i) = serde_json::from_value::<Start>(raw) else {
            results.push(json!({"blocked":"invalid_input"})); continue;
        };
        let key = (i.rule_id.clone(),i.rule_version);
        if scope.get_or_insert(key.clone()) != &key || !seen.insert(i.line_id.clone()) {
            results.push(json!({"blocked":"duplicate_or_scope"})); continue;
        }
        let result = match submit(&s,i,Some((&batch.account_id,&batch.group_id))).await {
            Ok(Json(value)) => value,
            Err(IntakeHttpError(IntakeError::Forbidden)) => json!({"blocked":"trial_not_authorized"}),
            Err(IntakeHttpError(IntakeError::Unavailable)) => json!({"blocked":"result_unknown"}),
            Err(_) => json!({"blocked":"facts_changed"}),
        };
        results.push(result);
    }
    Ok(Json(json!({"items":results})))
}

async fn submit(s: &AppState,i: Start,scope: Option<(&str,&str)>)
    -> Result<Json<Value>,IntakeHttpError> {
    if !(0..=604800).contains(&i.observation_seconds) || i.plan_version<1 || i.plan_key.len()>64 {
        return Err(IntakeError::Invalid.into());
    }
    let mut tx = s.pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='3s'").execute(&mut *tx).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,239))")
        .bind(&i.line_id).execute(&mut *tx).await?;
    let facts = s.intake.trial_facts(&mut tx,&i.rule_id,i.rule_version,&i.line_id).await?;
    if facts.get("blocked").is_some() { return Ok(Json(facts)); }
    if scope.is_some_and(|(a,g)| facts["origin"]["account"]!=a || facts["group"]!=g) {
        return Err(IntakeError::Forbidden.into());
    }
    if facts["quote"].as_str()!=Some(i.quote_id.as_str()) { return Err(IntakeError::Conflict.into()); }
    let prior: Option<String> = sqlx::query_scalar("SELECT job_id FROM intake_trials WHERE line_id=$1 AND target=$2 AND plan_key=$3 AND plan_version=$4 AND actor_id=$5")
        .bind(&i.line_id).bind(&facts["target"]).bind(&i.plan_key).bind(i.plan_version).bind(facts["actor"].as_i64()).fetch_optional(&mut *tx).await?;
    if let Some(job) = prior { return Ok(Json(json!({"job_id":job,"reused":true}))); }
    let busy: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM quality_jobs WHERE line_id=$1 AND status IN ('queued','running','unknown'))")
        .bind(&i.line_id).fetch_one(&mut *tx).await?;
    if busy { return Ok(Json(json!({"blocked":"prior_unresolved"}))); }
    let result = s.quality.intake_trial(&mut tx,&i.plan_key,i.plan_version,&i.line_id,
        facts["group"].as_str().ok_or(IntakeError::Invalid)?,facts["model"].as_str().ok_or(IntakeError::Invalid)?)
        .await.map_err(|_| IntakeError::Conflict)?;
    if result.get("blocked").is_some() { return Ok(Json(result)); }
    sqlx::query("INSERT INTO intake_trials(job_id,rule_id,rule_version,actor_id,line_id,account_id,plan_key,plan_version,target,facts,observation_seconds) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)")
        .bind(result["job_id"].as_str()).bind(i.rule_id).bind(i.rule_version).bind(facts["actor"].as_i64())
        .bind(i.line_id).bind(facts["origin"]["account"].as_str()).bind(i.plan_key).bind(i.plan_version)
        .bind(&facts["target"]).bind(&facts).bind(i.observation_seconds).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(result))
}

#[derive(serde::Deserialize)]
pub(super) struct Filter { page: Option<u32>, stage: Option<String> }

pub(super) async fn list(Extension(s): Extension<AppState>, Query(filter): Query<Filter>) -> Result<Json<Value>,IntakeHttpError> {
    let actor = s.intake.trial_actor().await?;
    let page = filter.page.unwrap_or(1);
    if page==0 { return Err(IntakeError::Invalid.into()); }
    let value: Value = sqlx::query_scalar(r#"WITH visible AS (
        SELECT t.*,j.reason,CASE WHEN t.stopped_at IS NOT NULL THEN 'stopped'
          WHEN t.stage='testing' AND j.status IN ('queued','running') THEN j.status
          WHEN t.stage='pending_review' AND t.next_check<=statement_timestamp() THEN 'rechecking'
          ELSE t.stage END AS state
        FROM intake_trials t JOIN quality_jobs j ON j.id=t.job_id
        JOIN intake_rule_scopes sc ON sc.rule_id=t.rule_id AND sc.rule_version=t.rule_version
        JOIN access_grants p ON p.instance_id=sc.instance_id AND p.actor_id=t.actor_id AND p.permission='configure'
        JOIN access_instances inst ON inst.id=p.instance_id AND inst.enabled
        JOIN catalog_account_directory a ON a.id=t.account_id AND (a.actor_id IS NULL OR a.actor_id=t.actor_id)
        WHERE t.actor_id=$1 AND NOT EXISTS (SELECT FROM quality_plan_scopes q WHERE q.plan_key=t.plan_key AND q.version=t.plan_version
          AND q.instance_id IS NOT NULL AND NOT EXISTS(SELECT FROM access_grants g JOIN access_instances i ON i.id=g.instance_id AND i.enabled
          WHERE g.actor_id=t.actor_id AND g.instance_id=q.instance_id AND g.permission='configure'))
    ), filtered AS (SELECT * FROM visible WHERE $2::text IS NULL OR state=$2),
    page AS (SELECT * FROM filtered ORDER BY created_at DESC,job_id DESC LIMIT 25 OFFSET $3)
    SELECT jsonb_build_object('total',(SELECT count(*) FROM filtered),'items',COALESCE(jsonb_agg(jsonb_build_object(
        'job_id',job_id,'model',facts->>'model','account',account_id,'group',facts#>>'{origin,upstream}',
        'state',state,'reason',CASE WHEN stage='testing' THEN reason ELSE stage_reason END,'plan',plan_key,
        'version',plan_version,'target',target,'rounds',evidence_ids,'reviewed_at',reviewed_at,
        'seconds',observation_seconds,'start',observation_start,'end',observation_end
    ) ORDER BY created_at DESC,job_id DESC),'[]'::jsonb)) FROM page"#)
        .bind(actor).bind(filter.stage).bind(i64::from(page-1)*25).fetch_one(&s.pool).await?;
    Ok(Json(value))
}

pub(super) async fn stop(Extension(s): Extension<AppState>, Path(id): Path<String>) -> Result<Json<Value>,IntakeHttpError> {
    let actor = s.intake.trial_actor().await?;
    let count = sqlx::query("UPDATE intake_trials SET stopped_at=COALESCE(stopped_at,clock_timestamp()),stage='stopped',stage_reason='manual_stop' WHERE job_id=$1 AND actor_id=$2")
        .bind(&id).bind(actor).execute(&s.pool).await?.rows_affected();
    if count!=1 { return Err(IntakeError::NotFound.into()); }
    Ok(Json(json!({"job_id":id,"state":"stopped"})))
}
