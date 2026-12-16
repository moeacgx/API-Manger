//! 只编译/列出；真实 PostgreSQL 执行由独立 CI 完成，无 HTTP 请求。
use super::*;
use api_manger_quality::{ArtifactAdapters, CheckKind, HtmlAdapter};
use api_manger_quality_jobs::artifacts::ArtifactPolicy;
use api_manger_quality_jobs::credentials::background::{
    ApprovedRegistration, SchedulePermission, TrustedScheduler,
};
use api_manger_quality_jobs::credentials::background::{AuthorityId, TrustedInstallation};
use axum::{Json, Router, extract::State, routing::post};
use sqlx::Row;
use std::sync::{Mutex, atomic::AtomicUsize};

// 仅合成数据库记录，HTTPS 使用 .invalid；只调用意图 seam，不做 DNS、解密或 HTTP。
fn scheduler_registration(claim: &Claim, reference: Reference) -> ApprovedRegistration {
    ApprovedRegistration::new(
        RegisteredEndpoint::trusted(
            reference.scope,
            claim.snapshot.binding.clone(),
            claim.snapshot.registration_version,
            Source::AuthorizedTrial,
            "https://synthetic.invalid/v1".into(),
        )
        .unwrap(),
        reference,
        SchedulePermission {
            actors: vec![claim.actor],
            plan_key: claim.key.clone(),
            plan_versions: claim.version..=claim.version,
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            allow_periodic: claim.periodic,
        },
    )
    .unwrap()
}

#[tokio::test]
async fn trusted_scheduler_unconfigured_or_rejected_finishes_without_intent_or_authority() {
    for mode in ["absent", "registration", "revoked", "old_lease"] {
        let (f, vault, claim, reference) =
            setup_with_source(false, None, Source::AuthorizedTrial).await;
        let mut registered_claim = claim.clone();
        if mode == "registration" {
            registered_claim.snapshot.registration_version += 1;
        }
        let registrations = if mode == "absent" {
            vec![]
        } else {
            vec![scheduler_registration(&registered_claim, reference)]
        };
        if mode == "revoked" {
            sqlx::query(
                "DELETE FROM access_credential_grants WHERE actor_id=$1 AND purpose='model_test'",
            )
            .bind(claim.actor)
            .execute(&f.pool)
            .await
            .unwrap();
        }
        if mode == "old_lease" {
            sqlx::query("UPDATE quality_jobs SET fence=fence+1 WHERE id=$1")
                .bind(&claim.id)
                .execute(&f.pool)
                .await
                .unwrap();
        }
        let scheduler = TrustedScheduler::new(
            f.worker.clone(),
            registrations,
            vault,
            QualityExecutor::new(1).unwrap(),
        )
        .unwrap();
        // 失败分支确实进入正式 execute_claim；任何备用端口或发网都会使此用例失败。
        scheduler.execute_claim(&claim).await.unwrap();
        assert_reserved(&f, 0).await;
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM quality_model_test_authorities")
                .fetch_one(&f.pool)
                .await
                .unwrap(),
            0
        );
        let (status, reason): (String, String) =
            sqlx::query_as("SELECT status,reason FROM quality_jobs WHERE id=$1")
                .bind(&claim.id)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        if mode != "old_lease" {
            assert_eq!(status, "blocked");
            assert_eq!(
                reason,
                if mode == "absent" {
                    "not_configured"
                } else {
                    "authorization_denied"
                }
            );
            assert!(f.worker.claim().await.unwrap().is_none());
        } else {
            assert_eq!(status, "running");
        }
        f.cleanup().await;
    }
}

#[tokio::test]
async fn trusted_scheduler_exact_intent_keeps_authority_evidence_and_unknown_never_replays() {
    for periodic in [false, true] {
        let (f, vault, claim, reference) =
            setup_with_source(periodic, None, Source::AuthorizedTrial).await;
        let scheduler = TrustedScheduler::new(
            f.worker.clone(),
            vec![scheduler_registration(&claim, reference)],
            vault,
            QualityExecutor::new(1).unwrap(),
        )
        .unwrap();
        scheduler
            .reserve_sample_for_test(&claim, "Availability-1")
            .await
            .unwrap();
        assert_reserved(&f, 1).await;
        let row = sqlx::query("SELECT a.*,r.sample_key,r.reserved_tokens,r.reserved_cost FROM quality_model_test_authorities a JOIN quality_requests r ON r.job_id=a.job_id AND r.round=a.round AND r.fence=a.fence")
            .fetch_one(&f.pool).await.unwrap();
        assert_eq!(row.get::<String, _>("job_id"), claim.id);
        assert_eq!(row.get::<i64, _>("actor_id"), claim.actor);
        assert_eq!(row.get::<i64, _>("credential_id"), reference.id);
        assert_eq!(row.get::<i64, _>("credential_version"), reference.version);
        assert_eq!(
            row.get::<i64, _>("registration_version"),
            claim.snapshot.registration_version
        );
        assert_eq!(row.get::<bool, _>("allow_periodic"), periodic);
        assert_eq!(row.get::<Vec<u8>, _>("claim_digest").len(), 32);
        assert_eq!(row.get::<Vec<u8>, _>("endpoint_digest").len(), 32);
        assert!(
            row.get::<Option<chrono::DateTime<Utc>>, _>("revoked_at")
                .is_some()
        );
        assert_eq!(row.get::<String, _>("sample_key"), "Availability-1");
        assert_eq!(
            row.get::<i64, _>("reserved_tokens"),
            claim.snapshot.request_token_ceiling
        );
        assert_eq!(
            row.get::<i64, _>("reserved_cost"),
            claim.snapshot.request_cost_micros_cny
        );
        scheduler
            .reserve_sample_for_test(&claim, "Availability-2")
            .await
            .unwrap();
        assert_reserved(&f, 1).await;
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT status FROM quality_jobs WHERE id=$1")
                .bind(&claim.id)
                .fetch_one(&f.pool)
                .await
                .unwrap(),
            "unknown"
        );
        assert!(f.worker.claim().await.unwrap().is_none());
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM quality_rounds")
                .fetch_one(&f.pool)
                .await
                .unwrap(),
            0
        );
        f.cleanup().await;
    }
}

