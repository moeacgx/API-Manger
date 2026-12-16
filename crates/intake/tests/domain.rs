use api_manger_catalog::domain::{IntakeCandidate, QuoteInput};
use api_manger_intake::simulation::Simulation;
use api_manger_intake::{
    Error,
    application::{Claim, Queue, advance, run_worker},
    domain::*,
};
use chrono::{Duration, Utc};
use rust_decimal::Decimal;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn candidate() -> IntakeCandidate {
    let now = Utc::now();
    IntakeCandidate {
        line_id: "line".into(),
        site_id: "site".into(),
        site_name: "站点".into(),
        group_id: "group".into(),
        group_name: "分组".into(),
        model_key: "simulation/pass".into(),
        collected: true,
        review_required: false,
        authorization_state: "authorized".into(),
        group_listed: true,
        listed: true,
        site_version: 1,
        group_version: 1,
        line_version: 2,
        quote_id: Some("quote1".into()),
        quote: QuoteInput {
            nominal_multiplier: Some(Decimal::new(2, 1)),
            already_effective: true,
            currency: Some("CNY".into()),
            billing_unit: Some("token_reference".into()),
            checked_at: Some(now),
            valid_until: Some(now + Duration::days(1)),
            ..Default::default()
        },
        confirmed_tags: vec!["codex_plus".into()],
        suggested_tags: vec![],
        suggestion_evidence_ids: vec![],
    }
}
fn rule() -> Rule {
    Rule {
        id: "rule".into(),
        version: 1,
        deleted: false,
        spec: RuleSpec {
            name: "测试规则".into(),
            enabled: true,
            tag_keys: vec!["codex_plus".into()],
            match_mode: MatchMode::Any,
            allow_suggested_tags: false,
            min_multiplier: None,
            max_multiplier: Some(Decimal::new(25, 2)),
            plan: Plan {
                key: "simulation".into(),
                version: 1,
                executor: "deterministic_simulation".into(),
                rounds: 3,
                checks: vec![Check::Availability, Check::TextAuthenticity],
            },
            target: Target {
                instance_id: "instance".into(),
                group_id: "target".into(),
            },
        },
    }
}
fn job(rule: &Rule, candidate: IntakeCandidate) -> Job {
    Job {
        id: "job".into(),
        source: "rule".into(),
        rule_id: Some(rule.id.clone()),
        rule_version: Some(rule.version),
        rule_snapshot: Some(rule.clone()),
        candidate,
        max_multiplier: rule.spec.job_cap(),
        effective_multiplier: Some("0.2".into()),
        plan: rule.spec.plan.clone(),
        status: Status::Queued,
        reasons: vec![],
        conflicts: vec![],
        completed_rounds: 0,
        evidence: vec![],
        simulated: true,
        label: "模拟".into(),
        created_at: Utc::now(),
    }
}

#[test]
fn catalog_qualification_is_shared_and_explains_each_exclusion() {
    let base = candidate();
    let mut cases = Vec::new();
    let mut c = base.clone();
    c.collected = false;
    cases.push((c, "site_uncollected"));
    let mut c = base.clone();
    c.authorization_state = "expired".into();
    cases.push((c, "site_unauthorized"));
    let mut c = base.clone();
    c.group_listed = false;
    cases.push((c, "group_unlisted"));
    let mut c = base.clone();
    c.listed = false;
    cases.push((c, "line_unlisted"));
    let mut c = base.clone();
    c.quote.checked_at = None;
    cases.push((c, "quote_unverified"));
    let mut c = base.clone();
    c.quote.valid_until = Some(Utc::now() - Duration::seconds(1));
    cases.push((c, "quote_stale"));
    let mut c = base.clone();
    c.quote.currency = Some("USD".into());
    cases.push((c, "quote_incomparable"));
    let mut c = base.clone();
    c.quote.nominal_multiplier = Some(Decimal::ONE);
    cases.push((c, "multiplier_exceeded"));
    for (c, expected) in cases {
        let direct = c
            .eligibility(rule().spec.max_multiplier, Utc::now())
            .unwrap();
        let preview = preview_item(&rule(), &[], c, Utc::now()).unwrap();
        assert!(!direct.eligible);
        assert!(!preview.eligible);
        assert!(direct.reasons.contains(&expected));
        assert!(preview.reasons.contains(&expected.into()));
    }
}

