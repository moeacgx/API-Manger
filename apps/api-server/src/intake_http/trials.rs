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
    fn from(e: sqlx::Error) -> Self {
        Self(e.into())
    }
}

pub(super) async fn start(
    Extension(s): Extension<AppState>,
    Json(i): Json<Start>,
) -> Result<Json<Value>, IntakeHttpError> {
    submit(&s, i, None).await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Batch {
    account_id: String,
    group_id: String,
    items: Vec<Value>,
}

pub(super) async fn batch(
    Extension(s): Extension<AppState>,
    Json(batch): Json<Batch>,
) -> Result<Json<Value>, IntakeHttpError> {
    if !(1..=16).contains(&batch.items.len())
        || batch.account_id.is_empty()
        || batch.group_id.is_empty()
    {
        return Err(IntakeError::Invalid.into());
    }
    s.intake.trial_actor().await?;
    let mut results = Vec::new();
    let mut scope = None;
    let mut seen = std::collections::BTreeSet::new();
    for raw in batch.items {
        let Ok(i) = serde_json::from_value::<Start>(raw) else {
            results.push(json!({"blocked":"invalid_input"}));
            continue;
        };
        let key = (i.rule_id.clone(), i.rule_version);
        if scope.get_or_insert(key.clone()) != &key || !seen.insert(i.line_id.clone()) {
            results.push(json!({"blocked":"duplicate_or_scope"}));
            continue;
        }
        let result = match submit(&s, i, Some((&batch.account_id, &batch.group_id))).await {
            Ok(Json(value)) => value,
            Err(IntakeHttpError(IntakeError::Forbidden)) => {
                json!({"blocked":"trial_not_authorized"})
            }
            Err(IntakeHttpError(IntakeError::Unavailable)) => json!({"blocked":"result_unknown"}),
            Err(_) => json!({"blocked":"facts_changed"}),
        };
        results.push(result);
    }
    Ok(Json(json!({"items":results})))
}

async fn submit(
    s: &AppState,
    i: Start,
    scope: Option<(&str, &str)>,
) -> Result<Json<Value>, IntakeHttpError> {
    if !(0..=604800).contains(&i.observation_seconds) || i.plan_version < 1 || i.plan_key.len() > 64
    {
        return Err(IntakeError::Invalid.into());
    }
    let mut tx = s.pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='3s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,239))")
        .bind(&i.line_id)
        .execute(&mut *tx)
        .await?;
    let facts = s
        .intake
        .trial_facts(&mut tx, &i.rule_id, i.rule_version, &i.line_id)
        .await?;
    if facts.get("blocked").is_some() {
        return Ok(Json(facts));
    }
    if scope.is_some_and(|(a, g)| facts["origin"]["account"] != a || facts["group"] != g) {
        return Err(IntakeError::Forbidden.into());
    }
    if facts["quote"].as_str() != Some(i.quote_id.as_str()) {
        return Err(IntakeError::Conflict.into());
    }
    let prior: Option<String> = sqlx::query_scalar("SELECT job_id FROM intake_trials WHERE line_id=$1 AND target=$2 AND plan_key=$3 AND plan_version=$4 AND actor_id=$5")
        .bind(&i.line_id).bind(&facts["target"]).bind(&i.plan_key).bind(i.plan_version).bind(facts["actor"].as_i64()).fetch_optional(&mut *tx).await?;
    if let Some(job) = prior {
        return Ok(Json(json!({"job_id":job,"reused":true})));
    }
    let busy: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM quality_jobs WHERE line_id=$1 AND status IN ('queued','running','unknown'))")
        .bind(&i.line_id).fetch_one(&mut *tx).await?;
    if busy {
        return Ok(Json(json!({"blocked":"prior_unresolved"})));
    }
    let result = s
        .quality
        .intake_trial(
            &mut tx,
            &i.plan_key,
            i.plan_version,
            &i.line_id,
            facts["group"].as_str().ok_or(IntakeError::Invalid)?,
            facts["model"].as_str().ok_or(IntakeError::Invalid)?,
        )
        .await
        .map_err(|_| IntakeError::Conflict)?;
    if result.get("blocked").is_some() {
        return Ok(Json(result));
    }
    sqlx::query("INSERT INTO intake_trials(job_id,rule_id,rule_version,actor_id,line_id,account_id,plan_key,plan_version,target,facts,observation_seconds) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)")
        .bind(result["job_id"].as_str()).bind(i.rule_id).bind(i.rule_version).bind(facts["actor"].as_i64())
        .bind(i.line_id).bind(facts["origin"]["account"].as_str()).bind(i.plan_key).bind(i.plan_version)
        .bind(&facts["target"]).bind(&facts).bind(i.observation_seconds).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(result))
}