fn claimed_success_evidence(
    claim: &api_manger_quality_jobs::worker::Claim,
) -> api_manger_quality::RoundEvidence {
    use api_manger_quality::{
        CheckEvidence, EvidenceSource, Outcome, RoundEvidence, SampleEvidence, SampleStatistics,
    };
    RoundEvidence {
        binding: claim.snapshot.binding.clone(),
        source: EvidenceSource::AuthorizedTrial,
        executor_version: "test-finish-boundary-only".into(),
        plan_key: claim.key.clone(),
        plan_version: claim.version.to_string(),
        round: claim.round,
        started_at_ms: 10,
        ended_at_ms: 20,
        duration_ms: 10,
        maximum_duration_ms: 5000,
        outcome: Outcome::Passed,
        requests_used: 1,
        qualifies_for_intake: false,
        checks: vec![CheckEvidence {
            kind: CheckKind::Availability,
            check_version: "1".into(),
            sample_bank_version: "fixed-v1".into(),
            required: true,
            outcome: Outcome::Passed,
            reason: Reason::Measured,
            samples: vec![SampleEvidence {
                output_performance: None,
                sample_id: "Availability-1".into(),
                concurrency_wait_ms: 0,
                started_at_ms: 10,
                ended_at_ms: 20,
                latency_ms: Some(10),
                request_attempted: true,
                request_started_at_ms: Some(10),
                request_ended_at_ms: Some(20),
                outcome: Outcome::Passed,
                reason: Reason::Measured,
                http_status: Some(200),
                response_sha256: Some("00".repeat(32)),
                cached_tokens: None,
                prompt_tokens: Some(10),
                score: Some(100),
                artifact: None,
            }],
            statistics: SampleStatistics::default(),
        }],
    }
}

#[tokio::test]
async fn formal_finish_rechecks_current_authority_and_keeps_committed_intent_unknown() {
    for invalidation in [
        "none",
        "missing_permit",
        "revoked",
        "expired",
        "plan_changed",
        "actor_grant_removed",
        "grant_removed",
        "credential_changed",
    ] {
        let (f, vault, claim, reference) =
            setup_with_source(false, None, Source::AuthorizedTrial).await;
        // 仅直接提交合成结果测试 finish 门禁；此回归不冒充或调用供应商。
        let (jobs, authority) = if invalidation == "missing_permit" {
            (f.worker.clone(), None)
        } else {
            let (jobs, authority) = if invalidation == "expired" {
                let expires = sqlx::query_scalar("SELECT clock_timestamp()+interval '5 seconds'")
                    .fetch_one(&f.pool)
                    .await
                    .unwrap();
                issue_expiring_at(&f, &claim, reference, expires).await
            } else {
                issue(&f, &claim, reference).await
            };
            jobs.background_trial(&claim, &vault)
                .reserve_sample(&claim.snapshot.binding, "Availability-1")
                .await
                .unwrap();
            (jobs, Some(authority))
        };
        if invalidation == "revoked" {
            let authority = authority.unwrap();
            TrustedInstallation::new(independent_pool(&f).await)
                .revoke(authority)
                .await
                .unwrap();
            let revoked: bool = sqlx::query_scalar(
                "SELECT revoked_at IS NOT NULL FROM quality_model_test_authorities WHERE id=$1",
            )
            .bind(authority.value())
            .fetch_one(&f.pool)
            .await
            .unwrap();
            assert!(revoked);
        } else if invalidation == "expired" {
            let authority = authority.unwrap();
            let (expires, live): (chrono::DateTime<Utc>, bool) = sqlx::query_as(
                "SELECT expires_at,revoked_at IS NULL AND expires_at>clock_timestamp() FROM quality_model_test_authorities WHERE id=$1",
            )
            .bind(authority.value())
            .fetch_one(&f.pool)
            .await
            .unwrap();
            assert!(live, "提交意图后、等待到期前，授权必须仍有效");
            tokio::time::timeout(
                Duration::from_secs(6),
                sqlx::query("SELECT pg_sleep_until($1)")
                    .bind(expires)
                    .execute(&f.pool),
            )
            .await
            .expect("等待授权跨过数据库期限超时")
            .unwrap();
            let expired: bool = sqlx::query_scalar("SELECT clock_timestamp()>=$1")
                .bind(expires)
                .fetch_one(&f.pool)
                .await
                .unwrap();
            assert!(expired, "结算前必须实际跨过数据库授权期限");
        } else if invalidation == "plan_changed" {
            sqlx::query(
                "INSERT INTO quality_plan_versions(plan_key,version,spec) SELECT plan_key,version+1,spec FROM quality_plan_versions WHERE plan_key=$1 AND version=$2",
            )
            .bind(&claim.key)
            .bind(claim.version)
            .execute(&f.pool)
            .await
            .unwrap();
            sqlx::query("UPDATE quality_plans SET current_version=$2 WHERE key=$1")
                .bind(&claim.key)
                .bind(claim.version + 1)
                .execute(&f.pool)
                .await
                .unwrap();
        } else if invalidation == "actor_grant_removed" {
            sqlx::query(
                "DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='configure'",
            )
            .bind(claim.actor)
            .bind(reference.scope.instance_id)
            .execute(&f.pool)
            .await
            .unwrap();
        } else if invalidation == "grant_removed" {
            sqlx::query("DELETE FROM access_credential_grants WHERE actor_id=$1 AND instance_id=$2 AND target_id=$3 AND purpose='model_test'")
                .bind(claim.actor)
                .bind(reference.scope.instance_id)
                .bind(reference.scope.upstream_target_id)
                .execute(&f.pool)
                .await
                .unwrap();
        } else if invalidation == "credential_changed" {
            sqlx::query("UPDATE access_credentials SET version=version+1 WHERE id=$1")
                .bind(reference.id)
                .execute(&f.pool)
                .await
                .unwrap();
        }
        jobs.finish(&claim, Ok(claimed_success_evidence(&claim)))
            .await
            .unwrap();

        let rounds: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM quality_rounds WHERE job_id=$1 AND round=$2 AND fence=$3",
        )
        .bind(&claim.id)
        .bind(claim.round as i32)
        .bind(claim.fence)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        let (status, reason, round): (String, String, i32) =
            sqlx::query_as("SELECT status,reason,round FROM quality_jobs WHERE id=$1")
                .bind(&claim.id)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        let reserved: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM quality_requests WHERE job_id=$1 AND round=$2 AND fence=$3",
        )
        .bind(&claim.id)
        .bind(claim.round as i32)
        .bind(claim.fence)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        let sent = invalidation != "missing_permit";
        let expected_reserved = if sent { 1 } else { 0 };
        assert_reserved(&f, expected_reserved).await;
        if invalidation == "none" {
            assert_eq!(rounds, 1);
            assert_eq!(status, "completed");
            assert_eq!(reason, "rounds_completed");
            assert_eq!(round, claim.round as i32 + 1);
        } else {
            assert_eq!(rounds, 0, "{invalidation}");
            assert_eq!(
                status,
                if sent { "unknown" } else { "blocked" },
                "{invalidation}"
            );
            assert_eq!(
                reason,
                if sent {
                    "request_outcome_unknown"
                } else {
                    "authorization_denied"
                },
                "{invalidation}"
            );
            assert_eq!(round, claim.round as i32, "{invalidation}");
            assert_eq!(reserved, expected_reserved, "{invalidation}");
            let candidate = f.admin.candidate_for_approval(&claim.id).await.unwrap();
            assert!(candidate["candidate"].is_null(), "{invalidation}");
            assert!(f.worker.claim().await.unwrap().is_none(), "{invalidation}");
        }
        f.cleanup().await;
    }
}