#[test]
fn matching_all_groups_and_conflicts_ignore_display_filters() {
    let mut r = rule();
    r.spec.tag_keys.push("quality".into());
    let mut a = candidate();
    a.confirmed_tags.push("quality".into());
    let mut b = candidate();
    b.group_id = "other-group".into();
    assert!(
        preview_item(&r, &[], a.clone(), Utc::now())
            .unwrap()
            .matched
    );
    assert!(
        preview_item(&r, &[], b.clone(), Utc::now())
            .unwrap()
            .matched
    );
    r.spec.match_mode = MatchMode::All;
    assert!(
        preview_item(&r, &[], a.clone(), Utc::now())
            .unwrap()
            .matched
    );
    assert!(
        !preview_item(&r, &[], b.clone(), Utc::now())
            .unwrap()
            .matched
    );
    b.suggested_tags.push("quality".into());
    r.spec.allow_suggested_tags = true;
    assert!(
        preview_item(&r, &[], b.clone(), Utc::now())
            .unwrap()
            .suggested_only
    );
    let mut hidden = r.clone();
    hidden.id = "hidden-rule".into();
    hidden.spec.target.group_id = "different".into();
    let p = preview_item(&r, &[hidden], a, Utc::now()).unwrap();
    assert!(!p.eligible);
    assert_eq!(p.conflicts, vec!["hidden-rule"]);
    r.spec.enabled = false;
    assert!(
        preview_item(&r, &[], b, Utc::now())
            .unwrap()
            .reasons
            .contains(&"rule_disabled".into())
    );
}

#[test]
fn each_model_has_round_evidence_and_only_passed_pending_confirmation() {
    let r = rule();
    let pass = candidate();
    let mut fail = pass.clone();
    fail.model_key = "simulation/fail".into();
    fail.line_id = "line2".into();
    for (c, expected, rounds) in [
        (pass, Status::PassedPendingConfirmation, 3),
        (fail, Status::Failed, 2),
    ] {
        let mut j = job(&r, c.clone());
        while !j.status.terminal() {
            advance(&mut j, &c, std::slice::from_ref(&r), &Simulation).unwrap();
        }
        assert_eq!(j.status, expected);
        assert_eq!(j.completed_rounds, rounds);
        assert_eq!(j.evidence.len(), usize::from(rounds) * 2);
        assert!(
            j.evidence
                .iter()
                .all(|e| e.simulated && e.plan_version == 1)
        );
        if expected == Status::Failed {
            assert!(j.reasons.contains(&"simulation_expected_failure".into()));
        }
        // JSON 持久化必须完整还原，包含带展平字段的规则快照。
        let restored: Job = serde_json::from_value(serde_json::to_value(&j).unwrap()).unwrap();
        assert_eq!(restored.status, j.status);
    }
}

#[test]
fn no_applicable_check_and_partial_applicability_are_explicit() {
    for (model, checks, status) in [
        (
            "real-model",
            vec![Check::Availability],
            Status::NotApplicable,
        ),
        ("simulation/pass", vec![Check::Image], Status::NotApplicable),
        (
            "simulation/pass",
            vec![Check::Image, Check::Availability],
            Status::PassedPendingConfirmation,
        ),
    ] {
        let mut r = rule();
        r.spec.plan.rounds = 1;
        r.spec.plan.checks = checks;
        let mut c = candidate();
        c.model_key = model.into();
        let mut j = job(&r, c.clone());
        advance(&mut j, &c, &[r], &Simulation).unwrap();
        assert_eq!(j.status, status);
        assert!(j.evidence.iter().any(|e| e.status == Status::NotApplicable));
    }
}