#[derive(serde::Deserialize)]
pub(super) struct Filter {
    page: Option<u32>,
    stage: Option<String>,
}

pub(super) async fn list(
    Extension(s): Extension<AppState>,
    Query(filter): Query<Filter>,
) -> Result<Json<Value>, IntakeHttpError> {
    let actor = s.intake.trial_actor().await?;
    let page = filter.page.unwrap_or(1);
    if page == 0 {
        return Err(IntakeError::Invalid.into());
    }
    let value: Value = sqlx::query_scalar(r#"WITH visible AS (
        SELECT t.*,j.reason,d.decision,d.reason AS decision_reason,d.decided_at,d.actor_id AS reviewer,
          EXISTS(SELECT FROM access_grants ap WHERE ap.instance_id=sc.instance_id AND ap.actor_id=t.actor_id AND ap.permission='approve_bind') AS can_decide,
          CASE WHEN t.stopped_at IS NOT NULL THEN 'stopped'
          WHEN d.decision='reject' THEN 'rejected'
          WHEN t.stage='blocked' AND t.observation_start IS NOT NULL THEN 'invalidated'
          WHEN t.stage='testing' AND j.status IN ('queued','running') THEN j.status
          WHEN t.stage='pending_review' AND t.next_check<=statement_timestamp() THEN 'rechecking'
          WHEN t.stage='pending_review' AND d.decision='approve' THEN 'approved_pending_dispatch'
          ELSE t.stage END AS state
        FROM intake_trials t JOIN quality_jobs j ON j.id=t.job_id
        LEFT JOIN intake_trial_decisions d ON d.job_id=t.job_id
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
        'rule_id',rule_id,'rule_version',rule_version,'line_id',line_id,'price',facts->>'price','quote_id',facts->>'quote',
        'review_version',review_version,'can_decide',can_decide,'decision',decision,'decision_reason',decision_reason,
        'decided_at',decided_at,'reviewer',reviewer,'vendor',facts#>>'{origin,vendor}','tags',facts->'tags',
        'state',state,'reason',CASE WHEN stage='testing' THEN reason ELSE stage_reason END,'plan',plan_key,
        'version',plan_version,'target',target,'rounds',evidence_ids,'reviewed_at',reviewed_at,
        'seconds',observation_seconds,'start',observation_start,'end',observation_end
    ) ORDER BY created_at DESC,job_id DESC),'[]'::jsonb)) FROM page"#)
        .bind(actor).bind(filter.stage).bind(i64::from(page-1)*25).fetch_one(&s.pool).await?;
    Ok(Json(value))
}

