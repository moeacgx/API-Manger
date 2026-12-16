#![cfg(feature = "postgres-integration")]
use api_manger_catalog::{Catalog, Classification, CreateSite, CreateTag, domain::QuoteInput};
use api_manger_intake::{
    Error, Intake,
    application::{Claim, ClaimKind, Queue, run_worker},
    domain::*,
    executions::EnqueueRequest,
    postgres::{Pagination, UpdateRule},
};
use api_manger_runtime::DatabaseConfig;
use chrono::{Duration, Utc};
use rust_decimal::Decimal;
use std::collections::BTreeSet;

fn quote(value: Decimal) -> QuoteInput {
    QuoteInput {
        nominal_multiplier: Some(value),
        already_effective: true,
        currency: Some("CNY".into()),
        billing_unit: Some("token_reference".into()),
        checked_at: Some(Utc::now()),
        valid_until: Some(Utc::now() + Duration::days(1)),
        ..Default::default()
    }
}
async fn finish_execution(intake: &Intake, id: &str) {
    while matches!(
        intake.execution(id).await.unwrap().status.as_str(),
        "queued" | "running"
    ) {
        let claim = intake.claim(ClaimKind::Execution).await.unwrap().unwrap();
        assert_eq!(claim.kind, ClaimKind::Execution);
        while !intake.step(&claim).await.unwrap() {}
    }
}
#[tokio::test]
async fn bounded_pages_batches_retries_scope_and_concurrent_catalog_writes() {
    let pool = DatabaseConfig::from_env().expect("仅 CI 隔离数据库").pool();
    let catalog = Catalog::new(pool.clone());
    let intake = Intake::new(pool.clone());
    let key = format!("bounded{}", Utc::now().timestamp_nanos_opt().unwrap());
    let tag = catalog
        .create_tag(CreateTag {
            key: key.clone(),
            name: key.clone(),
            category_key: "codex".into(),
            description: String::new(),
            match_prompt: String::new(),
            exclude_prompt: String::new(),
        })
        .await
        .unwrap();
    let site = catalog
        .create_site(CreateSite {
            name: "跨批模拟夹具".into(),
            entry_url: format!("https://{key}.example.test"),
        })
        .await
        .unwrap();
    catalog.fixture_connect(&site.id).await.unwrap();
    catalog
        .set_authorization(&site.id, "authorized")
        .await
        .unwrap();
    let mut lines = Vec::new();
    let mut groups = Vec::new();
    for g in 0..2 {
        let group = catalog
            .insert_group(&site.id, &g.to_string(), "跨页组", "模拟", true)
            .await
            .unwrap();
        catalog
            .classify(
                &group,
                1,
                Classification {
                    category_key: Some("codex".into()),
                    tag_keys: vec![tag.key.clone()],
                },
            )
            .await
            .unwrap();
        for i in 0..65 {
            let model = if i == 0 {
                "simulation/pass".into()
            } else {
                format!("simulation/unmapped-{i}")
            };
            let line = catalog
                .insert_line(&group, &model, "模拟线路", true)
                .await
                .unwrap();
            catalog
                .add_quote(&line, 1, quote(Decimal::new(2, 1)))
                .await
                .unwrap();
            lines.push((group.clone(), line, model));
        }
        groups.push(group);
    }
    let expired = catalog
        .insert_line(&groups[0], "simulation/expired", "边界报价过期", true)
        .await
        .unwrap();
    let expiry = Utc::now();
    catalog
        .add_quote(
            &expired,
            1,
            QuoteInput {
                nominal_multiplier: Some(Decimal::new(2, 1)),
                already_effective: true,
                currency: Some("CNY".into()),
                billing_unit: Some("token_reference".into()),
                checked_at: Some(expiry - Duration::seconds(1)),
                valid_until: Some(expiry - Duration::nanoseconds(1)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut rule = intake
        .create(RuleSpec {
            name: "完整范围".into(),
            enabled: false,
            tag_keys: vec![tag.key.clone()],
            match_mode: MatchMode::Any,
            allow_suggested_tags: false,
            min_multiplier: None,
            max_multiplier: Some(Decimal::new(25, 2)),
            plan: Plan {
                key: key.clone(),
                version: 1,
                executor: "deterministic_simulation".into(),
                rounds: 2,
                checks: vec![Check::Availability],
            },
            target: Target {
                instance_id: "bounded".into(),
                group_id: key.clone(),
            },
        })
        .await
        .unwrap();
    rule.spec.enabled = true;
    rule = intake
        .update(
            &rule.id,
            UpdateRule {
                expected_version: 1,
                rule: rule.spec.clone(),
            },
        )
        .await
        .unwrap();
    let first = intake
        .preview(
            &rule.id,
            &Pagination {
                page: Some(1),
                limit: Some(17),
            },
        )
        .await
        .unwrap();
    assert_eq!(first.eligible_models, 130);
    assert_eq!(first.matched_groups, 2);
    assert_eq!(first.items.len(), 17);
    assert_eq!(first.blocked_models, first.total - 130);
    let total = first.total;
    let mut seen = BTreeSet::new();
    let mut ordered = Vec::new();
    for page in 1..=(total as u32 / 17 + 2) {
        let response = intake
            .preview(
                &rule.id,
                &Pagination {
                    page: Some(page),
                    limit: Some(17),
                },
            )
            .await
            .unwrap();
        assert_eq!(response.total, total);
        assert_eq!(response.eligible_models, 130);
        assert!(response.items.len() <= 17);
        for item in response.items {
            assert!(seen.insert(item.candidate.line_id.clone()));
            ordered.push((item.candidate.group_id, item.candidate.line_id));
        }
    }
    assert_eq!(seen.len(), total as usize);
    let mut sorted = ordered.clone();
    sorted.sort();
    assert_eq!(ordered, sorted);
    assert!(matches!(
        intake
            .preview(
                &rule.id,
                &Pagination {
                    page: Some(1),
                    limit: Some(101)
                }
            )
            .await,
        Err(Error::Invalid)
    ));
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM intake_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    intake
        .preview(&rule.id, &Pagination::default())
        .await
        .unwrap();
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM intake_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(before, after);

    let request = || EnqueueRequest {
        expected_version: rule.version,
        request_key: Some(format!("{key}-request")),
    };
    let (a, b) = tokio::join!(
        intake.enqueue(&rule.id, request()),
        intake.enqueue(&rule.id, request())
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.execution.id, b.execution.id);
    assert_ne!(a.replayed, b.replayed);
    assert_eq!(a.execution.total, total);
    assert_eq!(a.execution.processed, 0);
    let model_job = intake
        .manual(api_manger_intake::postgres::Manual {
            line_ids: vec![lines[0].1.clone()],
            max_multiplier: Decimal::new(25, 2),
            plan: Plan {
                key: format!("{key}_manual"),
                version: 1,
                executor: "deterministic_simulation".into(),
                rounds: 2,
                checks: vec![Check::Availability],
            },
        })
        .await
        .unwrap()
        .items
        .remove(0)
        .job;
    assert_eq!(model_job.status, Status::Queued);
    // 创建执行后新增线路不属于旧执行的完整快照，即使它落在尚未遍历的键范围内。
    let late = catalog
        .insert_line(&groups[0], "simulation/late", "后续线路", true)
        .await
        .unwrap();
    catalog
        .add_quote(&late, 1, quote(Decimal::new(2, 1)))
        .await
        .unwrap();
    let (first_claim, competing) = tokio::join!(
        intake.claim(ClaimKind::Execution),
        intake.claim(ClaimKind::Execution)
    );
    let mut claims = [first_claim.unwrap(), competing.unwrap()];
    let execution_slot = claims
        .iter_mut()
        .find(|claim| {
            claim
                .as_ref()
                .is_some_and(|claim| claim.kind == ClaimKind::Execution)
        })
        .unwrap();
    let claim = execution_slot.take().unwrap();
    let queued_job_claim = claims.into_iter().flatten().next().unwrap();
    assert_eq!(queued_job_claim.kind, ClaimKind::Job);
    intake.release(&queued_job_claim).await.unwrap();
    assert!(!intake.step(&claim).await.unwrap());
    let progress = intake.execution(&a.execution.id).await.unwrap();
    assert_eq!(progress.processed, 25);
    let fair_queue = FairQueue {
        intake: &intake,
        stopped: std::sync::atomic::AtomicBool::new(false),
        model_job_id: model_job.id.clone(),
    };
    intake.release(&claim).await.unwrap();
    let shutdown = async {
        while !fair_queue.stopped.load(std::sync::atomic::Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        run_worker(&fair_queue, shutdown),
    )
    .await
    .unwrap();
    assert_eq!(
        intake.job(&model_job.id).await.unwrap().completed_rounds,
        1,
        "队列同时有规则执行和模型 Job 时，Worker 必须在又一批规则线路前推进模型 Job"
    );
    assert_eq!(
        intake.execution(&a.execution.id).await.unwrap().processed,
        50
    );
    let processed = intake
        .execution_items(
            &a.execution.id,
            &Pagination {
                page: Some(1),
                limit: Some(100),
            },
        )
        .await
        .unwrap();
    let processed_ids: BTreeSet<_> = processed.items.into_iter().map(|i| i.line_id).collect();
    let changed = lines
        .iter()
        .find(|(_, line, _)| !processed_ids.contains(line))
        .unwrap()
        .1
        .clone();
    catalog
        .add_quote(&changed, 2, quote(Decimal::ONE))
        .await
        .unwrap();
    // Worker 已释放旧令牌；重复释放必须报告冲突，不能伪称仍持有租约。
    assert_eq!(intake.release(&claim).await.unwrap_err(), Error::Conflict);
    assert_eq!(intake.step(&claim).await.unwrap_err(), Error::Conflict);
    let recovered = intake.claim(ClaimKind::Execution).await.unwrap().unwrap();
    assert_eq!(recovered.job_id, claim.job_id);
    assert_eq!(
        intake.execution(&a.execution.id).await.unwrap().processed,
        50
    );
    sqlx::query("UPDATE intake_executions SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1").bind(&claim.job_id).execute(&pool).await.unwrap();
    let replacement = intake.claim(ClaimKind::Execution).await.unwrap().unwrap();
    assert_ne!(recovered.token, replacement.token);
    assert_eq!(intake.step(&recovered).await.unwrap_err(), Error::Conflict);
    assert_eq!(
        intake.release(&recovered).await.unwrap_err(),
        Error::Conflict
    );
    while !intake.step(&replacement).await.unwrap() {}
    let done = intake.execution(&a.execution.id).await.unwrap();
    assert_eq!(done.status, "completed");
    assert_eq!(done.processed, total);
    assert_eq!(done.created, 129);
    assert_eq!(done.created + done.reused + done.excluded, done.total);
    let mut results = Vec::new();
    for page in 1..=(total as u32 / 23 + 1) {
        results.extend(
            intake
                .execution_items(
                    &a.execution.id,
                    &Pagination {
                        page: Some(page),
                        limit: Some(23),
                    },
                )
                .await
                .unwrap()
                .items,
        );
    }
    assert_eq!(results.len(), total as usize);
    assert!(results.iter().all(|i| i.line_id != late));
    assert!(
        results
            .iter()
            .find(|i| i.line_id == changed)
            .unwrap()
            .reasons
            .contains(&"multiplier_exceeded".into())
    );
    let expired_result = results.iter().find(|i| i.line_id == expired).unwrap();
    assert_eq!(expired_result.outcome, "excluded");
    assert!(expired_result.reasons.contains(&"quote_stale".into()));
    assert!(expired_result.job_id.is_none());
    let leaked_expired_jobs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM intake_jobs WHERE line_id=$1")
            .bind(&expired)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(leaked_expired_jobs, 0);
    let pass = lines
        .iter()
        .find(|(_, line, model)| model == "simulation/pass" && *line != changed)
        .unwrap()
        .1
        .clone();
    let pass_job = results
        .iter()
        .find(|i| i.line_id == pass)
        .unwrap()
        .job_id
        .clone()
        .unwrap();
    while let Some(claim) = intake.claim(ClaimKind::Job).await.unwrap() {
        while !intake.step(&claim).await.unwrap() {}
    }
    assert_eq!(
        intake.job(&pass_job).await.unwrap().status,
        Status::PassedPendingConfirmation
    );

    // 仅锁当前线路。无关报价和授权写入可以并行；同一线路的写入等复核事务结束。
    let mut locked = pool.begin().await.unwrap();
    Catalog::lock_intake_line(&mut locked, &pass).await.unwrap();
    let unrelated = lines
        .iter()
        .find(|(_, line, _)| *line != pass && *line != changed)
        .unwrap()
        .1
        .clone();
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        catalog.add_quote(&unrelated, 2, quote(Decimal::new(21, 2))),
    )
    .await
    .unwrap()
    .unwrap();
    let other_site = catalog
        .create_site(CreateSite {
            name: "独立写入站点".into(),
            entry_url: format!("https://{key}-writer.example.test"),
        })
        .await
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        catalog.set_authorization(&other_site.id, "authorized"),
    )
    .await
    .unwrap()
    .unwrap();
    let writer = catalog.add_quote(&pass, 2, quote(Decimal::new(21, 2)));
    tokio::pin!(writer);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut writer)
            .await
            .is_err()
    );
    locked.commit().await.unwrap();
    writer.await.unwrap();
    // 相同键明确为历史回执；新请求必须重新评估，不能把旧达标终态当成本次成功。
    let replay = intake.enqueue(&rule.id, request()).await.unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.execution.id, a.execution.id);
    let fresh = intake
        .enqueue(
            &rule.id,
            EnqueueRequest {
                expected_version: rule.version,
                request_key: None,
            },
        )
        .await
        .unwrap();
    finish_execution(&intake, &fresh.execution.id).await;
    let mut outcomes = Vec::new();
    for page in 1..=(fresh.execution.total as u32 / 100 + 1) {
        outcomes.extend(
            intake
                .execution_items(
                    &fresh.execution.id,
                    &Pagination {
                        page: Some(page),
                        limit: Some(100),
                    },
                )
                .await
                .unwrap()
                .items,
        );
    }
    let stale = outcomes.iter().find(|i| i.line_id == pass).unwrap();
    assert_eq!(stale.outcome, "excluded");
    assert!(stale.reasons.contains(&"quote_changed".into()));
    assert!(stale.job_id.is_none());
    assert_eq!(
        intake.job(&pass_job).await.unwrap().status,
        Status::PassedPendingConfirmation
    );
    assert!(outcomes.iter().any(|i| i.line_id == late));
    // 跨批改版中止执行，进度保留且不宣称扫描完成。
    let interrupted = intake
        .enqueue(
            &rule.id,
            EnqueueRequest {
                expected_version: rule.version,
                request_key: None,
            },
        )
        .await
        .unwrap();
    let claim = intake.claim(ClaimKind::Execution).await.unwrap().unwrap();
    assert_eq!(claim.kind, ClaimKind::Execution);
    assert!(!intake.step(&claim).await.unwrap());
    rule.spec.name = "改版阻断".into();
    intake
        .update(
            &rule.id,
            UpdateRule {
                expected_version: rule.version,
                rule: rule.spec.clone(),
            },
        )
        .await
        .unwrap();
    assert!(intake.step(&claim).await.unwrap());
    let stopped = intake.execution(&interrupted.execution.id).await.unwrap();
    assert_eq!(stopped.status, "blocked");
    assert!(stopped.processed < stopped.total);
    assert!(stopped.reasons.contains(&"rule_version_changed".into()));
    while let Some(claim) = intake.claim(ClaimKind::Job).await.unwrap() {
        while !intake.step(&claim).await.unwrap() {}
    }
    api_manger_runtime::close_pool(&pool).await.unwrap();
}

struct FairQueue<'a> {
    intake: &'a Intake,
    stopped: std::sync::atomic::AtomicBool,
    model_job_id: String,
}
impl Queue for FairQueue<'_> {
    async fn claim(&self, prefer: ClaimKind) -> Result<Option<Claim>, Error> {
        self.intake.claim(prefer).await
    }
    async fn step(&self, claim: &Claim) -> Result<bool, Error> {
        let done = self.intake.step(claim).await?;
        if claim.kind == ClaimKind::Job && claim.job_id == self.model_job_id {
            self.stopped
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(done)
    }
    async fn release(&self, claim: &Claim) -> Result<(), Error> {
        self.intake.release(claim).await
    }
}