#[test]
fn changes_before_final_round_block_promotion_and_preserve_evidence() {
    let r = rule();
    let c = candidate();
    let mut baseline = job(&r, c.clone());
    advance(&mut baseline, &c, std::slice::from_ref(&r), &Simulation).unwrap();
    let mut changes = Vec::new();
    let mut current = r.clone();
    current.version += 1;
    changes.push((c.clone(), vec![current], "rule_version_changed"));
    let mut current = r.clone();
    current.spec.enabled = false;
    changes.push((c.clone(), vec![current], "rule_disabled"));
    let mut current = r.clone();
    current.spec.plan.version += 1;
    changes.push((c.clone(), vec![current], "plan_changed"));
    let mut current = c.clone();
    current.quote_id = Some("new".into());
    changes.push((current, vec![r.clone()], "quote_changed"));
    let mut current = c.clone();
    current.authorization_state = "expired".into();
    changes.push((current, vec![r.clone()], "site_unauthorized"));
    let mut current = c.clone();
    current.confirmed_tags.clear();
    changes.push((current, vec![r.clone()], "tags_not_matched"));
    let mut conflict = r.clone();
    conflict.id = "conflict".into();
    conflict.spec.target.instance_id = "other".into();
    changes.push((c.clone(), vec![r.clone(), conflict], "target_conflict"));
    changes.push((c.clone(), vec![], "rule_deleted"));
    for (candidate, rules, reason) in changes {
        let mut j = baseline.clone();
        advance(&mut j, &candidate, &rules, &Simulation).unwrap();
        assert_eq!(j.status, Status::Blocked);
        assert!(j.reasons.contains(&reason.into()), "{reason}");
        assert_eq!(j.evidence.len(), 2);
        assert_eq!(j.completed_rounds, 1);
    }
    let mut unrelated = r.clone();
    unrelated.id = "unrelated".into();
    unrelated.version = 99;
    advance(&mut baseline, &c, &[r, unrelated], &Simulation).unwrap();
    assert_eq!(baseline.status, Status::Running);
}

#[test]
fn reject_real_executors_invalid_rounds_and_duplicate_checks() {
    let mut p = rule().spec.plan;
    p.executor = "real".into();
    assert_eq!(p.validate(), Err(Error::Invalid));
    p.executor = "deterministic_simulation".into();
    p.rounds = 0;
    assert_eq!(p.validate(), Err(Error::Invalid));
    p.rounds = 21;
    assert_eq!(p.validate(), Err(Error::Invalid));
    p.rounds = 1;
    p.checks.push(Check::Availability);
    assert_eq!(p.validate(), Err(Error::Invalid));
}

struct StalledQueue {
    claims: AtomicUsize,
    entered: AtomicBool,
    released: AtomicBool,
    stall_release: bool,
    release_entered: AtomicBool,
    token: std::sync::Mutex<String>,
}
impl Queue for StalledQueue {
    async fn claim(
        &self,
        _prefer: api_manger_intake::application::ClaimKind,
    ) -> Result<Option<Claim>, Error> {
        self.claims.fetch_add(1, Ordering::SeqCst);
        Ok(Some(Claim {
            kind: api_manger_intake::application::ClaimKind::Job,
            job_id: "job".into(),
            token: "token".into(),
        }))
    }
    async fn step(&self, _: &Claim) -> Result<bool, Error> {
        self.entered.store(true, Ordering::SeqCst);
        if self.stall_release {
            Ok(false)
        } else {
            std::future::pending().await
        }
    }
    async fn release(&self, claim: &Claim) -> Result<(), Error> {
        self.release_entered.store(true, Ordering::SeqCst);
        if self.stall_release {
            std::future::pending::<()>().await;
        }
        let mut token = self.token.lock().unwrap();
        if *token != claim.token {
            return Err(Error::Conflict);
        }
        token.clear();
        self.released.store(true, Ordering::SeqCst);
        Ok(())
    }
}
#[tokio::test]
async fn shutdown_interrupts_inflight_step_and_releases_claim() {
    let q = StalledQueue {
        claims: AtomicUsize::new(0),
        entered: AtomicBool::new(false),
        released: AtomicBool::new(false),
        stall_release: false,
        release_entered: AtomicBool::new(false),
        token: std::sync::Mutex::new("token".into()),
    };
    let stop = async {
        while !q.entered.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(1), run_worker(&q, stop))
        .await
        .unwrap();
    assert_eq!(q.claims.load(Ordering::SeqCst), 1);
    assert!(q.released.load(Ordering::SeqCst));
}

