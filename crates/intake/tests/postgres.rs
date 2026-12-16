#![cfg(feature = "postgres-integration")]
use api_manger_catalog::{Catalog, Classification, CreateSite, CreateTag, domain::QuoteInput};
use api_manger_intake::{
    Error, Intake,
    application::Queue,
    domain::*,
    postgres::{JobSearch, Manual, UpdateRule},
};
use api_manger_runtime::DatabaseConfig;
use chrono::{Duration, Utc};
use rust_decimal::Decimal;

fn quote(multiplier: Decimal) -> QuoteInput {
    let now = Utc::now();
    QuoteInput {
        nominal_multiplier: Some(multiplier),
        already_effective: true,
        currency: Some("CNY".into()),
        billing_unit: Some("token_reference".into()),
        checked_at: Some(now),
        valid_until: Some(now + Duration::days(1)),
        ..Default::default()
    }
}
fn spec(tag: &str) -> RuleSpec {
    RuleSpec {
        name: "隔离入库规则".into(),
        enabled: false,
        tag_keys: vec![tag.into()],
        match_mode: MatchMode::Any,
        allow_suggested_tags: false,
        min_multiplier: None,
        max_multiplier: Some(Decimal::new(25, 2)),
        plan: Plan {
            key: tag.into(),
            version: 1,
            executor: "deterministic_simulation".into(),
            rounds: 3,
            checks: vec![Check::Availability, Check::TextAuthenticity],
        },
        target: Target {
            instance_id: "fixture-instance".into(),
            group_id: "fixture-target".into(),
        },
    }
}
async fn drain(intake: &Intake) {
    while let Some(claim) = intake
        .claim(api_manger_intake::application::ClaimKind::Job)
        .await
        .unwrap()
    {
        while !intake.step(&claim).await.unwrap() {}
    }
}

