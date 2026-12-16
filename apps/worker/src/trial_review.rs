use api_manger_intake::Intake;
use api_manger_quality_jobs::QualityJobs;
use serde_json::Value;
use sqlx::{PgPool, Row};
use std::{future::Future, time::Duration};

pub(super) async fn run(pool: &PgPool, shutdown: impl Future<Output = ()>) {
    tokio::pin!(shutdown);
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => break,
            _ = async {
                tick.tick().await;
                for _ in 0..16 {
                    match tokio::time::timeout(Duration::from_secs(6), step(pool)).await {
                        Ok(Ok(true)) => (),
                        Ok(Ok(false)) => break,
                        _ => { eprintln!("中转复核暂不可用"); break; }
                    }
                }
            } => ()
        }
    }
}

// The row lock is the entire claim. Losing the transaction never leaves a transferable lease.
async fn step(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(&mut *tx)
        .await?;
    let Some(row) = sqlx::query(r#"SELECT t.*,j.status,j.reason FROM intake_trials t
        JOIN quality_jobs j ON j.id=t.job_id WHERE t.stopped_at IS NULL
        AND NOT EXISTS(SELECT FROM intake_trial_decisions d WHERE d.job_id=t.job_id AND d.decision='reject')
        AND t.stage IN ('testing','observing','pending_review') AND t.next_check<=statement_timestamp()
        AND j.status NOT IN ('queued','running') ORDER BY t.next_check,t.job_id LIMIT 1 FOR UPDATE OF t SKIP LOCKED"#)
        .fetch_optional(&mut *tx).await? else { return Ok(false) };
    let job: &str = row.try_get("job_id")?;
    // A decision may have committed between the claim snapshot and the row lock.
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT FROM intake_trial_decisions WHERE job_id=$1 AND decision='reject')",
    )
    .bind(job)
    .fetch_one(&mut *tx)
    .await?
    {
        return Ok(true);
    }
    let actor = row.try_get("actor_id")?;
    let facts: Value = row.try_get("facts")?;
    let mut stage = "blocked";
    let mut reason: String = row.try_get("reason")?;
    let mut ids = Value::Null;
    if row.try_get::<&str, _>("status")? == "completed" && reason == "checks_not_passed" {
        stage = "failed";
    } else if reason == "rounds_completed" {
        let current = Intake::review_facts(
            &mut tx,
            row.try_get("rule_id")?,
            row.try_get("rule_version")?,
            row.try_get("line_id")?,
            actor,
        )
        .await;
        if !current.is_ok_and(|v| v == facts) {
            reason = "facts_changed".into();
        } else if let Ok(proof) = QualityJobs::intake_evidence(&mut tx, job, actor).await {
            reason = proof["status"]
                .as_str()
                .unwrap_or("evidence_invalid")
                .to_owned();
            if reason == "pending_confirmation" && proof["candidate"]["job_id"] == job {
                ids = proof["candidate"]["evidence_ids"].clone();
                stage = "observing";
            }
        } else {
            reason = "evidence_invalid".into();
        }
    }
    sqlx::query(r#"WITH timing AS (
        SELECT max(recorded_at) AS started FROM quality_rounds WHERE job_id=$1 AND source='authorized_trial'
        AND outcome='passed' AND $4::jsonb @> jsonb_build_array(id)
    ), decision AS (
        SELECT started,started+make_interval(secs=>$5::integer) AS ends FROM timing
    ) UPDATE intake_trials t SET
        stage=CASE WHEN $2='observing' AND ends<=clock_timestamp() THEN 'pending_review' ELSE $2 END,
        stage_reason=CASE WHEN $2='observing' THEN 'verified_rounds' ELSE $3 END,
        observation_start=COALESCE(t.observation_start,started),observation_end=COALESCE(t.observation_end,ends),
        evidence_ids=COALESCE(t.evidence_ids,NULLIF($4,'null'::jsonb)),reviewed_at=clock_timestamp(),
        next_check=clock_timestamp()+interval '15 seconds'
        FROM decision WHERE t.job_id=$1 AND t.stopped_at IS NULL"#)
        .bind(job).bind(stage).bind(reason).bind(ids).bind(row.try_get::<i32,_>("observation_seconds")?)
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(true)
}