#[tokio::test]
async fn shutdown_interrupts_release_after_one_batch_and_preserves_successor() {
    let mut queue = StalledQueue {
        claims: AtomicUsize::new(0),
        entered: AtomicBool::new(false),
        released: AtomicBool::new(false),
        stall_release: true,
        release_entered: AtomicBool::new(false),
        token: std::sync::Mutex::new("token".into()),
    };
    let shutdown = async {
        while !queue.release_entered.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
        // 模拟租约到期后被后继领取；取消中的旧释放不得覆盖新令牌。
        *queue.token.lock().unwrap() = "successor".into();
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        run_worker(&queue, shutdown),
    )
    .await
    .expect("批次释放挂起时，关闭仍须在有限时间内返回");
    assert_eq!(queue.claims.load(Ordering::SeqCst), 1);
    assert!(queue.entered.load(Ordering::SeqCst));
    assert!(!queue.released.load(Ordering::SeqCst));
    queue.stall_release = false;
    let old = Claim {
        kind: api_manger_intake::application::ClaimKind::Job,
        job_id: "job".into(),
        token: "token".into(),
    };
    assert_eq!(queue.release(&old).await, Err(Error::Conflict));
    assert_eq!(*queue.token.lock().unwrap(), "successor");
}

struct FairQueue {
    execution_claimed: AtomicBool,
    job_claimed: AtomicBool,
    execution_steps: AtomicUsize,
    released: AtomicBool,
    stopped: AtomicBool,
}
impl Queue for FairQueue {
    async fn claim(
        &self,
        prefer: api_manger_intake::application::ClaimKind,
    ) -> Result<Option<Claim>, Error> {
        use api_manger_intake::application::ClaimKind;
        let kind = match prefer {
            ClaimKind::Execution if !self.execution_claimed.swap(true, Ordering::SeqCst) => {
                ClaimKind::Execution
            }
            ClaimKind::Job if !self.job_claimed.swap(true, Ordering::SeqCst) => ClaimKind::Job,
            ClaimKind::Execution if !self.job_claimed.swap(true, Ordering::SeqCst) => {
                ClaimKind::Job
            }
            ClaimKind::Job if !self.execution_claimed.swap(true, Ordering::SeqCst) => {
                ClaimKind::Execution
            }
            _ => return Ok(None),
        };
        Ok(Some(Claim {
            kind,
            job_id: format!("{kind:?}"),
            token: "claim".into(),
        }))
    }
    async fn step(&self, claim: &Claim) -> Result<bool, Error> {
        match claim.kind {
            api_manger_intake::application::ClaimKind::Execution => {
                self.execution_steps.fetch_add(1, Ordering::SeqCst);
                Ok(false)
            }
            api_manger_intake::application::ClaimKind::Job => {
                self.stopped.store(true, Ordering::SeqCst);
                Ok(true)
            }
        }
    }
    async fn release(&self, _: &Claim) -> Result<(), Error> {
        self.released.store(true, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn queued_model_job_advances_between_unfinished_rule_execution_batches() {
    let queue = FairQueue {
        execution_claimed: AtomicBool::new(false),
        job_claimed: AtomicBool::new(false),
        execution_steps: AtomicUsize::new(0),
        released: AtomicBool::new(false),
        stopped: AtomicBool::new(false),
    };
    let shutdown = async {
        while !queue.stopped.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        run_worker(&queue, shutdown),
    )
    .await
    .unwrap();
    assert_eq!(queue.execution_steps.load(Ordering::SeqCst), 1);
    assert!(queue.released.load(Ordering::SeqCst));
    assert!(queue.job_claimed.load(Ordering::SeqCst));
}

#[test]
fn discovery_review_blocks_shared_qualification_and_old_snapshots_fail_closed() {
    let mut item = candidate();
    item.review_required = true;
    let result = item.eligibility(None, Utc::now()).unwrap();
    assert!(!result.eligible);
    assert!(result.reasons.contains(&"site_review_required"));
    let mut old = serde_json::to_value(&item).unwrap();
    old.as_object_mut().unwrap().remove("review_required");
    let restored: IntakeCandidate = serde_json::from_value(old).unwrap();
    assert!(restored.review_required);
}

#[test]
fn replacing_suggestion_evidence_with_the_same_tag_blocks_a_queued_job() {
    let mut r = rule();
    r.spec.allow_suggested_tags = true;
    let mut original = candidate();
    original.suggested_tags = vec!["quality".into()];
    original.suggestion_evidence_ids = vec!["old-policy-suggestion".into()];
    let mut queued = job(&r, original.clone());
    let mut current = original;
    current.suggestion_evidence_ids = vec!["new-policy-suggestion".into()];
    advance(&mut queued, &current, &[r], &Simulation).unwrap();
    assert!(queued.reasons.contains(&"tags_or_group_changed".into()));
}