pub(super) async fn stop(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, IntakeHttpError> {
    let actor = s.intake.trial_actor().await?;
    let count = sqlx::query("UPDATE intake_trials t SET stopped_at=COALESCE(stopped_at,clock_timestamp()),stage='stopped',stage_reason='manual_stop' WHERE job_id=$1 AND actor_id=$2 AND NOT EXISTS(SELECT FROM intake_trial_decisions d WHERE d.job_id=t.job_id AND d.decision='reject') AND EXISTS(SELECT FROM intake_rule_scopes sc JOIN access_grants p ON p.instance_id=sc.instance_id AND p.actor_id=$2 AND p.permission='configure' WHERE sc.rule_id=t.rule_id AND sc.rule_version=t.rule_version)")
        .bind(&id).bind(actor).execute(&s.pool).await?.rows_affected();
    if count != 1 {
        return Err(IntakeError::NotFound.into());
    }
    Ok(Json(json!({"job_id":id,"state":"stopped"})))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DecisionInput {
    expected_version: i64,
    decision: String,
    reason: String,
}

pub(super) async fn decide(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<DecisionInput>,
) -> Result<Json<Value>, IntakeHttpError> {
    let reason = input.reason.trim();
    if !matches!(input.decision.as_str(), "approve" | "reject")
        || input.expected_version < 1
        || (input.decision == "reject" && reason.is_empty())
        || reason.len() > 1000
        || reason.chars().any(char::is_control)
    {
        return Err(IntakeError::Invalid.into());
    }
    let mut tx = s.pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='3s'")
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query(
        r#"SELECT t.*,sc.instance_id FROM intake_trials t
        JOIN intake_rule_scopes sc ON sc.rule_id=t.rule_id AND sc.rule_version=t.rule_version
        WHERE t.job_id=$1 FOR UPDATE OF t"#,
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(IntakeError::Forbidden)?;
    let instance: i64 = row.try_get("instance_id")?;
    let actor = s.intake.trial_reviewer(&mut tx, instance).await?;
    if actor != row.try_get::<i64, _>("actor_id")? {
        return Err(IntakeError::Forbidden.into());
    }
    let version: i64 = row.try_get("review_version")?;
    if input.expected_version != version || row.try_get::<&str, _>("stage")? != "pending_review" {
        return Err(IntakeError::Conflict.into());
    }
    let prior: Option<(String, String, i64)> = sqlx::query_as(
        "SELECT decision,reason,review_version FROM intake_trial_decisions WHERE job_id=$1",
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((choice, text, original)) = prior {
        if choice != input.decision || text != reason || original != version {
            return Err(IntakeError::Conflict.into());
        }
        return Ok(Json(json!({"job_id":id,"replayed":true})));
    }
    let facts: Value = row.try_get("facts")?;
    let current = api_manger_intake::Intake::review_facts(
        &mut tx,
        row.try_get("rule_id")?,
        row.try_get("rule_version")?,
        row.try_get("line_id")?,
        actor,
    )
    .await
    .map_err(|_| IntakeError::Conflict)?;
    if current != facts
        || facts["target"] != row.try_get::<Value, _>("target")?
        || facts["origin"]["account"].as_str() != Some(row.try_get::<&str, _>("account_id")?)
    {
        return Err(IntakeError::Conflict.into());
    }
    let proof = api_manger_quality_jobs::QualityJobs::intake_evidence(&mut tx, &id, actor)
        .await
        .map_err(|_| IntakeError::Conflict)?;
    let candidate = &proof["candidate"];
    if proof["status"] != "pending_confirmation"
        || candidate["job_id"] != id.as_str()
        || candidate["evidence_ids"] != row.try_get::<Value, _>("evidence_ids")?
        || candidate["snapshot"]["binding"]["expected_model"] != facts["model"]
    {
        return Err(IntakeError::Conflict.into());
    }
    // Only the server snapshot enters the append-only ledger. Check deadlines after lock waits.
    let inserted = sqlx::query(r#"INSERT INTO intake_trial_decisions(job_id,review_version,actor_id,instance_id,decision,reason,snapshot)
        SELECT t.job_id,t.review_version,t.actor_id,$2,$3,$4,jsonb_build_object('facts',t.facts,'rule',t.rule_id,
          'rule_version',t.rule_version,'plan',t.plan_key,'plan_version',t.plan_version,'target_version',j.target_version,
          'evidence_ids',t.evidence_ids,'start',t.observation_start,'end',t.observation_end,'target',t.target)
        FROM intake_trials t JOIN quality_jobs j ON j.id=t.job_id AND j.line_id=t.line_id
        JOIN quality_target_versions tv ON tv.line_id=j.line_id AND tv.version=j.target_version
        JOIN catalog_quotes q ON q.line_id=t.line_id AND q.id=t.facts->>'quote'
        JOIN catalog_site_api_grants p ON p.account_id=t.account_id AND p.generation::text=t.facts#>>'{origin,grant}'
        WHERE t.job_id=$1 AND t.stopped_at IS NULL AND t.stage='pending_review' AND t.next_check>clock_timestamp()
          AND t.observation_start=(SELECT max(recorded_at) FROM quality_rounds WHERE job_id=t.job_id AND source='authorized_trial' AND outcome='passed')
          AND t.observation_end=t.observation_start+make_interval(secs=>t.observation_seconds) AND t.observation_end<=clock_timestamp()
          AND q.rank_ready AND q.rank_multiplier IS NOT NULL AND q.currency='CNY'
          AND q.billing_unit='token_reference' AND q.checked_at<=clock_timestamp()
          AND q.valid_until>clock_timestamp() AND tv.expires_at>clock_timestamp()
          AND p.enabled AND p.expires_at>clock_timestamp()
          AND j.status='completed' AND j.reason='rounds_completed' AND NOT EXISTS(SELECT FROM quality_jobs n
            WHERE n.line_id=j.line_id AND n.plan_key=j.plan_key AND n.created_at>=j.created_at AND n.id<>j.id)"#)
        .bind(&id).bind(instance).bind(&input.decision).bind(reason).execute(&mut *tx).await?;
    if inserted.rows_affected() != 1 {
        return Err(IntakeError::Conflict.into());
    }
    tx.commit().await?;
    Ok(Json(json!({"job_id":id,"replayed":false})))
}
