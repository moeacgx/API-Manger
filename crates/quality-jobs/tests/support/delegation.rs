//! 仅 CI 隔离 PostgreSQL 执行；不启动 HTTP，不使用生产密钥或网络。
use super::*;
use api_manger_access::{
    Secret,
    credentials::{Credentials, KeyRing, Purpose, Reference, Scope, Validator, Verdict},
    postgres::PostgresStore,
};
use api_manger_quality_jobs::{credentials::background::RegisteredEndpoint, worker::Claim};
struct SyntheticValidator;
impl Validator for SyntheticValidator {
    async fn validate(&self, _: Scope, purpose: Purpose, _: &Secret) -> Verdict {
        if purpose == Purpose::ModelTest {
            Verdict::Approved
        } else {
            Verdict::Rejected
        }
    }
}
type Vault = Credentials<PostgresStore, SyntheticValidator>;

/// 跨 schema 的 PostgreSQL advisory line 锁是数据库全局的；每个隔离 fixture
/// 使用自己的线路键，防止并行用例互相争用同一个业务线路锁。
fn fixture_line(fixture: &Fixture, label: &str) -> String {
    format!(
        "{label}_{}",
        fixture.schema.strip_prefix("quality_").unwrap()
    )
}
async fn setup(periodic: bool) -> (Fixture, Vault, Claim, Reference) {
    setup_with_checks(periodic, None).await
}
async fn setup_with_checks(
    periodic: bool,
    checks: Option<Vec<CheckSelection>>,
) -> (Fixture, Vault, Claim, Reference) {
    setup_with_source(periodic, checks, Source::ProtocolFixture).await
}
async fn setup_with_source(
    periodic: bool,
    checks: Option<Vec<CheckSelection>>,
    source: Source,
) -> (Fixture, Vault, Claim, Reference) {
    let f = Fixture::new().await;
    let vault = Credentials::new(
        PostgresStore::new(f.pool.clone()),
        KeyRing::from_test_config(Secret::new(format!("1;1:{}", "ab".repeat(32)))).unwrap(),
        SyntheticValidator,
        Duration::from_secs(1),
    )
    .unwrap();
    let token = "a".repeat(64);
    let target = vault
        .register_upstream_target(&token, f.instance)
        .await
        .unwrap();
    let scope = Scope {
        instance_id: f.instance,
        upstream_target_id: Some(target),
    };
    vault
        .set_grant(&token, f.actor, scope, Purpose::ModelTest, true)
        .await
        .unwrap();
    let reference = vault
        .create(
            &token,
            scope,
            Purpose::ModelTest,
            Secret::new("synthetic-delegation-test-only".into()),
        )
        .await
        .unwrap()
        .reference;
    let line = fixture_line(&f, "delegated");
    let mut snapshot = f.line(&line).await;
    snapshot.registration_version += 1;
    snapshot.upstream_target_id = Some(target);
    snapshot.credential_id = Some(reference.id);
    snapshot.credential_version = Some(reference.version);
    snapshot.source = source;
    f.register(&snapshot).await;
    let mut spec = one(&[&line]);
    if let Some(checks) = checks {
        spec.selections[0].checks = checks;
        // Artifact tests can hold the response past permit expiry. Persist the
        // timeout before claiming so the signed claim matches the plan.
        spec.request_timeout_seconds = 10;
        spec.round_timeout_seconds = 10;
    }
    if periodic {
        spec.periodic_seconds = Some(60)
    }
    f.enqueue("delegated", spec).await;
    if periodic {
        sqlx::query("UPDATE quality_operations SET periodic=true")
            .execute(&f.pool)
            .await
            .unwrap();
    }
    let claim = f.worker.claim().await.unwrap().unwrap();
    (f, vault, claim, reference)
}
fn endpoint(claim: &Claim, reference: Reference) -> RegisteredEndpoint {
    RegisteredEndpoint::trusted(
        reference.scope,
        claim.snapshot.binding.clone(),
        claim.snapshot.registration_version,
        Source::ProtocolFixture,
        "http://127.0.0.1:1/v1".into(),
    )
    .unwrap()
}
async fn assert_reserved(f: &Fixture, count: i64) {
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM quality_requests")
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        count
    );
    for table in ["quality_jobs", "quality_plans", "quality_line_budgets"] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(&format!(
                "SELECT coalesce(sum(requests_reserved),0)::bigint FROM {table}"
            ))
            .fetch_one(&f.pool)
            .await
            .unwrap(),
            count
        );
    }
}
#[tokio::test]
async fn background_opt_in_needs_no_session_and_committed_intent_survives_withdrawal() {
    for periodic in [false, true] {
        let (f, vault, claim, reference) = setup(periodic).await;
        let (jobs, withdrawal) = f
            .worker
            .delegate_background_trial(
                &claim,
                reference,
                endpoint(&claim, reference),
                Utc::now() + chrono::Duration::minutes(5),
                periodic,
            )
            .await
            .unwrap();
        sqlx::query("DELETE FROM access_sessions")
            .execute(&f.pool)
            .await
            .unwrap();
        let port = jobs.background_trial(&claim, &vault);
        let target = port
            .check_authorization(&claim.snapshot.binding)
            .await
            .unwrap();
        assert_eq!(target, api_manger_quality::EvidenceSource::ProtocolFixture);
        assert_reserved(&f, 0).await;
        port.reserve_sample(&claim.snapshot.binding, "Availability-1")
            .await
            .unwrap();
        assert_reserved(&f, 1).await;
        withdrawal.revoke().await;
        assert!(
            port.check_authorization(&claim.snapshot.binding)
                .await
                .is_err()
        );
        assert!(
            port.reserve_sample(&claim.snapshot.binding, "Availability-2")
                .await
                .is_err()
        );
        assert_reserved(&f, 1).await;
        jobs.finish(&claim, Err(Reason::Timeout)).await.unwrap();
        let status: String = sqlx::query_scalar("SELECT status FROM quality_jobs WHERE id=$1")
            .bind(&claim.id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
        assert_eq!(status, "unknown");
        assert!(jobs.claim().await.unwrap().is_none());
        f.cleanup().await;
    }
}
#[tokio::test]
async fn absent_or_mismatched_delegation_cannot_resolve_or_reserve() {
    let (f, vault, claim, reference) = setup(false).await;
    let port = f.worker.background_trial(&claim, &vault);
    assert!(matches!(
        port.check_authorization(&claim.snapshot.binding).await,
        Err(Reason::CheckNotConfigured)
    ));
    assert!(
        port.reserve_sample(&claim.snapshot.binding, "Availability-1")
            .await
            .is_err()
    );
    for field in [
        "purpose",
        "actor",
        "instance",
        "target",
        "line",
        "model",
        "mapping",
        "registration",
        "plan",
        "plan_version",
        "credential",
        "generation",
        "round",
        "fence",
        "periodic",
    ] {
        let mut changed = claim.clone();
        let mut r = reference;
        match field {
            "purpose" => r.purpose = Purpose::UpstreamAdmin,
            "actor" => changed.actor += 1,
            "instance" => changed.snapshot.instance_id = Some(f.instance + 1),
            "target" => {
                changed.snapshot.upstream_target_id =
                    Some(reference.scope.upstream_target_id.unwrap() + 1)
            }
            "line" => changed.snapshot.binding.line_id = "wrong-line".into(),
            "model" => changed.snapshot.binding.request_model = "wrong-model".into(),
            "mapping" => changed.snapshot.binding.mapping_version = "wrong-map".into(),
            "registration" => changed.snapshot.registration_version += 1,
            "plan" => changed.key = "absent_plan".into(),
            "plan_version" => changed.version += 1,
            "credential" => r.id += 1,
            "generation" => r.version += 1,
            "round" => changed.round += 1,
            "fence" => changed.fence += 1,
            _ => changed.periodic = true,
        }
        assert!(
            f.worker
                .delegate_background_trial(
                    &changed,
                    r,
                    endpoint(&claim, reference),
                    Utc::now() + chrono::Duration::minutes(5),
                    false
                )
                .await
                .is_err(),
            "{field}"
        );
        assert_reserved(&f, 0).await;
    }
    for expires in [
        Utc::now() - chrono::Duration::seconds(1),
        Utc::now() + chrono::Duration::hours(2),
    ] {
        assert!(
            f.worker
                .delegate_background_trial(
                    &claim,
                    reference,
                    endpoint(&claim, reference),
                    expires,
                    false
                )
                .await
                .is_err()
        );
    }
    assert_reserved(&f, 0).await;
    f.cleanup().await;
}
#[tokio::test]
async fn current_delegation_is_rechecked_after_resolution_before_intent() {
    for change in [
        "revoke",
        "expire",
        "lease",
        "registration",
        "credential",
        "credential_revoke",
        "missing_grant",
        "grant",
        "actor",
        "instance",
        "target",
        "plan",
        "periodic",
    ] {
        let (f, vault, claim, reference) = setup(false).await;
        let expires =
            Utc::now() + chrono::Duration::seconds(if change == "expire" { 2 } else { 300 });
        let (jobs, withdrawal) = f
            .worker
            .delegate_background_trial(
                &claim,
                reference,
                endpoint(&claim, reference),
                expires,
                false,
            )
            .await
            .unwrap();
        let port = jobs.background_trial(&claim, &vault);
        assert!(
            port.check_authorization(&claim.snapshot.binding)
                .await
                .is_ok()
        );
        match change {
            "revoke" => withdrawal.revoke().await,
            "expire" => tokio::time::sleep(Duration::from_millis(2100)).await,
            "lease" => {
                sqlx::query("UPDATE quality_jobs SET fence=fence+1,lease_until=clock_timestamp()-interval '1 second'").execute(&f.pool).await.unwrap();
            }
            "registration" => {
                let mut s = claim.snapshot.clone();
                s.registration_version += 1;
                f.register(&s).await;
            }
            "credential" => {
                vault
                    .rotate(
                        &"a".repeat(64),
                        reference,
                        Secret::new("synthetic-next-generation".into()),
                    )
                    .await
                    .unwrap();
            }
            "credential_revoke" => {
                sqlx::query(
                    "UPDATE access_credentials SET revoked=true,version=version+1 WHERE id=$1",
                )
                .bind(reference.id)
                .execute(&f.pool)
                .await
                .unwrap();
            }
            "missing_grant" => {
                vault
                    .set_grant(
                        &"a".repeat(64),
                        f.actor,
                        reference.scope,
                        Purpose::ModelTest,
                        false,
                    )
                    .await
                    .unwrap();
            }
            "grant" => {
                vault
                    .set_grant(
                        &"a".repeat(64),
                        f.actor,
                        reference.scope,
                        Purpose::ModelTest,
                        false,
                    )
                    .await
                    .unwrap();
                vault
                    .set_grant(
                        &"a".repeat(64),
                        f.actor,
                        reference.scope,
                        Purpose::ModelTest,
                        true,
                    )
                    .await
                    .unwrap();
            }
            "actor" => {
                sqlx::query("UPDATE access_users SET enabled=false,management_version=management_version+1 WHERE id=$1").bind(f.actor).execute(&f.pool).await.unwrap();
            }
            "instance" => {
                sqlx::query(
                    "UPDATE access_instances SET enabled=false,version=version+1 WHERE id=$1",
                )
                .bind(f.instance)
                .execute(&f.pool)
                .await
                .unwrap();
            }
            "target" => {
                sqlx::query("UPDATE access_credential_targets SET enabled=false,version=version+1 WHERE id=$1").bind(reference.scope.upstream_target_id).execute(&f.pool).await.unwrap();
            }
            "plan" => {
                f.admin
                    .save(
                        "delegated",
                        SavePlan {
                            expected_version: 1,
                            spec: one(&[&claim.snapshot.binding.line_id]),
                        },
                    )
                    .await
                    .unwrap();
            }
            _ => {
                sqlx::query("UPDATE quality_operations SET periodic=true")
                    .execute(&f.pool)
                    .await
                    .unwrap();
            }
        }
        assert!(
            port.reserve_sample(&claim.snapshot.binding, "Availability-1")
                .await
                .is_err(),
            "{change}"
        );
        assert!(
            port.check_authorization(&claim.snapshot.binding)
                .await
                .is_err(),
            "{change}"
        );
        assert_reserved(&f, 0).await;
        f.cleanup().await;
    }
}
#[tokio::test]
async fn same_sample_replay_still_fences_unknown_and_does_not_spend_twice() {
    let (f, vault, claim, reference) = setup(false).await;
    let (jobs, _) = f
        .worker
        .delegate_background_trial(
            &claim,
            reference,
            endpoint(&claim, reference),
            Utc::now() + chrono::Duration::minutes(5),
            false,
        )
        .await
        .unwrap();
    let port = jobs.background_trial(&claim, &vault);
    port.reserve_sample(&claim.snapshot.binding, "Availability-1")
        .await
        .unwrap();
    assert!(
        port.reserve_sample(&claim.snapshot.binding, "Availability-1")
            .await
            .is_err()
    );
    assert_reserved(&f, 1).await;
    let status: String = sqlx::query_scalar("SELECT status FROM quality_jobs WHERE id=$1")
        .bind(&claim.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(status, "unknown");
    assert!(f.admin.candidate(&claim.id).await.unwrap()["candidate"].is_null());
    f.cleanup().await;
}

fn observed_sample(id: &str) -> api_manger_quality::SampleEvidence {
    api_manger_quality::SampleEvidence {
        output_performance: None,
        sample_id: id.into(),
        concurrency_wait_ms: 0,
        started_at_ms: 1,
        ended_at_ms: 3,
        latency_ms: Some(1),
        request_attempted: true,
        request_started_at_ms: Some(1),
        request_ended_at_ms: Some(2),
        outcome: api_manger_quality::Outcome::Failed,
        reason: Reason::TokenRejected,
        http_status: Some(401),
        response_sha256: None,
        cached_tokens: None,
        prompt_tokens: None,
        score: None,
        artifact: None,
    }
}
fn finished_evidence(
    claim: &Claim,
    samples: Vec<api_manger_quality::SampleEvidence>,
) -> api_manger_quality::RoundEvidence {
    use api_manger_quality::{
        CheckEvidence, EvidenceSource, Outcome, RoundEvidence, SampleStatistics,
    };
    RoundEvidence {
        binding: claim.snapshot.binding.clone(),
        source: EvidenceSource::ProtocolFixture,
        executor_version: "synthetic-reconciliation".into(),
        plan_key: claim.key.clone(),
        plan_version: claim.version.to_string(),
        round: claim.round,
        started_at_ms: 1,
        ended_at_ms: 3,
        duration_ms: 2,
        maximum_duration_ms: 5000,
        outcome: Outcome::Failed,
        requests_used: samples.iter().filter(|s| s.request_attempted).count() as u32,
        qualifies_for_intake: false,
        checks: vec![CheckEvidence {
            kind: CheckKind::Availability,
            check_version: "1".into(),
            sample_bank_version: "fixed-v1".into(),
            required: true,
            outcome: Outcome::Failed,
            reason: Reason::TokenRejected,
            samples,
            statistics: SampleStatistics::default(),
        }],
    }
}
#[tokio::test]
async fn durable_intents_require_each_exact_sample_outcome_before_round_settles() {
    for case in [
        "missing",
        "unconfirmed",
        "missing_with_observed",
        "unconfirmed_with_observed",
        "all_accounted",
        "no_intent",
    ] {
        let (f, vault, claim, reference) = setup(false).await;
        let (jobs, _) = f
            .worker
            .delegate_background_trial(
                &claim,
                reference,
                endpoint(&claim, reference),
                Utc::now() + chrono::Duration::minutes(5),
                false,
            )
            .await
            .unwrap();
        let trial = jobs.background_trial(&claim, &vault);
        let mut samples = Vec::new();
        let mut count = 0;
        if case != "no_intent" {
            trial
                .reserve_sample(&claim.snapshot.binding, "Availability-1")
                .await
                .unwrap();
            count += 1;
            if case.starts_with("unconfirmed") {
                let mut sample = observed_sample("Availability-1");
                sample.request_attempted = false;
                sample.http_status = None;
                sample.request_started_at_ms = None;
                sample.request_ended_at_ms = None;
                sample.reason = Reason::AuthorizationDenied;
                samples.push(sample);
            } else if case == "all_accounted" {
                samples.push(observed_sample("Availability-1"));
            }
        }
        if case.ends_with("with_observed") || case == "all_accounted" {
            trial
                .reserve_sample(&claim.snapshot.binding, "Availability-2")
                .await
                .unwrap();
            count += 1;
            samples.push(observed_sample("Availability-2"));
        }
        jobs.finish(&claim, Ok(finished_evidence(&claim, samples)))
            .await
            .unwrap();
        assert_reserved(&f, count).await;
        let status: String = sqlx::query_scalar("SELECT status FROM quality_jobs WHERE id=$1")
            .bind(&claim.id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
        let accounted = case == "all_accounted" || case == "no_intent";
        assert_eq!(
            status,
            if accounted { "completed" } else { "unknown" },
            "{case}"
        );
        // 即使之后有人改了短状态，已有轮记录仍不能替未对账意图背书。
        if !accounted {
            sqlx::query("UPDATE quality_jobs SET status='completed' WHERE id=$1")
                .bind(&claim.id)
                .execute(&f.pool)
                .await
                .unwrap();
        }
        let next = f
            .admin
            .enqueue(
                "delegated",
                Enqueue {
                    expected_version: 1,
                    operation_key: "after-finish".into(),
                },
            )
            .await
            .unwrap();
        if !accounted {
            assert_eq!(next["items"][0]["reason"], "prior_unknown");
        } else {
            assert_ne!(next["items"][0]["reason"], "prior_unknown");
        }
        f.cleanup().await;
    }
}
#[tokio::test]
async fn delegated_cross_plan_unknown_follows_exact_line_registration_not_unrelated_line() {
    let (f, vault, claim, reference) = setup(false).await;
    let (jobs, _) = f
        .worker
        .delegate_background_trial(
            &claim,
            reference,
            endpoint(&claim, reference),
            Utc::now() + chrono::Duration::minutes(5),
            false,
        )
        .await
        .unwrap();
    jobs.background_trial(&claim, &vault)
        .reserve_sample(&claim.snapshot.binding, "Availability-1")
        .await
        .unwrap();
    jobs.finish(&claim, Ok(finished_evidence(&claim, vec![])))
        .await
        .unwrap();
    // 既有非委托夹具仍按旧计划范围领取；委托发放/发送必须跨计划拒绝同登记未结意图。
    f.enqueue("different_key", one(&[&claim.snapshot.binding.line_id]))
        .await;
    let other = f.worker.claim().await.unwrap().unwrap();
    assert_eq!(other.key, "different_key");
    assert!(
        f.worker
            .delegate_background_trial(
                &other,
                reference,
                endpoint(&other, reference),
                Utc::now() + chrono::Duration::minutes(5),
                false
            )
            .await
            .is_err()
    );
    assert_reserved(&f, 1).await;
    f.worker
        .finish(&other, Err(Reason::CheckNotConfigured))
        .await
        .unwrap();
    let unrelated_line = fixture_line(&f, "unrelated");
    let mut snapshot = f.line(&unrelated_line).await;
    snapshot.registration_version += 1;
    snapshot.upstream_target_id = reference.scope.upstream_target_id;
    snapshot.credential_id = Some(reference.id);
    snapshot.credential_version = Some(reference.version);
    f.register(&snapshot).await;
    f.enqueue("unrelated_key", one(&[&unrelated_line])).await;
    let other = f.worker.claim().await.unwrap().unwrap();
    assert_eq!(other.snapshot.binding.line_id, unrelated_line);
    let (allowed, _) = f
        .worker
        .delegate_background_trial(
            &other,
            reference,
            endpoint(&other, reference),
            Utc::now() + chrono::Duration::minutes(5),
            false,
        )
        .await
        .unwrap();
    allowed
        .background_trial(&other, &vault)
        .reserve_sample(&other.snapshot.binding, "Availability-1")
        .await
        .unwrap();
    assert_reserved(&f, 2).await;
    f.cleanup().await;
}
#[tokio::test]
async fn delegated_generic_execute_rejects_alternate_same_binding_port_before_authorization() {
    struct Alternate(AtomicUsize);
    impl AuthorizedTargetPort for Alternate {
        async fn authorize(&self, binding: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
            self.0.fetch_add(1, Ordering::SeqCst);
            AuthorizedTarget::protocol_fixture(
                binding.clone(),
                "http://127.0.0.1:2/v1",
                "synthetic-only".into(),
                Capabilities {
                    text: true,
                    html_drawing: false,
                    image_generation: false,
                },
            )
        }
    }
    let (f, _vault, claim, reference) = setup(false).await;
    let (jobs, _) = f
        .worker
        .delegate_background_trial(
            &claim,
            reference,
            endpoint(&claim, reference),
            Utc::now() + chrono::Duration::minutes(5),
            false,
        )
        .await
        .unwrap();
    let alternate = Alternate(AtomicUsize::new(0));
    assert_eq!(
        jobs.execute(&claim, &QualityExecutor::new(1).unwrap(), &alternate)
            .await,
        Err(Error::Forbidden)
    );
    assert_eq!(alternate.0.load(Ordering::SeqCst), 0);
    assert_reserved(&f, 0).await;
    f.cleanup().await;
}

#[tokio::test]
async fn delegated_send_rechecks_other_plan_intent_created_after_delegation() {
    let (f, vault, claim, reference) = setup(false).await;
    f.worker
        .finish(&claim, Ok(finished_evidence(&claim, vec![])))
        .await
        .unwrap();
    f.enqueue("later_key", one(&[&claim.snapshot.binding.line_id]))
        .await;
    let later = f.worker.claim().await.unwrap().unwrap();
    let (jobs, _) = f
        .worker
        .delegate_background_trial(
            &later,
            reference,
            endpoint(&later, reference),
            Utc::now() + chrono::Duration::minutes(5),
            false,
        )
        .await
        .unwrap();
    // 合成数据库中的迟到意图，已有旧轮记录但无匹配样本；不进行网络请求。
    sqlx::query("INSERT INTO quality_requests(job_id,round,sample_key,fence,reserved_tokens,reserved_cost) VALUES($1,$2,'Availability-1',$3,4096,1)")
        .bind(&claim.id).bind(claim.round as i32).bind(claim.fence).execute(&f.pool).await.unwrap();
    let trial = jobs.background_trial(&later, &vault);
    assert!(
        trial
            .reserve_sample(&later.snapshot.binding, "Availability-1")
            .await
            .is_err()
    );
    let (status, reason): (String, String) =
        sqlx::query_as("SELECT status,reason FROM quality_jobs WHERE id=$1")
            .bind(&later.id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(
        (status.as_str(), reason.as_str()),
        ("blocked", "prior_unknown")
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM quality_requests WHERE job_id=$1")
        .bind(&later.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let reserved: i64 =
        sqlx::query_scalar("SELECT requests_reserved FROM quality_jobs WHERE id=$1")
            .bind(&later.id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(reserved, 0);
    f.cleanup().await;
}

#[tokio::test]
async fn fixture_line_keys_do_not_contend_with_the_same_line_in_another_schema() {
    let f = Fixture::new().await;
    let old_line = "delegated";
    let unique_line = fixture_line(&f, old_line);
    assert_ne!(old_line, unique_line);
    let _snapshot = f.line(&unique_line).await;
    f.enqueue("unique_fixture_line", one(&[&unique_line])).await;

    // 模拟另一个 schema 的并行用例持有原先固定线路名的数据库级 advisory lock。
    // 如果当前 fixture 也使用 delegated，claim 必然拿不到该线路；schema namespace
    // 不作用于 pg_advisory_xact_lock(hashtextextended(line_id,...))。
    let mut blocker = f.root.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,17017))")
        .bind(old_line)
        .execute(&mut *blocker)
        .await
        .unwrap();

    let claim = f.worker.claim().await.unwrap().unwrap();
    assert_eq!(claim.snapshot.binding.line_id, unique_line);
    assert_eq!(claim.key, "unique_fixture_line");
    blocker.rollback().await.unwrap();
    f.cleanup().await;
}

#[path = "persistent.rs"]
mod persistent;
