use super::*;
use serde_json::{Value, json};
use sqlx::Row;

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
    if !(0..=604800).contains(&i.observation_seconds) || i.plan_version<1 || i.plan_key.len()>64 {
        return Err(IntakeError::Invalid.into());
    }
    let mut tx = s.pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='3s'").execute(&mut *tx).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,239))")
        .bind(&i.line_id).execute(&mut *tx).await?;
    let facts = s.intake.trial_facts(&mut tx,&i.rule_id,i.rule_version,&i.line_id).await?;
    if facts.get("blocked").is_some() { return Ok(Json(facts)); }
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

pub(super) async fn list(Extension(s): Extension<AppState>) -> Result<Json<Value>,IntakeHttpError> {
    let actor = s.intake.trial_actor().await?;
    let rows = sqlx::query(r#"SELECT t.*, j.status,j.reason,completed.started,
        completed.started+make_interval(secs=>t.observation_seconds) AS ends,
        clock_timestamp()>=completed.started+make_interval(secs=>t.observation_seconds) AS due,
        EXISTS(SELECT FROM quality_jobs newer WHERE newer.line_id=t.line_id AND newer.plan_key=t.plan_key
            AND newer.id<>j.id AND newer.created_at>=j.created_at) AS superseded
        FROM intake_trials t JOIN quality_jobs j ON j.id=t.job_id AND j.line_id=t.line_id
        JOIN intake_rules r ON r.id=t.rule_id
        LEFT JOIN LATERAL (SELECT max(recorded_at) started FROM quality_rounds WHERE job_id=j.id
            AND source='authorized_trial' AND outcome='passed' AND j.reason='rounds_completed') completed ON true
        WHERE t.actor_id=$1 ORDER BY t.created_at DESC LIMIT 25"#).bind(actor).fetch_all(&s.pool).await?;
    let mut items = Vec::new();
    for row in rows {
        let job: String = row.try_get("job_id")?;
        let facts: Value = row.try_get("facts")?;
        let status: String = row.try_get("status")?;
        let reason: String = row.try_get("reason")?;
        let stopped = row.try_get::<Option<chrono::DateTime<chrono::Utc>>,_>("stopped_at")?.is_some();
        let state: &str = if stopped { "stopped" } else if row.try_get::<bool,_>("superseded")? { "superseded" }
            else if status!="completed" { status.as_str() }
            else if reason=="checks_not_passed" { "failed" }
            else if reason!="rounds_completed" { "blocked" }
            else {
                let quality = s.quality.candidate_for_approval(&job).await;
                if !quality.is_ok_and(|v| v["status"]=="pending_confirmation" && v["candidate"]["job_id"]==job.as_str()) {
                    "evidence_invalid"
                } else {
                    let mut tx = s.pool.begin().await?;
                    let current = s.intake.trial_facts(&mut tx,row.try_get("rule_id")?,row.try_get("rule_version")?,row.try_get("line_id")?).await;
                    let live: bool = current.is_ok() && sqlx::query_scalar::<_,bool>("SELECT stopped_at IS NULL FROM intake_trials WHERE job_id=$1 FOR SHARE").bind(&job).fetch_one(&mut *tx).await?;
                    if current.is_err() { "facts_changed" }
                    else if !live { "stopped" } else if !current.is_ok_and(|v| v==facts) { "facts_changed" }
                    else if row.try_get::<Option<bool>,_>("due")? == Some(true) { "pending_review" } else { "observing" }
                }
            };
        items.push(json!({"job_id":job,"model":facts["model"],"account":facts["origin"]["account"],
            "group":facts["origin"]["upstream"],"state":state,"reason":reason,"plan":row.try_get::<String,_>("plan_key")?,
            "seconds":row.try_get::<i32,_>("observation_seconds")?,"start":row.try_get::<Option<chrono::DateTime<chrono::Utc>>,_>("started")?,
            "end":row.try_get::<Option<chrono::DateTime<chrono::Utc>>,_>("ends")?}));
    }
    Ok(Json(json!({"items":items})))
}

pub(super) async fn stop(Extension(s): Extension<AppState>, Path(id): Path<String>) -> Result<Json<Value>,IntakeHttpError> {
    let actor = s.intake.trial_actor().await?;
    let count = sqlx::query("UPDATE intake_trials SET stopped_at=COALESCE(stopped_at,clock_timestamp()) WHERE job_id=$1 AND actor_id=$2")
        .bind(&id).bind(actor).execute(&s.pool).await?.rows_affected();
    if count!=1 { return Err(IntakeError::NotFound.into()); }
    Ok(Json(json!({"job_id":id,"state":"stopped"})))
}