#[tokio::test]
async fn isolated_postgres_full_intake_contract() {
    // 仅由 CI 创建的隔离数据库承载；缺配置明确失败，绝不自动连本机库。
    let pool = DatabaseConfig::from_env()
        .expect("必须由 CI 提供隔离 PostgreSQL")
        .pool();
    let catalog = Catalog::new(pool.clone());
    let intake = Intake::new(pool.clone());
    let tag = format!("intake{}", Utc::now().timestamp_nanos_opt().unwrap());
    let tag2 = format!("{tag}_q");
    for key in [&tag, &tag2] {
        catalog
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
    }
    let site = catalog
        .create_site(CreateSite {
            name: "隔离模拟站点".into(),
            entry_url: format!("https://{tag}.example.test"),
        })
        .await
        .unwrap();
    catalog.fixture_connect(&site.id).await.unwrap();
    catalog.fixture_authorize(&site.id).await.unwrap();
    let g1 = catalog
        .insert_group(&site.id, "g1", "双模型组", "模拟", true)
        .await
        .unwrap();
    let g2 = catalog
        .insert_group(&site.id, "g2", "另一个组", "模拟", true)
        .await
        .unwrap();
    for (g, tags) in [
        (&g1, vec![tag.clone(), tag2.clone()]),
        (&g2, vec![tag.clone()]),
    ] {
        catalog
            .classify(
                g,
                1,
                Classification {
                    category_key: Some("codex".into()),
                    tag_keys: tags,
                },
            )
            .await
            .unwrap();
    }
    let pass = catalog
        .insert_line(&g1, "simulation/pass", "模拟通过", true)
        .await
        .unwrap();
    let fail = catalog
        .insert_line(&g1, "simulation/fail", "模拟失败", true)
        .await
        .unwrap();
    let other = catalog
        .insert_line(&g2, "simulation/pass", "另一组通过", true)
        .await
        .unwrap();
    for line in [&pass, &fail, &other] {
        catalog
            .add_quote(line, 1, quote(Decimal::new(2, 1)))
            .await
            .unwrap();
    }
    let mut rule = intake.create(spec(&tag)).await.unwrap();
    assert!(!rule.spec.enabled);
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM intake_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    let preview = preview_all(&intake, &rule.id).await.unwrap();
    assert_eq!(preview.matched_groups, 2);
    assert_eq!(preview.eligible_models, 0);
    assert!(
        preview
            .items
            .iter()
            .filter(|i| i.matched)
            .all(|i| i.reasons.contains(&"rule_disabled".into()))
    );
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM intake_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(before, after);
    assert!(
        enqueue_complete(&intake, &rule.id, rule.version)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    rule.spec.enabled = true;
    rule = intake
        .update(
            &rule.id,
            UpdateRule {
                expected_version: rule.version,
                rule: rule.spec.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        intake
            .update(
                &rule.id,
                UpdateRule {
                    expected_version: 1,
                    rule: rule.spec.clone()
                }
            )
            .await
            .unwrap_err(),
        Error::Conflict
    );
    let mut invalid = rule.spec.clone();
    invalid.plan.rounds = 2;
    assert_eq!(
        intake
            .update(
                &rule.id,
                UpdateRule {
                    expected_version: rule.version,
                    rule: invalid
                }
            )
            .await
            .unwrap_err(),
        Error::Conflict
    );
    rule.spec.tag_keys.push(tag2.clone());
    rule.spec.match_mode = MatchMode::All;
    rule = intake
        .update(
            &rule.id,
            UpdateRule {
                expected_version: rule.version,
                rule: rule.spec.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        preview_all(&intake, &rule.id)
            .await
            .unwrap()
            .eligible_models,
        2
    );
    catalog
        .suggest(&g2, &tag2, "match", 90, "公开描述", "明确证据")
        .await
        .unwrap();
    assert_eq!(
        preview_all(&intake, &rule.id)
            .await
            .unwrap()
            .eligible_models,
        2
    );
    // 无政策版本的旧建议仅保留历史，显式允许建议试测也不能恢复其资格。
    rule.spec.allow_suggested_tags = true;
    rule = intake
        .update(
            &rule.id,
            UpdateRule {
                expected_version: rule.version,
                rule: rule.spec.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        preview_all(&intake, &rule.id)
            .await
            .unwrap()
            .eligible_models,
        2
    );
    catalog
        .suggest(&g2, &tag2, "no_match", 90, "新描述否定", "新证据")
        .await
        .unwrap();
    assert_eq!(
        preview_all(&intake, &rule.id)
            .await
            .unwrap()
            .eligible_models,
        2
    );
    rule.spec.match_mode = MatchMode::Any;
    rule = intake
        .update(
            &rule.id,
            UpdateRule {
                expected_version: rule.version,
                rule: rule.spec.clone(),
            },
        )
        .await
        .unwrap();
    // 独立规则改版不触及主规则的版本。
    let mut unrelated = intake.create(spec(&tag2)).await.unwrap();
    unrelated.spec.name = "仅改另一条规则".into();
    intake
        .update(
            &unrelated.id,
            UpdateRule {
                expected_version: unrelated.version,
                rule: unrelated.spec,
            },
        )
        .await
        .unwrap();
    assert_eq!(intake.rule(&rule.id).await.unwrap().version, rule.version);
    let left = enqueue_complete(&intake, &rule.id, rule.version).await;
    let right = enqueue_complete(&intake, &rule.id, rule.version).await;
    let left = left.unwrap();
    let right = right.unwrap();
    assert_eq!(left.items.len(), 3);
    assert_eq!(right.items.len(), 3);
    assert_eq!(
        left.items.iter().filter(|i| i.created).count()
            + right.items.iter().filter(|i| i.created).count(),
        3
    );
    let pass_id = left
        .items
        .iter()
        .find(|i| i.job.candidate.line_id == pass)
        .unwrap()
        .job
        .id
        .clone();
    let fail_id = left
        .items
        .iter()
        .find(|i| i.job.candidate.line_id == fail)
        .unwrap()
        .job
        .id
        .clone();
    // 并发领取互不重叠；释放后恢复同一任务已完成轮次。
    let (a, b) = tokio::join!(
        intake.claim(api_manger_intake::application::ClaimKind::Job),
        intake.claim(api_manger_intake::application::ClaimKind::Job)
    );
    let a = a.unwrap().unwrap();
    let b = b.unwrap().unwrap();
    assert_ne!(a.job_id, b.job_id);
    assert!(!intake.step(&a).await.unwrap());
    assert_eq!(intake.job(&a.job_id).await.unwrap().completed_rounds, 1);
    intake.release(&a).await.unwrap();
    assert_eq!(intake.step(&a).await.unwrap_err(), Error::Conflict);
    intake.release(&b).await.unwrap();
    let recovered = intake
        .claim(api_manger_intake::application::ClaimKind::Job)
        .await
        .unwrap()
        .unwrap();
    // 模拟崩溃后过期：只改隔离夹具租约，验证旧令牌不能提交。
    sqlx::query("UPDATE intake_jobs SET lease_until=now()-interval '1 second' WHERE id=$1")
        .bind(&recovered.job_id)
        .execute(&pool)
        .await
        .unwrap();
    let replacement = intake
        .claim(api_manger_intake::application::ClaimKind::Job)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replacement.job_id, recovered.job_id);
    assert_ne!(replacement.token, recovered.token);
    assert_eq!(intake.step(&recovered).await.unwrap_err(), Error::Conflict);
    assert_eq!(
        intake.release(&recovered).await.unwrap_err(),
        Error::Conflict
    );
    intake.release(&replacement).await.unwrap();
    drain(&intake).await;
    let passed = intake.job(&pass_id).await.unwrap();
    let failed = intake.job(&fail_id).await.unwrap();
    assert_eq!(passed.status, Status::PassedPendingConfirmation);
    assert_eq!(passed.completed_rounds, 3);
    assert_eq!(passed.evidence.len(), 6);
    assert_eq!(failed.status, Status::Failed);
    assert_eq!(failed.completed_rounds, 2);
    assert_eq!(failed.evidence.len(), 4);
    assert!(failed.evidence.iter().all(|e| e.simulated));
    assert!(
        failed
            .reasons
            .contains(&"simulation_expected_failure".into())
    );
    assert_eq!(
        intake
            .jobs(&JobSearch {
                rule_id: Some(rule.id.clone()),
                status: Some(Status::Failed),
                ..Default::default()
            })
            .await
            .unwrap()
            .total,
        1
    );

    // 在真实数据库中关闭循环并恢复，保留已经提交的轮次和证据。
    let mut recovery_plan = rule.spec.plan.clone();
    recovery_plan.version = 10;
    let recovery_job = intake
        .manual(Manual {
            line_ids: vec![pass.clone()],
            max_multiplier: Decimal::new(25, 2),
            plan: recovery_plan,
        })
        .await
        .unwrap()
        .items
        .remove(0)
        .job;
    let recovery_queue = StopAfterRound {
        intake: &intake,
        stopped: std::sync::atomic::AtomicBool::new(false),
    };
    let shutdown = async {
        while !recovery_queue
            .stopped
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        api_manger_intake::application::run_worker(&recovery_queue, shutdown),
    )
    .await
    .unwrap();
    let resumed = intake.job(&recovery_job.id).await.unwrap();
    assert_eq!(resumed.status, Status::Queued);
    assert_eq!(resumed.completed_rounds, 1);
    assert_eq!(resumed.evidence.len(), 2);
    drain(&intake).await;
    let resumed = intake.job(&recovery_job.id).await.unwrap();
    assert_eq!(resumed.status, Status::PassedPendingConfirmation);
    assert_eq!(resumed.evidence.len(), 6);

    // 已排队规则改版，任务保持原快照并被阻止。
    rule.spec.name = "下一版".into();
    rule = intake
        .update(
            &rule.id,
            UpdateRule {
                expected_version: rule.version,
                rule: rule.spec.clone(),
            },
        )
        .await
        .unwrap();
    let queued = enqueue_complete(&intake, &rule.id, rule.version)
        .await
        .unwrap();
    rule.spec.name = "排队后再改".into();
    rule = intake
        .update(
            &rule.id,
            UpdateRule {
                expected_version: rule.version,
                rule: rule.spec.clone(),
            },
        )
        .await
        .unwrap();
    drain(&intake).await;
    for item in queued.items {
        let j = intake.job(&item.job.id).await.unwrap();
        assert_eq!(j.status, Status::Blocked);
        assert!(j.reasons.contains(&"rule_version_changed".into()));
    }

    // 新目标规则必须对所有候选产生冲突；暂停后解除。
    let mut conflicting = spec(&tag);
    conflicting.target.group_id = "other-target".into();
    let mut conflict = intake.create(conflicting).await.unwrap();
    conflict.spec.enabled = true;
    conflict = intake
        .update(
            &conflict.id,
            UpdateRule {
                expected_version: conflict.version,
                rule: conflict.spec.clone(),
            },
        )
        .await
        .unwrap();
    let preview = preview_all(&intake, &rule.id).await.unwrap();
    assert_eq!(preview.eligible_models, 0);
    assert!(
        preview
            .items
            .iter()
            .filter(|i| i.matched)
            .all(|i| i.conflicts.contains(&conflict.id))
    );
    assert!(
        enqueue_complete(&intake, &rule.id, rule.version)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    intake.delete(&conflict.id, conflict.version).await.unwrap();
    assert_eq!(
        intake.rule(&conflict.id).await.unwrap_err(),
        Error::NotFound
    );

    // 手动入口使用目录资格，重复线路和重复请求不重复任务。
    let mut plan = rule.spec.plan.clone();
    plan.version = 2;
    let manual = || Manual {
        line_ids: vec![pass.clone(), pass.clone()],
        max_multiplier: Decimal::new(25, 2),
        plan: plan.clone(),
    };
    let m = intake.manual(manual()).await.unwrap();
    assert_eq!(m.items.len(), 1);
    assert!(!intake.manual(manual()).await.unwrap().items[0].created);
    catalog
        .add_quote(&pass, 2, quote(Decimal::new(21, 2)))
        .await
        .unwrap();
    drain(&intake).await;
    let j = intake.job(&m.items[0].job.id).await.unwrap();
    assert_eq!(j.status, Status::Blocked);
    assert!(j.reasons.contains(&"quote_changed".into()));
    plan.version = 3;
    let m = intake
        .manual(Manual {
            line_ids: vec![pass.clone()],
            max_multiplier: Decimal::new(25, 2),
            plan: plan.clone(),
        })
        .await
        .unwrap();
    catalog
        .set_authorization(&site.id, "expired")
        .await
        .unwrap();
    drain(&intake).await;
    assert!(
        intake
            .job(&m.items[0].job.id)
            .await
            .unwrap()
            .reasons
            .contains(&"site_unauthorized".into())
    );
    assert!(
        intake
            .manual(Manual {
                line_ids: vec![pass.clone()],
                max_multiplier: Decimal::new(25, 2),
                plan: plan.clone()
            })
            .await
            .unwrap()
            .items
            .is_empty()
    );
    catalog.fixture_authorize(&site.id).await.unwrap();
    // 价格未知、过期、超限与未上架由目录同一入口解释。
    let unknown = catalog
        .insert_line(&g1, "simulation/unknown", "报价未知", true)
        .await
        .unwrap();
    let denied = intake
        .manual(Manual {
            line_ids: vec![unknown],
            max_multiplier: Decimal::new(25, 2),
            plan: plan.clone(),
        })
        .await
        .unwrap();
    assert!(
        denied.excluded[0]
            .reasons
            .contains(&"quote_unverified".into())
    );
    let mut stale = quote(Decimal::ONE);
    stale.checked_at = Some(Utc::now() - Duration::days(2));
    stale.valid_until = Some(Utc::now() - Duration::days(1));
    catalog.add_quote(&other, 2, stale).await.unwrap();
    assert!(
        preview_all(&intake, &rule.id)
            .await
            .unwrap()
            .items
            .iter()
            .find(|i| i.candidate.line_id == other)
            .unwrap()
            .reasons
            .contains(&"quote_stale".into())
    );
    catalog
        .add_quote(&other, 3, quote(Decimal::ONE))
        .await
        .unwrap();
    assert!(
        preview_all(&intake, &rule.id)
            .await
            .unwrap()
            .items
            .iter()
            .find(|i| i.candidate.line_id == other)
            .unwrap()
            .reasons
            .contains(&"multiplier_exceeded".into())
    );
    catalog.set_line_state(&pass, 2, true, false).await.unwrap();
    let d = catalog
        .eligibility(&pass, Some(Decimal::new(25, 2)))
        .await
        .unwrap();
    assert!(d.reasons.contains(&"line_unlisted"));
    let d = intake
        .manual(Manual {
            line_ids: vec![pass.clone()],
            max_multiplier: Decimal::new(25, 2),
            plan: plan.clone(),
        })
        .await
        .unwrap();
    assert!(d.excluded[0].reasons.contains(&"line_unlisted".into()));
    catalog.set_line_state(&pass, 2, true, true).await.unwrap();
    plan.version = 4;
    plan.checks = vec![Check::Image];
    let m = intake
        .manual(Manual {
            line_ids: vec![pass],
            max_multiplier: Decimal::new(25, 2),
            plan,
        })
        .await
        .unwrap();
    drain(&intake).await;
    let j = intake.job(&m.items[0].job.id).await.unwrap();
    assert_eq!(j.status, Status::NotApplicable);
    assert_eq!(j.evidence[0].reason, "simulation_image_not_supported");
    api_manger_runtime::close_pool(&pool).await.unwrap();
}

struct StopAfterRound<'a> {
    intake: &'a Intake,
    stopped: std::sync::atomic::AtomicBool,
}
impl Queue for StopAfterRound<'_> {
    async fn claim(
        &self,
        prefer: api_manger_intake::application::ClaimKind,
    ) -> Result<Option<api_manger_intake::application::Claim>, Error> {
        self.intake.claim(prefer).await
    }
    async fn step(&self, claim: &api_manger_intake::application::Claim) -> Result<bool, Error> {
        let done = self.intake.step(claim).await?;
        self.stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(done)
    }
    async fn release(&self, claim: &api_manger_intake::application::Claim) -> Result<(), Error> {
        self.intake.release(claim).await
    }
}

async fn enqueue_complete(
    intake: &Intake,
    id: &str,
    expected: i64,
) -> Result<api_manger_intake::postgres::EnqueueResult, Error> {
    use api_manger_intake::{
        application::ClaimKind,
        executions::EnqueueRequest,
        postgres::{EnqueueResult, Enqueued, Excluded, Pagination},
    };
    let receipt = intake
        .enqueue(
            id,
            EnqueueRequest {
                expected_version: expected,
                request_key: None,
            },
        )
        .await?;
    loop {
        let execution = intake.execution(&receipt.execution.id).await?;
        if matches!(execution.status.as_str(), "completed" | "blocked") {
            break;
        }
        let claim = intake.claim(ClaimKind::Execution).await?.unwrap();
        assert_eq!(claim.kind, ClaimKind::Execution);
        while !intake.step(&claim).await? {}
    }
    let mut result = EnqueueResult {
        items: vec![],
        excluded: vec![],
    };
    let mut page = 1;
    loop {
        let entries = intake
            .execution_items(
                &receipt.execution.id,
                &Pagination {
                    page: Some(page),
                    limit: Some(100),
                },
            )
            .await?;
        if entries.items.is_empty() {
            break;
        }
        for item in entries.items {
            if let Some(job_id) = item.job_id {
                result.items.push(Enqueued {
                    job: intake.job(&job_id).await?,
                    created: item.created,
                });
            } else {
                result.excluded.push(Excluded {
                    line_id: item.line_id,
                    reasons: item.reasons,
                    conflicts: item.conflicts,
                });
            }
        }
        page += 1;
    }
    Ok(result)
}

async fn preview_all(
    intake: &Intake,
    id: &str,
) -> Result<api_manger_intake::postgres::Preview, Error> {
    use api_manger_intake::postgres::Pagination;
    let mut result = intake
        .preview(
            id,
            &Pagination {
                page: Some(1),
                limit: Some(100),
            },
        )
        .await?;
    for page in 2..=(result.total as u32 / 100 + 1) {
        result.items.extend(
            intake
                .preview(
                    id,
                    &Pagination {
                        page: Some(page),
                        limit: Some(100),
                    },
                )
                .await?
                .items,
        );
    }
    Ok(result)
}