#[tokio::test]
async fn formal_finish_rolls_back_when_original_lease_expires_during_insert() {
    formal_finish_at_insert_barrier(true).await;
}

#[tokio::test]
async fn formal_finish_commits_when_original_lease_survives_insert_barrier() {
    formal_finish_at_insert_barrier(false).await;
}

async fn formal_finish_at_insert_barrier(expire_lease: bool) {
    let (f, vault, claim, reference) =
        setup_with_source(false, None, Source::AuthorizedTrial).await;
    let requester = independent_pool(&f).await;
    let endpoint = RegisteredEndpoint::trusted(
        reference.scope,
        claim.snapshot.binding.clone(),
        claim.snapshot.registration_version,
        Source::AuthorizedTrial,
        "https://finish-lease.invalid/v1".into(),
    )
    .unwrap();
    // 真实持久许可及意图，合成结果只用于完成门禁；不解密、不解析、不发送。
    let (jobs, authority) = TrustedInstallation::new(requester.clone())
        .issue(
            &claim,
            reference,
            endpoint,
            Utc::now() + chrono::Duration::minutes(5),
            claim.periodic,
        )
        .await
        .unwrap();
    jobs.background_trial(&claim, &vault)
        .reserve_sample(&claim.snapshot.binding, "Availability-1")
        .await
        .unwrap();
    assert_reserved(&f, 1).await;
    let budgets_before = finish_reserved_totals(&f).await;
    let request_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&requester)
        .await
        .unwrap();
    let blocker_pool = independent_pool(&f).await;
    let mut blocker = blocker_pool.begin().await.unwrap();
    let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *blocker)
        .await
        .unwrap();
    // 只阻塞本 schema 的证据 INSERT；不阻塞写前的权限、计划或任务检查。
    sqlx::query("LOCK TABLE quality_rounds IN SHARE MODE")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let original_lease: chrono::DateTime<Utc> = sqlx::query_scalar(
        "UPDATE quality_jobs SET lease_until=clock_timestamp()+interval '1500 milliseconds'
         WHERE id=$1 RETURNING lease_until",
    )
    .bind(&claim.id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let task_before: (String, String, i32, i64) =
        sqlx::query_as("SELECT status,reason,round,fence FROM quality_jobs WHERE id=$1")
            .bind(&claim.id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    let finished_claim = claim.clone();
    let finish = tokio::spawn(async move {
        jobs.finish(
            &finished_claim,
            Ok(claimed_success_evidence(&finished_claim)),
        )
        .await
    });
    assert!(blockers(&f.pool, request_pid).await.contains(&blocker_pid));
    let entered_insert: bool = sqlx::query_scalar(
        "SELECT query LIKE 'INSERT INTO quality_rounds%' AND wait_event_type='Lock'
         FROM pg_stat_activity WHERE pid=$1",
    )
    .bind(request_pid)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert!(entered_insert, "必须已通过写前检查并进入证据写入");
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT clock_timestamp()<$1")
            .bind(original_lease)
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        "确证 INSERT 阻塞时原租约仍有效"
    );
    if expire_lease {
        // 有界查询数据库实际时间；不以睡眠或锁超时推断过期。
        tokio::time::timeout(Duration::from_millis(1750), async {
            loop {
                let expired: bool = sqlx::query_scalar("SELECT clock_timestamp()>=$1")
                    .bind(original_lease)
                    .fetch_one(&f.pool)
                    .await
                    .unwrap();
                if expired {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("原租约必须在生产锁超时前跨期");
    }
    let other_authority_live: bool = sqlx::query_scalar(
        "SELECT a.revoked_at IS NULL AND a.expires_at>clock_timestamp()
         AND clock_timestamp()<$2 AND q.rank_ready AND q.valid_until>clock_timestamp()
         FROM quality_model_test_authorities a CROSS JOIN catalog_quotes q
         WHERE a.id=$1 AND q.id=$3",
    )
    .bind(authority.value())
    .bind(claim.snapshot.expires_at)
    .bind(&claim.snapshot.quote_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert!(other_authority_live, "仅原领取租约变化，其他期限仍有效");
    assert!(!finish.is_finished(), "不能把 SQL 锁超时当作门禁拒绝");
    blocker.commit().await.unwrap();
    tokio::time::timeout(Duration::from_secs(4), finish)
        .await
        .expect("释放已知阻塞者后完成")
        .unwrap()
        .expect("必须正常完成最终判定，而不是 SQL 超时或其他错误");
    let task_after: (String, String, i32, i64, Option<chrono::DateTime<Utc>>) = sqlx::query_as(
        "SELECT status,reason,round,fence,lease_until FROM quality_jobs WHERE id=$1",
    )
    .bind(&claim.id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let rounds: i64 = sqlx::query_scalar("SELECT count(*) FROM quality_rounds WHERE job_id=$1")
        .bind(&claim.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    if expire_lease {
        assert_eq!(rounds, 0);
        assert_eq!(
            task_after,
            (
                task_before.0,
                task_before.1,
                task_before.2,
                task_before.3,
                Some(original_lease),
            ),
            "回滚不得推进状态、fence、round 或清除原租约"
        );
        assert!(f.worker.claim().await.unwrap().is_none());
        let recovered: (String, String, i32, i64, Option<chrono::DateTime<Utc>>) = sqlx::query_as(
            "SELECT status,reason,round,fence,lease_until FROM quality_jobs WHERE id=$1",
        )
        .bind(&claim.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(
            recovered,
            (
                "unknown".into(),
                "restart_unknown".into(),
                claim.round as i32,
                claim.fence + 1,
                None,
            )
        );
    } else {
        assert_eq!(rounds, 1);
        assert_eq!(
            task_after,
            (
                "completed".into(),
                "rounds_completed".into(),
                claim.round as i32 + 1,
                claim.fence,
                None,
            )
        );
    }
    assert_eq!(finish_reserved_totals(&f).await, budgets_before);
    assert_reserved(&f, 1).await;
    let candidate = f.admin.candidate_for_approval(&claim.id).await.unwrap();
    assert!(candidate["candidate"].is_null());
    requester.close().await;
    blocker_pool.close().await;
    f.cleanup().await;
}

async fn finish_reserved_totals(f: &Fixture) -> Vec<(i64, i64, i64)> {
    let mut totals = Vec::new();
    for table in ["quality_jobs", "quality_plans", "quality_line_budgets"] {
        totals.push(
            sqlx::query_as(&format!(
                "SELECT requests_reserved,tokens_reserved,cost_reserved FROM {table}"
            ))
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        );
    }
    totals.push(
        sqlx::query_as(
            "SELECT count(*),sum(reserved_tokens)::bigint,sum(reserved_cost)::bigint FROM quality_requests",
        )
        .fetch_one(&f.pool)
        .await
        .unwrap(),
    );
    totals
}

async fn independent_pool(f: &Fixture) -> PgPool {
    let search = format!("SET search_path TO {}", f.schema);
    PgPoolOptions::new()
        .max_connections(1)
        .after_connect(move |conn, _| {
            let search = search.clone();
            Box::pin(async move {
                sqlx::query(&search).execute(conn).await?;
                Ok(())
            })
        })
        .connect_with((*f.root.connect_options()).clone())
        .await
        .unwrap()
}
async fn issue(f: &Fixture, c: &Claim, r: Reference) -> (QualityJobs, AuthorityId) {
    issue_expiring_at(f, c, r, Utc::now() + chrono::Duration::minutes(5)).await
}
async fn issue_expiring_at(
    f: &Fixture,
    c: &Claim,
    r: Reference,
    expires: chrono::DateTime<Utc>,
) -> (QualityJobs, AuthorityId) {
    let endpoint = if c.snapshot.source == Source::AuthorizedTrial {
        RegisteredEndpoint::trusted(
            r.scope,
            c.snapshot.binding.clone(),
            c.snapshot.registration_version,
            Source::AuthorizedTrial,
            "https://synthetic.invalid/v1".into(),
        )
        .unwrap()
    } else {
        endpoint(c, r)
    };
    TrustedInstallation::new(f.pool.clone())
        .issue(c, r, endpoint, expires, c.periodic)
        .await
        .unwrap()
}
async fn deny(jobs: &QualityJobs, c: &Claim, vault: &Vault) {
    let trial = jobs.background_trial(c, vault);
    assert!(
        trial
            .check_authorization(&c.snapshot.binding)
            .await
            .is_err()
    );
    assert!(
        trial
            .reserve_sample(&c.snapshot.binding, "Availability-1")
            .await
            .is_err()
    );
}

fn html_artifact_check() -> CheckSelection {
    CheckSelection {
        kind: CheckKind::HtmlDrawing,
        required: true,
        samples: 1,
        minimum_samples: 1,
    }
}

#[derive(Clone)]
struct ArtifactState {
    count: Arc<AtomicUsize>,
    revocation: Option<Arc<TrustedInstallation>>,
    authority: Arc<Mutex<Option<AuthorityId>>>,
    delay: Duration,
}

async fn artifact_endpoint(
    revocation: Option<Arc<TrustedInstallation>>,
    delay: Duration,
) -> (
    String,
    Arc<AtomicUsize>,
    Arc<Mutex<Option<AuthorityId>>>,
    tokio::task::JoinHandle<()>,
) {
    let count = Arc::new(AtomicUsize::new(0));
    let authority = Arc::new(Mutex::new(None));
    let state = ArtifactState {
        count: count.clone(),
        revocation,
        authority: authority.clone(),
        delay,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(|State(state): State<ArtifactState>| async move {
                state.count.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(state.delay).await;
                let authority = { *state.authority.lock().unwrap() };
                if let (Some(installation), Some(authority)) = (state.revocation, authority) {
                    installation.revoke(authority).await.unwrap();
                }
                Json(json!({"choices":[{"message":{"content":"<html><p>synthetic scene</p></html>"},"finish_reason":"stop"}]}))
            }),
        )
        .with_state(state);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, count, authority, server)
}

fn registered_html(
    claim: &Claim,
    reference: Reference,
    base: String,
    policy: ArtifactPolicy,
) -> api_manger_quality_jobs::credentials::background::RegisteredEndpoint {
    api_manger_quality_jobs::credentials::background::RegisteredEndpoint::trusted(
        reference.scope,
        claim.snapshot.binding.clone(),
        claim.snapshot.registration_version,
        Source::ProtocolFixture,
        base,
    )
    .unwrap()
    .register_artifacts(
        ArtifactAdapters {
            html: Some(HtmlAdapter::ChatCompletionsV1),
            image: None,
        },
        policy,
    )
    .unwrap()
}

#[tokio::test]
async fn durable_artifact_registration_bounds_media_policy_and_cannot_be_replaced() {
    let (f, vault, claim, reference) =
        setup_with_checks(false, Some(vec![html_artifact_check()])).await;
    let policy = ArtifactPolicy::bounded(1024, 2048, 4096, 60).unwrap();
    let (base, count, _, server) = artifact_endpoint(None, Duration::ZERO).await;
    let wrong_scope = Scope {
        instance_id: reference.scope.instance_id,
        upstream_target_id: reference.scope.upstream_target_id.map(|id| id + 1),
    };
    let wrong = api_manger_quality_jobs::credentials::background::RegisteredEndpoint::trusted(
        wrong_scope,
        claim.snapshot.binding.clone(),
        claim.snapshot.registration_version,
        Source::ProtocolFixture,
        base.clone(),
    )
    .unwrap()
    .register_artifacts(
        ArtifactAdapters {
            html: Some(HtmlAdapter::ChatCompletionsV1),
            image: None,
        },
        ArtifactPolicy::bounded(1024, 2048, 4096, 60).unwrap(),
    )
    .unwrap();
    assert!(
        TrustedInstallation::new(f.pool.clone())
            .issue(
                &claim,
                reference,
                wrong,
                Utc::now() + chrono::Duration::minutes(5),
                false,
            )
            .await
            .is_err()
    );
    let endpoint = registered_html(&claim, reference, base, policy);
    let (jobs, _) = TrustedInstallation::new(f.pool.clone())
        .issue(
            &claim,
            reference,
            endpoint,
            Utc::now() + chrono::Duration::minutes(5),
            false,
        )
        .await
        .unwrap();
    // 通用装配器不能替换已绑定许可的策略。
    let jobs = jobs.with_artifact_storage(ArtifactPolicy::bounded(4096, 8192, 16384, 120).unwrap());
    let trial = jobs.background_trial(&claim, &vault);
    assert!(
        trial
            .reserve_sample(&claim.snapshot.binding, "ImageGeneration-1")
            .await
            .is_err()
    );
    assert_reserved(&f, 0).await;
    trial
        .execute(&QualityExecutor::new(1).unwrap())
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let row = sqlx::query(
        "SELECT reserved_bytes,state,content,reference,metadata,extract(epoch FROM expires_at-created_at)::bigint ttl FROM quality_artifacts",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(row.get::<i64, _>("reserved_bytes"), 1024);
    assert_eq!(row.get::<String, _>("state"), "stored");
    assert!(row.get::<Option<Vec<u8>>, _>("content").is_some());
    assert!(row.get::<Option<String>, _>("reference").is_some());
    assert!(row.get::<Option<Value>, _>("metadata").is_some());
    assert_eq!(row.get::<i64, _>("ttl"), 60);
    assert_reserved(&f, 1).await;
    assert!(
        trial
            .reserve_sample(&claim.snapshot.binding, "ImageGeneration-1")
            .await
            .is_err()
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_reserved(&f, 1).await;
    server.abort();
    let _ = server.await;
    f.cleanup().await;
}

#[tokio::test]
async fn durable_artifact_without_registered_adapter_cannot_be_upgraded_or_spend_intent() {
    let (f, vault, claim, reference) =
        setup_with_checks(false, Some(vec![html_artifact_check()])).await;
    let (base, count, _, server) = artifact_endpoint(None, Duration::ZERO).await;
    let endpoint = api_manger_quality_jobs::credentials::background::RegisteredEndpoint::trusted(
        reference.scope,
        claim.snapshot.binding.clone(),
        claim.snapshot.registration_version,
        Source::ProtocolFixture,
        base,
    )
    .unwrap();
    let (jobs, _) = TrustedInstallation::new(f.pool.clone())
        .issue(
            &claim,
            reference,
            endpoint,
            Utc::now() + chrono::Duration::minutes(5),
            false,
        )
        .await
        .unwrap();
    let jobs = jobs.with_artifact_storage(ArtifactPolicy::bounded(1024, 2048, 4096, 60).unwrap());
    let trial = jobs.background_trial(&claim, &vault);
    assert!(
        trial
            .reserve_sample(&claim.snapshot.binding, "HtmlDrawing-1")
            .await
            .is_err()
    );
    assert_reserved(&f, 0).await;
    trial
        .execute(&QualityExecutor::new(1).unwrap())
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 0);
    assert_reserved(&f, 0).await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM quality_artifacts")
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        0
    );
    server.abort();
    let _ = server.await;
    f.cleanup().await;
}

#[tokio::test]
async fn revocation_after_response_keeps_intent_and_reservation_but_writes_no_artifact() {
    let (f, vault, claim, reference) =
        setup_with_checks(false, Some(vec![html_artifact_check()])).await;
    let policy = ArtifactPolicy::bounded(1024, 2048, 4096, 60).unwrap();
    let independent = Arc::new(TrustedInstallation::new(independent_pool(&f).await));
    // 回环夹具在发放许可前启动，登记摘要绑定其唯一监听地址；回包时独立连接撤回许可。
    let (base, count, authority, server) =
        artifact_endpoint(Some(independent.clone()), Duration::ZERO).await;
    let endpoint = registered_html(&claim, reference, base, policy);
    let (jobs, id) = TrustedInstallation::new(f.pool.clone())
        .issue(
            &claim,
            reference,
            endpoint,
            Utc::now() + chrono::Duration::minutes(5),
            false,
        )
        .await
        .unwrap();
    *authority.lock().unwrap() = Some(id);
    let trial = jobs.background_trial(&claim, &vault);
    trial
        .execute(&QualityExecutor::new(1).unwrap())
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let row = sqlx::query(
        "SELECT reserved_bytes,state,content,reference,sha256,media_type,metadata FROM quality_artifacts",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(row.get::<i64, _>("reserved_bytes"), 1024);
    assert_eq!(row.get::<String, _>("state"), "reserved");
    assert!(row.get::<Option<Vec<u8>>, _>("content").is_none());
    assert!(row.get::<Option<String>, _>("reference").is_none());
    assert!(row.get::<Option<String>, _>("sha256").is_none());
    assert!(row.get::<Option<String>, _>("media_type").is_none());
    assert!(row.get::<Option<Value>, _>("metadata").is_none());
    assert_reserved(&f, 1).await;
    let revoked: bool = sqlx::query_scalar(
        "SELECT revoked_at IS NOT NULL FROM quality_model_test_authorities WHERE id=$1",
    )
    .bind(id.value())
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert!(revoked);
    server.abort();
    let _ = server.await;
    f.cleanup().await;
}

#[tokio::test]
async fn permit_expiring_while_artifact_response_is_in_flight_does_not_write_metadata() {
    let (f, vault, mut claim, reference) =
        setup_with_checks(false, Some(vec![html_artifact_check()])).await;
    claim.spec.request_timeout_seconds = 10;
    claim.spec.round_timeout_seconds = 10;
    let independent = Arc::new(TrustedInstallation::new(independent_pool(&f).await));
    let (base, count, _, server) =
        artifact_endpoint(Some(independent), Duration::from_secs(5)).await;
    let endpoint = registered_html(
        &claim,
        reference,
        base,
        ArtifactPolicy::bounded(1024, 2048, 4096, 60).unwrap(),
    );
    let (jobs, _) = TrustedInstallation::new(f.pool.clone())
        .issue(
            &claim,
            reference,
            endpoint,
            Utc::now() + chrono::Duration::seconds(4),
            false,
        )
        .await
        .unwrap();
    jobs.background_trial(&claim, &vault)
        .execute(&QualityExecutor::new(1).unwrap())
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let row = sqlx::query(
        "SELECT state,content,reference,sha256,media_type,metadata FROM quality_artifacts",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("state"), "reserved");
    assert!(row.get::<Option<Vec<u8>>, _>("content").is_none());
    assert!(row.get::<Option<String>, _>("reference").is_none());
    assert!(row.get::<Option<String>, _>("sha256").is_none());
    assert!(row.get::<Option<String>, _>("media_type").is_none());
    assert!(row.get::<Option<Value>, _>("metadata").is_none());
    assert_reserved(&f, 1).await;
    server.abort();
    let _ = server.await;
    f.cleanup().await;
}
// 只观察具体后端的等待关系，不重试业务操作，不以睡眠猜测锁已获得。
async fn blockers(pool: &PgPool, pid: i32) -> Vec<i32> {
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let pids: Vec<i32> = sqlx::query_scalar("SELECT pg_blocking_pids($1)")
                .bind(pid)
                .fetch_one(pool)
                .await
                .unwrap();
            if !pids.is_empty() {
                return pids;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("应观察到准确数据库锁等待")
}
#[tokio::test]
async fn durable_independent_revocation_prevents_decrypt_and_regrant_of_same_lease() {
    let (f, vault, c, r) = setup(false).await;
    let (jobs, id) = issue(&f, &c, r).await;
    assert!(
        jobs.background_trial(&c, &vault)
            .check_authorization(&c.snapshot.binding)
            .await
            .is_ok()
    );
    let separate = independent_pool(&f).await;
    let installation = TrustedInstallation::new(separate.clone());
    installation
        .revoke(AuthorityId::for_revocation(id.value()).unwrap())
        .await
        .unwrap();
    installation.revoke(id).await.unwrap();
    deny(&jobs, &c, &vault).await;
    assert_reserved(&f, 0).await;
    assert!(
        installation
            .issue(
                &c,
                r,
                endpoint(&c, r),
                Utc::now() + chrono::Duration::minutes(5),
                false
            )
            .await
            .is_err()
    );
    let restarted = QualityJobs::worker(separate.clone());
    assert!(matches!(
        restarted
            .background_trial(&c, &vault)
            .check_authorization(&c.snapshot.binding)
            .await,
        Err(Reason::CheckNotConfigured)
    ));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM quality_model_test_authorities WHERE revoked_at IS NOT NULL"
        )
        .fetch_one(&f.pool)
        .await
        .unwrap(),
        1
    );
    // 数据库也不允许误更新或清理墓碑使旧租约重新生效。
    for sql in [
        "UPDATE quality_model_test_authorities SET revoked_at=NULL",
        "DELETE FROM quality_model_test_authorities",
    ] {
        assert!(sqlx::query(sql).execute(&f.pool).await.is_err());
    }
    separate.close().await;
    f.cleanup().await;
}
#[tokio::test]
async fn durable_current_versions_expiry_and_same_claim_endpoint_mismatch_fail_closed() {
    for change in [
        "expiry",
        "permission_regrant",
        "registration",
        "credential",
        "lease",
        "endpoint",
    ] {
        let (f, vault, c, r) = setup(false).await;
        let installation = TrustedInstallation::new(f.pool.clone());
        let expires =
            Utc::now() + chrono::Duration::seconds(if change == "expiry" { 1 } else { 300 });
        let (jobs, _) = installation
            .issue(&c, r, endpoint(&c, r), expires, false)
            .await
            .unwrap();
        assert!(
            jobs.background_trial(&c, &vault)
                .check_authorization(&c.snapshot.binding)
                .await
                .is_ok()
        );
        match change {
            "expiry" => tokio::time::sleep(Duration::from_millis(1100)).await,
            "permission_regrant" => {
                vault
                    .set_grant(&"a".repeat(64), f.actor, r.scope, Purpose::ModelTest, false)
                    .await
                    .unwrap();
                vault
                    .set_grant(&"a".repeat(64), f.actor, r.scope, Purpose::ModelTest, true)
                    .await
                    .unwrap();
            }
            "registration" => {
                let mut snapshot = c.snapshot.clone();
                snapshot.registration_version += 1;
                f.register(&snapshot).await;
            }
            "credential" => {
                vault
                    .rotate(
                        &"a".repeat(64),
                        r,
                        Secret::new("synthetic-durable-rotated".into()),
                    )
                    .await
                    .unwrap();
            }
            "lease" => {
                sqlx::query("UPDATE quality_jobs SET fence=fence+1 WHERE id=$1")
                    .bind(&c.id)
                    .execute(&f.pool)
                    .await
                    .unwrap();
            }
            _ => {
                let changed = RegisteredEndpoint::trusted(
                    r.scope,
                    c.snapshot.binding.clone(),
                    c.snapshot.registration_version,
                    Source::ProtocolFixture,
                    "http://127.0.0.1:2/v1".into(),
                )
                .unwrap();
                assert!(
                    installation
                        .issue(&c, r, changed, expires, false)
                        .await
                        .is_err()
                );
                // 原登记仍有效；替换请求被拒绝不应破坏已有合法句柄。
                assert!(
                    jobs.background_trial(&c, &vault)
                        .check_authorization(&c.snapshot.binding)
                        .await
                        .is_ok()
                );
                assert_reserved(&f, 0).await;
                f.cleanup().await;
                continue;
            }
        }
        deny(&jobs, &c, &vault).await;
        assert_reserved(&f, 0).await;
        assert!(
            installation
                .issue(
                    &c,
                    r,
                    endpoint(&c, r),
                    Utc::now() + chrono::Duration::minutes(5),
                    false
                )
                .await
                .is_err()
        );
        f.cleanup().await;
    }
}
#[tokio::test]
async fn durable_claim_mutations_and_periodic_permission_have_no_effects() {
    let (f, vault, c, r) = setup(true).await;
    let installation = TrustedInstallation::new(f.pool.clone());
    assert!(
        installation
            .issue(
                &c,
                r,
                endpoint(&c, r),
                Utc::now() + chrono::Duration::minutes(5),
                false
            )
            .await
            .is_err()
    );
    let (jobs, _) = issue(&f, &c, r).await;
    for field in 0..13 {
        let mut other = c.clone();
        match field {
            0 => other.actor += 1,
            1 => other.snapshot.instance_id = Some(f.instance + 1),
            2 => other.snapshot.upstream_target_id = Some(r.scope.upstream_target_id.unwrap() + 1),
            3 => other.snapshot.binding.line_id.push('x'),
            4 => other.snapshot.binding.request_model.push('x'),
            5 => other.snapshot.binding.expected_model.push('x'),
            6 => other.snapshot.binding.mapping_version.push('x'),
            7 => other.snapshot.registration_version += 1,
            8 => other.snapshot.credential_version = Some(r.version + 1),
            9 => other.key.push('x'),
            10 => other.version += 1,
            11 => other.round += 1,
            _ => other.fence += 1,
        }
        deny(&jobs, &other, &vault).await;
        assert_reserved(&f, 0).await;
    }
    jobs.background_trial(&c, &vault)
        .reserve_sample(&c.snapshot.binding, "Availability-1")
        .await
        .unwrap();
    assert_reserved(&f, 1).await;
    assert!(
        jobs.background_trial(&c, &vault)
            .reserve_sample(&c.snapshot.binding, "Availability-1")
            .await
            .is_err()
    );
    assert_reserved(&f, 1).await;
    let status: String = sqlx::query_scalar("SELECT status FROM quality_jobs WHERE id=$1")
        .bind(&c.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(status, "unknown");
    f.cleanup().await;
}
#[tokio::test]
async fn durable_shared_authority_lock_orders_budget_commit_before_independent_revoke() {
    let (f, vault, c, r) = setup(false).await;
    let requester = independent_pool(&f).await;
    let (jobs, id) = TrustedInstallation::new(requester.clone())
        .issue(
            &c,
            r,
            endpoint(&c, r),
            Utc::now() + chrono::Duration::minutes(5),
            false,
        )
        .await
        .unwrap();
    let request_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&requester)
        .await
        .unwrap();
    let revoker = independent_pool(&f).await;
    let revoke_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&revoker)
        .await
        .unwrap();
    assert_ne!(request_pid, revoke_pid);
    sqlx::query(
        "INSERT INTO quality_line_budgets(plan_key,line_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(&c.key)
    .bind(&c.snapshot.binding.line_id)
    .execute(&f.pool)
    .await
    .unwrap();
    let mut budget = f.pool.begin().await.unwrap();
    sqlx::query(
        "SELECT plan_key FROM quality_line_budgets WHERE plan_key=$1 AND line_id=$2 FOR UPDATE",
    )
    .bind(&c.key)
    .bind(&c.snapshot.binding.line_id)
    .execute(&mut *budget)
    .await
    .unwrap();
    let vault = Arc::new(vault);
    let send = {
        let jobs = jobs.clone();
        let c = c.clone();
        let vault = vault.clone();
        tokio::spawn(async move {
            jobs.background_trial(&c, &*vault)
                .reserve_sample(&c.snapshot.binding, "Availability-1")
                .await
        })
    };
    blockers(&f.pool, request_pid).await;
    let revoke = {
        let revoker = revoker.clone();
        tokio::spawn(async move { TrustedInstallation::new(revoker).revoke(id).await })
    };
    assert!(blockers(&f.pool, revoke_pid).await.contains(&request_pid));
    budget.commit().await.unwrap();
    send.await.unwrap().unwrap();
    revoke.await.unwrap().unwrap();
    deny(&jobs, &c, &vault).await;
    assert_reserved(&f, 1).await;
    jobs.finish(&c, Err(Reason::Timeout)).await.unwrap();
    let status: String = sqlx::query_scalar("SELECT status FROM quality_jobs WHERE id=$1")
        .bind(&c.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(status, "unknown");
    requester.close().await;
    revoker.close().await;
    f.cleanup().await;
}
#[tokio::test]
async fn durable_revoke_committing_first_denies_waiting_intent_without_budget() {
    let (f, vault, c, r) = setup(false).await;
    let requester = independent_pool(&f).await;
    let (jobs, id) = TrustedInstallation::new(requester.clone())
        .issue(
            &c,
            r,
            endpoint(&c, r),
            Utc::now() + chrono::Duration::minutes(5),
            false,
        )
        .await
        .unwrap();
    let request_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&requester)
        .await
        .unwrap();
    let revoker = independent_pool(&f).await;
    let mut tx = revoker.begin().await.unwrap();
    let revoke_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE quality_model_test_authorities SET revoked_at=clock_timestamp() WHERE id=$1",
    )
    .bind(id.value())
    .execute(&mut *tx)
    .await
    .unwrap();
    let send = tokio::spawn(async move {
        jobs.background_trial(&c, &vault)
            .reserve_sample(&c.snapshot.binding, "Availability-1")
            .await
    });
    assert!(blockers(&f.pool, request_pid).await.contains(&revoke_pid));
    assert_reserved(&f, 0).await;
    tx.commit().await.unwrap();
    assert!(send.await.unwrap().is_err());
    assert_reserved(&f, 0).await;
    requester.close().await;
    revoker.close().await;
    f.cleanup().await;
}
#[tokio::test]
async fn durable_revocation_does_not_revoke_an_unrelated_target() {
    let (f, vault, c, r) = setup(false).await;
    let target = vault
        .register_upstream_target(&"a".repeat(64), f.instance)
        .await
        .unwrap();
    let scope = Scope {
        instance_id: f.instance,
        upstream_target_id: Some(target),
    };
    vault
        .set_grant(&"a".repeat(64), f.actor, scope, Purpose::ModelTest, true)
        .await
        .unwrap();
    let other_ref = vault
        .create(
            &"a".repeat(64),
            scope,
            Purpose::ModelTest,
            Secret::new("synthetic-durable-unrelated".into()),
        )
        .await
        .unwrap()
        .reference;
    let line = fixture_line(&f, "durable_other");
    let mut snapshot = f.line(&line).await;
    snapshot.registration_version += 1;
    snapshot.upstream_target_id = Some(target);
    snapshot.credential_id = Some(other_ref.id);
    snapshot.credential_version = Some(other_ref.version);
    f.register(&snapshot).await;
    f.enqueue("durable_other", one(&[&line])).await;
    let other = f.worker.claim().await.unwrap().unwrap();
    assert_eq!(other.snapshot.binding.line_id, line);
    // 所有授权变更完成后才分别发放，避免把 actor 版本变化误判为目标间干扰。
    let (jobs, id) = issue(&f, &c, r).await;
    let (allowed, _) = issue(&f, &other, other_ref).await;
    let separate = independent_pool(&f).await;
    TrustedInstallation::new(separate.clone())
        .revoke(id)
        .await
        .unwrap();
    deny(&jobs, &c, &vault).await;
    assert!(
        allowed
            .background_trial(&other, &vault)
            .check_authorization(&other.snapshot.binding)
            .await
            .is_ok()
    );
    allowed
        .background_trial(&other, &vault)
        .reserve_sample(&other.snapshot.binding, "Availability-1")
        .await
        .unwrap();
    assert_reserved(&f, 1).await;
    separate.close().await;
    f.cleanup().await;
}
