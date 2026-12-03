use api_manger_traffic::*;

fn id(value: &str) -> Id {
    Id::new(value).unwrap()
}
fn key(model: &str) -> ModelKey {
    ModelKey {
        instance: id("instance-a"),
        channel_id: 7,
        group_code: id("paid"),
        requested_model: id(model),
        upstream_model: id(model),
        binding_generation: 4,
    }
}
fn evidence(model: &str, start: u64, success: u64) -> Evidence {
    Evidence {
        key: key(model),
        source: id("approved-reader"),
        origin: Origin::NativeLive,
        kind: TrafficKind::Production,
        scope: Scope::ExactModel,
        representation: Representation::ExactWindowSnapshot,
        stats_basis: StatsBasis::WindowDelta,
        window: Window {
            start,
            end: start + 10,
        },
        server_observed_at: start + 10,
        coverage: Coverage {
            complete: true,
            lost_events: 0,
            invalid_samples: 0,
            dimension_overflow: 0,
        },
        counts: Counts {
            attempts: 100,
            attempt_successes: success,
            quality_eligible: 100,
            quality_successes: success,
            upstream_calls: 100,
            upstream_status_known: 100,
            upstream_429: 0,
        },
    }
}
fn permit(k: &ModelKey) -> Permit {
    Permit {
        key: k.clone(),
        source: id("approved-reader"),
        production_allowed: true,
        probes_allowed: true,
        expires_at: 10000,
    }
}
fn readback(k: &ModelKey) -> Readback {
    Readback {
        key: k.clone(),
        owner: Ownership::VerifiedManaged,
        manager: id("manager-a"),
        version: 9,
        observed_at: 100,
        state: ModelState::Enabled,
        exact_model_operations: true,
        concurrency_limit: Some(8),
    }
}
fn capacity(e: &Evidence) -> CapacitySample {
    CapacitySample {
        key: e.key.clone(),
        source: e.source.clone(),
        window: e.window,
        server_observed_at: e.server_observed_at,
        kind: TrafficKind::Production,
        scope: Scope::ExactModel,
        complete: true,
        in_flight: 2,
        concurrency_limit: 8,
        upstream_insufficient: false,
    }
}
fn evaluate(engine: &mut Engine, e: Evidence, rb: &Readback) -> Assessment {
    let p = permit(&e.key);
    let c = capacity(&e);
    let manager = id("manager-a");
    let now = e.server_observed_at;
    engine.evaluate(
        e,
        Context {
            permit: &p,
            readback: rb,
            expected_manager: &manager,
            expected_version: 9,
            capacity: Some(&c),
            cost: None,
            now,
        },
    )
}

#[test]
fn only_the_failing_model_is_paused() {
    let mut engine = Engine::new(8, Policy::default()).unwrap();
    let rb_a = readback(&key("a"));
    let rb_b = readback(&key("b"));
    let mut first = evidence("a", 100, 50);
    first.window.end = 110;
    first.server_observed_at = 110;
    assert!(evaluate(&mut engine, first, &rb_a).proposal.is_none());
    let mut first_good = evidence("b", 100, 100);
    first_good.window.end = 110;
    first_good.server_observed_at = 110;
    let good_first = evaluate(&mut engine, first_good, &rb_b);
    assert!(!matches!(
        good_first.proposal.map(|p| p.action),
        Some(Action::PauseModel)
    ));
    let bad = evaluate(&mut engine, evidence("a", 110, 50), &rb_a);
    assert_eq!(bad.proposal.unwrap().action, Action::PauseModel);
    let good = evaluate(&mut engine, evidence("b", 110, 100), &rb_b);
    assert!(good.proposal.is_none());
}

#[test]
fn manual_and_other_instance_readbacks_are_blocked() {
    let mut engine = Engine::new(8, Policy::default()).unwrap();
    let e = evidence("a", 100, 50);
    let mut manual = readback(&e.key);
    manual.owner = Ownership::Manual;
    assert_eq!(
        evaluate(&mut engine, e.clone(), &manual).reason,
        Reason::ManualOwnership
    );
    let mut other = readback(&e.key);
    other.key.instance = id("instance-b");
    assert_eq!(
        evaluate(&mut engine, e, &other).reason,
        Reason::OtherInstance
    );
}

#[test]
fn overload_never_recommends_growth() {
    let mut engine = Engine::new(8, Policy::default()).unwrap();
    let e = evidence("a", 100, 100);
    let mut overloaded = e.clone();
    overloaded.counts.upstream_429 = 10;
    let result = evaluate(&mut engine, overloaded, &readback(&e.key));
    assert_eq!(result.reason, Reason::UpstreamLimited);
    assert!(!matches!(
        result.proposal.unwrap().action,
        Action::IncreaseConcurrency { .. }
    ));
}

#[test]
fn concurrency_growth_waits_for_stability_and_verified_capacity() {
    let mut engine = Engine::new(8, Policy::default()).unwrap();
    let rb = readback(&key("a"));
    assert!(
        evaluate(&mut engine, evidence("a", 100, 100), &rb)
            .proposal
            .is_none()
    );
    let sample = evidence("a", 110, 100);
    let p = permit(&sample.key);
    let c = capacity(&sample);
    let manager = id("manager-a");
    let result = engine.evaluate(
        sample,
        Context {
            permit: &p,
            readback: &rb,
            expected_manager: &manager,
            expected_version: 9,
            capacity: Some(&c),
            cost: Some(UnitCost {
                micro_usd_per_million_tokens: 50,
            }),
            now: 120,
        },
    );
    assert_eq!(result.reason, Reason::StableLowCost);
    assert!(matches!(
        result.proposal.unwrap().action,
        Action::IncreaseConcurrency { from: 8, to: 10 }
    ));
}

#[test]
fn duplicate_overlap_and_old_windows_cannot_repeat_decisions() {
    let mut engine = Engine::new(8, Policy::default()).unwrap();
    let rb = readback(&key("a"));
    let first = evidence("a", 100, 50);
    let _ = evaluate(&mut engine, first.clone(), &rb);
    assert_eq!(evaluate(&mut engine, first, &rb).reason, Reason::Duplicate);
    assert_eq!(
        evaluate(&mut engine, evidence("a", 105, 50), &rb).reason,
        Reason::Overlap
    );
    assert_eq!(
        evaluate(&mut engine, evidence("a", 90, 50), &rb).reason,
        Reason::OutOfOrder
    );
}

#[test]
fn cumulative_snapshot_replaces_only_same_anchor_comparable_counts() {
    let mut engine = Engine::new(8, Policy::default()).unwrap();
    let rb = readback(&key("a"));
    let mut first = evidence("a", 100, 90);
    first.stats_basis = StatsBasis::CumulativeSnapshot;
    first.window.end = 110;
    first.server_observed_at = 110;
    assert!(evaluate(&mut engine, first, &rb).proposal.is_none());
    let mut replacement = evidence("a", 100, 90);
    replacement.stats_basis = StatsBasis::CumulativeSnapshot;
    replacement.window.end = 120;
    replacement.server_observed_at = 120;
    assert_ne!(
        evaluate(&mut engine, replacement, &rb).reason,
        Reason::Conflict
    );
    let mut overlapping_delta = evidence("a", 110, 90);
    overlapping_delta.window.end = 130;
    overlapping_delta.server_observed_at = 130;
    assert_eq!(
        evaluate(&mut engine, overlapping_delta, &rb).reason,
        Reason::Conflict
    );
}

#[test]
fn missing_status_codes_are_not_zero_failures() {
    let mut engine = Engine::new(8, Policy::default()).unwrap();
    let mut e = evidence("a", 100, 100);
    e.counts.upstream_status_known = 99;
    assert_eq!(
        evaluate(&mut engine, e, &readback(&key("a"))).reason,
        Reason::MissingStatus
    );
}

#[test]
fn missing_coverage_or_lost_events_are_unknown() {
    let mut engine = Engine::new(8, Policy::default()).unwrap();
    let mut e = evidence("a", 100, 50);
    e.coverage.complete = false;
    assert_eq!(
        evaluate(&mut engine, e, &readback(&key("a"))).reason,
        Reason::MissingCoverage
    );
    let mut e = evidence("b", 100, 50);
    e.coverage.lost_events = 1;
    assert_eq!(
        evaluate(&mut engine, e, &readback(&key("b"))).reason,
        Reason::DataLoss
    );
}

#[test]
fn restoration_requires_cooldown_and_distinct_probe_runs() {
    let mut engine = Engine::new(8, Policy::default()).unwrap();
    let k = key("a");
    let rb = readback(&k);
    let _ = evaluate(&mut engine, evidence("a", 100, 50), &rb);
    let _ = evaluate(&mut engine, evidence("a", 110, 50), &rb);
    let mut paused = readback(&k);
    paused.version = 10;
    paused.state = ModelState::ManagedPaused { paused_at: 120 };
    paused.observed_at = 130;
    let mut probe = evidence("a", 120, 100);
    probe.kind = TrafficKind::ActiveProbe { run: 1 };
    let p = permit(&k);
    let c = capacity(&probe);
    let manager = id("manager-a");
    let result = engine.evaluate(
        probe.clone(),
        Context {
            permit: &p,
            readback: &paused,
            expected_manager: &manager,
            expected_version: 10,
            capacity: Some(&c),
            cost: None,
            now: 130,
        },
    );
    assert_eq!(result.reason, Reason::AwaitingReadback);
    for run in 1..=3 {
        paused.observed_at = 1000 + run * 10;
        let mut sample = evidence("a", 900 + (run - 1) * 10, 100);
        sample.kind = TrafficKind::ActiveProbe { run };
        let c = capacity(&sample);
        let result = engine.evaluate(
            sample,
            Context {
                permit: &p,
                readback: &paused,
                expected_manager: &manager,
                expected_version: 10,
                capacity: Some(&c),
                cost: None,
                now: 1000 + run * 10,
            },
        );
        if run < 3 {
            assert_eq!(result.reason, Reason::IndependentRetestsRequired);
        } else {
            assert_eq!(result.proposal.unwrap().action, Action::ResumeModel);
        }
    }
}

#[test]
fn aggregate_and_model_missing_adapter_rows_are_rejected() {
    let k = key("a");
    let proof = BindingProof {
        key: k.clone(),
        source: id("approved-reader"),
        permitted: true,
        expires_at: 10000,
    };
    let row = StabilityRow {
        source: id("approved-reader"),
        requested_model: Some(k.requested_model.clone()),
        upstream_model: Some(k.upstream_model.clone()),
        requested_model_filter: None,
        upstream_model_filter: None,
        channel_id: Some(7),
        group_code: Some(k.group_code.clone()),
        window: Window { start: 10, end: 20 },
        generated_at: 20,
        origin: Origin::NativeLive,
        traffic_kind: TrafficKind::Production,
        selected_model_dimension: false,
        attempts: 100,
        successes: 100,
        eligible: 100,
        quality_successes: 100,
        upstream_calls: 100,
        upstream_status_samples: 100,
        upstream_429: 0,
        minimum_sample_count: 10,
        live_event_count: 100,
        legacy_event_count: 0,
        partial: false,
        detail_available: true,
        invalid_samples: 0,
        dropped_events: 0,
        dimension_overflow: 0,
        dimension_hash_collisions: 0,
        pending_batches: 0,
        uncovered_channel: false,
        reliable_from: 1,
        last_flushed_at: 20,
    };
    assert_eq!(
        adapt_stability_row(&proof, row.clone(), Scope::ExactModel, 20).unwrap_err(),
        Reason::MissingDimension
    );
    let mut no_model = row.clone();
    no_model.selected_model_dimension = true;
    no_model.upstream_model = None;
    assert_eq!(
        adapt_stability_row(&proof, no_model, Scope::ExactModel, 20).unwrap_err(),
        Reason::MissingDimension
    );
    let mut exact = row;
    exact.selected_model_dimension = true;
    exact.upstream_model = None;
    exact.upstream_model_filter = Some(k.upstream_model.clone());
    assert_eq!(
        adapt_stability_row(&proof, exact.clone(), Scope::ExactModel, 20).unwrap_err(),
        Reason::AggregateOnly
    );
    for mode in 0..5 {
        let mut invalid = exact.clone();
        match mode {
            0 => invalid.pending_batches = 1,
            1 => invalid.reliable_from = 11,
            2 => invalid.last_flushed_at = 19,
            3 => invalid.uncovered_channel = true,
            _ => invalid.partial = true,
        }
        assert_eq!(
            adapt_stability_row(&proof, invalid, Scope::ExactModel, 20).unwrap_err(),
            Reason::MissingCoverage
        );
    }
    exact.upstream_model_filter = Some(id("wrong-model"));
    assert_eq!(
        adapt_stability_row(&proof, exact, Scope::ExactModel, 20).unwrap_err(),
        Reason::Conflict
    );
}

#[test]
fn decoded_newapi_coverage_cannot_enter_the_existing_protection_engine() {
    let request = newapi::StabilityRequest::new(
        7,
        "Paid+组",
        "Model,A",
        "Up/Model?B",
        ("5m", 300),
        Window {
            start: 900,
            end: 1200,
        },
        1210,
    )
    .unwrap();
    let output = newapi::decode_stability(
        &request,
        newapi::ReadResponse {
            status: 200,
            decoded_length: None,
            body: include_bytes!("fixtures/newapi-16e54faa-stability.json").as_slice(),
        },
        1210,
        60,
    )
    .unwrap();
    let newapi::ReadOutcome::Observed(observation) = output else {
        panic!("夹具必须有行")
    };
    let mut e = evidence("a", 100, 100);
    e.coverage = observation.coverage;
    let mut engine = Engine::new(8, Policy::default()).unwrap();
    let result = evaluate(&mut engine, e, &readback(&key("a")));
    assert_eq!(result.reason, Reason::MissingCoverage);
    assert!(result.proposal.is_none());
    assert!(result.rates.is_none());
}

#[test]
fn probe_fixture_legacy_and_shared_scope_cannot_drive_production_decisions() {
    let k = key("a");
    let p = permit(&k);
    let manager = id("manager-a");
    let rb = readback(&k);
    let e = evidence("a", 100, 10);
    let c = capacity(&e);
    for (kind, scope, origin, representation, expected) in [
        (
            TrafficKind::IsolatedFixture,
            Scope::ExactModel,
            Origin::NativeLive,
            Representation::ExactWindowSnapshot,
            Reason::IsolatedFixture,
        ),
        (
            TrafficKind::Production,
            Scope::Shared,
            Origin::NativeLive,
            Representation::ExactWindowSnapshot,
            Reason::SharedScope,
        ),
        (
            TrafficKind::Production,
            Scope::ExactModel,
            Origin::LegacyBackfill,
            Representation::ExactWindowSnapshot,
            Reason::LegacyBackfill,
        ),
        (
            TrafficKind::Production,
            Scope::ExactModel,
            Origin::NativeLive,
            Representation::Aggregate,
            Reason::AggregateOnly,
        ),
    ] {
        let mut sample = e.clone();
        sample.kind = kind;
        sample.scope = scope;
        sample.origin = origin;
        sample.representation = representation;
        let result = Engine::new(2, Policy::default()).unwrap().evaluate(
            sample,
            Context {
                permit: &p,
                readback: &rb,
                expected_manager: &manager,
                expected_version: 9,
                capacity: Some(&c),
                cost: None,
                now: 110,
            },
        );
        assert_eq!(result.reason, expected);
    }
}

#[test]
fn identity_ownership_and_readback_gates_never_propose() {
    for (mutation, expected) in [
        (0, Reason::HumanDisabled),
        (1, Reason::UnknownOwnership),
        (2, Reason::UnsupportedModelOperation),
        (3, Reason::OldReadback),
        (4, Reason::OldBinding),
        (5, Reason::Unattributable),
        (6, Reason::UnknownOwnership),
    ] {
        let mut rb = readback(&key("a"));
        match mutation {
            0 => rb.state = ModelState::HumanDisabled,
            1 => rb.owner = Ownership::Unknown,
            2 => rb.exact_model_operations = false,
            3 => rb.version = 8,
            4 => rb.key.binding_generation = 3,
            5 => rb.key.group_code = id("another-group"),
            _ => rb.manager = id("other-manager"),
        }
        let mut engine = Engine::new(2, Policy::default()).unwrap();
        let mut sample = evidence("a", 100, 10);
        sample.counts.upstream_429 = 20;
        let result = evaluate(&mut engine, sample, &rb);
        assert_eq!(result.reason, expected);
        assert!(result.proposal.is_none());
    }
}

#[test]
fn moderate_quality_is_not_sustained_failure_and_unknown_breaks_streak() {
    let rb = readback(&key("a"));
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    for start in [100, 110, 120] {
        assert!(
            evaluate(&mut engine, evidence("a", start, 90), &rb)
                .proposal
                .is_none()
        );
    }
    assert!(
        evaluate(&mut engine, evidence("a", 130, 10), &rb)
            .proposal
            .is_none()
    );
    let mut missing = evidence("a", 140, 10);
    missing.coverage.complete = false;
    assert_eq!(
        evaluate(&mut engine, missing, &rb).reason,
        Reason::MissingCoverage
    );
    assert!(
        evaluate(&mut engine, evidence("a", 150, 10), &rb)
            .proposal
            .is_none()
    );
    assert_eq!(
        evaluate(&mut engine, evidence("a", 160, 10), &rb)
            .proposal
            .unwrap()
            .action,
        Action::PauseModel
    );
}

#[test]
fn bounded_storage_and_integer_limits_are_explicit() {
    let mut engine = Engine::new(1, Policy::default()).unwrap();
    evaluate(&mut engine, evidence("a", 100, 100), &readback(&key("a")));
    assert_eq!(
        evaluate(&mut engine, evidence("b", 100, 100), &readback(&key("b"))).reason,
        Reason::CapacityExceeded
    );
    let mut counts = evidence("a", 100, 100).counts;
    counts.attempts = Counts::MAX + 1;
    assert_eq!(counts.rates().unwrap_err(), Reason::InvalidCounts);
    counts = Counts {
        attempts: Counts::MAX,
        attempt_successes: Counts::MAX,
        quality_eligible: Counts::MAX,
        quality_successes: Counts::MAX,
        upstream_calls: Counts::MAX,
        upstream_status_known: Counts::MAX,
        upstream_429: Counts::MAX,
    };
    assert_eq!(
        counts
            .rates()
            .unwrap()
            .quality_success
            .unwrap()
            .basis_points,
        10_000
    );
    assert!(Counts::default().rates().unwrap().upstream_429.is_none());
    assert!(Id::new("x".repeat(129)).is_err());
}

#[test]
fn stale_mismatched_capacity_and_unknown_cost_cannot_increase() {
    for mode in 0..4 {
        let mut engine = Engine::new(2, Policy::default()).unwrap();
        let rb = readback(&key("a"));
        evaluate(&mut engine, evidence("a", 100, 100), &rb);
        let sample = evidence("a", 110, 100);
        let p = permit(&sample.key);
        let mut c = capacity(&sample);
        let manager = id("manager-a");
        if mode == 0 {
            c.key.instance = id("instance-b");
            c.upstream_insufficient = true;
        }
        if mode == 1 {
            c.server_observed_at = 1;
        }
        if mode == 2 {
            c.kind = TrafficKind::IsolatedFixture;
        }
        let cost = (mode != 3).then_some(UnitCost {
            micro_usd_per_million_tokens: 50,
        });
        let result = engine.evaluate(
            sample,
            Context {
                permit: &p,
                readback: &rb,
                expected_manager: &manager,
                expected_version: 9,
                capacity: Some(&c),
                cost,
                now: 120,
            },
        );
        assert!(result.proposal.is_none());
        assert_eq!(
            result.reason,
            if mode == 3 {
                Reason::UnknownCost
            } else {
                Reason::CapacityMismatch
            }
        );
    }
}

#[test]
fn cumulative_snapshots_with_no_new_failures_never_count_as_independent() {
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    let rb = readback(&key("a"));
    for end in [110, 120, 130] {
        let mut e = evidence("a", 100, 10);
        e.stats_basis = StatsBasis::CumulativeSnapshot;
        e.window.end = end;
        e.server_observed_at = end;
        let result = evaluate(&mut engine, e, &rb);
        assert_eq!(result.reason, Reason::ComparableReplacement);
        assert!(result.proposal.is_none());
    }
}

#[test]
fn failure_retest_interrupts_recovery_and_cannot_be_replayed_as_success() {
    let k = key("a");
    let p = permit(&k);
    let manager = id("manager-a");
    let mut rb = readback(&k);
    rb.state = ModelState::ManagedPaused { paused_at: 1 };
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    for (run, start, success, expected) in [
        (1, 100, 100, Reason::IndependentRetestsRequired),
        (2, 110, 10, Reason::ProbeFailed),
        (2, 110, 100, Reason::Conflict),
        (3, 120, 100, Reason::IndependentRetestsRequired),
        (4, 130, 100, Reason::IndependentRetestsRequired),
        (5, 140, 100, Reason::RestoredByRetests),
        (6, 150, 100, Reason::AwaitingReadback),
    ] {
        let mut e = evidence("a", start, success);
        e.kind = TrafficKind::ActiveProbe { run };
        let r = engine.evaluate(
            e,
            Context {
                permit: &p,
                readback: &rb,
                expected_manager: &manager,
                expected_version: 9,
                capacity: None,
                cost: None,
                now: start + 10,
            },
        );
        assert_eq!(r.reason, expected);
        assert_eq!(r.proposal.is_some(), expected == Reason::RestoredByRetests);
    }
}

#[test]
fn overload_duplicate_and_new_observation_of_same_window_do_not_reemit() {
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    let rb = readback(&key("a"));
    let mut sample = evidence("a", 100, 50);
    sample.counts.upstream_429 = 30;
    assert!(
        evaluate(&mut engine, sample.clone(), &rb)
            .proposal
            .is_some()
    );
    assert_eq!(
        evaluate(&mut engine, sample.clone(), &rb).reason,
        Reason::Duplicate
    );
    sample.server_observed_at += 1;
    assert_eq!(evaluate(&mut engine, sample, &rb).reason, Reason::Duplicate);
}

#[test]
fn probe_does_not_supply_or_break_production_window_streak() {
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    let rb = readback(&key("a"));
    evaluate(&mut engine, evidence("a", 100, 10), &rb);
    let mut probe = evidence("a", 110, 100);
    probe.kind = TrafficKind::ActiveProbe { run: 1 };
    assert!(evaluate(&mut engine, probe, &rb).proposal.is_none());
    assert_eq!(
        evaluate(&mut engine, evidence("a", 110, 10), &rb)
            .proposal
            .unwrap()
            .action,
        Action::PauseModel
    );
}

#[test]
fn review_rejected_evidence_has_no_publishable_rates() {
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    let rb = readback(&key("a"));
    evaluate(&mut engine, evidence("a", 100, 10), &rb);
    for start in [100, 90, 105] {
        let result = evaluate(&mut engine, evidence("a", start, 100), &rb);
        assert!(
            result.rates.is_none(),
            "拒绝样本不得提供健康率: {:?}",
            result.reason
        );
    }
}

#[test]
fn review_concurrency_proposals_do_not_accumulate() {
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    let rb = readback(&key("a"));
    for start in [100, 110] {
        let mut e = evidence("a", start, 10);
        e.counts.upstream_429 = 10;
        let r = evaluate(&mut engine, e, &rb);
        assert_eq!(r.proposal.is_some(), start == 100);
    }
}

struct TrustedLedger;
impl ReceiptVerifier for TrustedLedger {
    fn verify(&self, _proposal: &Proposal, _receipt: &ExecutionReceipt) -> bool {
        true
    }
}
struct UntrustedClient;
impl ReceiptVerifier for UntrustedClient {
    fn verify(&self, _proposal: &Proposal, _receipt: &ExecutionReceipt) -> bool {
        false
    }
}
fn receipt(
    engine: &mut Engine,
    proposal: &Proposal,
    outcome: ExecutionOutcome,
    now: u64,
    rb: &Readback,
    verifier: &impl ReceiptVerifier,
) -> Result<(), Reason> {
    let p = permit(&proposal.key);
    let manager = id("manager-a");
    engine.receive_receipt(
        &ExecutionReceipt {
            proposal: proposal.clone(),
            manager: manager.clone(),
            outcome,
            observed_at: now,
        },
        Context {
            permit: &p,
            readback: rb,
            expected_manager: &manager,
            expected_version: rb.version,
            capacity: None,
            cost: None,
            now,
        },
        verifier,
    )
}
fn paused_proposal(engine: &mut Engine, rb: &Readback) -> Proposal {
    evaluate(engine, evidence("a", 100, 10), rb);
    evaluate(engine, evidence("a", 110, 10), rb)
        .proposal
        .unwrap()
}

#[test]
fn review_not_submitted_pause_resumes_new_window_policy_without_fake_pause() {
    for outcome in [
        ExecutionOutcome::DefinitelyNotSubmitted,
        ExecutionOutcome::RejectedBeforeApply,
        ExecutionOutcome::CancelledBeforeSubmit,
    ] {
        let mut engine = Engine::new(2, Policy::default()).unwrap();
        let rb = readback(&key("a"));
        let proposal = paused_proposal(&mut engine, &rb);
        assert_eq!(
            engine.current_readback(&key("a")).unwrap().state,
            ModelState::Enabled
        );
        assert_eq!(
            evaluate(&mut engine, evidence("a", 120, 10), &rb).reason,
            Reason::AwaitingReadback
        );
        assert_eq!(
            receipt(&mut engine, &proposal, outcome, 130, &rb, &TrustedLedger),
            Ok(())
        );
        assert!(engine.pending(&key("a")).is_none());
        assert!(
            evaluate(&mut engine, evidence("a", 130, 10), &rb)
                .proposal
                .is_none()
        );
        let next = evaluate(&mut engine, evidence("a", 140, 10), &rb)
            .proposal
            .unwrap();
        assert_eq!(next.action, Action::PauseModel);
        assert!(next.sequence > proposal.sequence);
        assert_eq!(
            receipt(&mut engine, &proposal, outcome, 150, &rb, &TrustedLedger),
            Err(Reason::ReceiptMismatch)
        );
        assert_eq!(engine.pending(&key("a")).unwrap().proposal, next);
    }
}

#[test]
fn review_unknown_and_invalid_receipts_never_unlock() {
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    let rb = readback(&key("a"));
    let proposal = paused_proposal(&mut engine, &rb);
    assert_eq!(
        receipt(
            &mut engine,
            &proposal,
            ExecutionOutcome::DefinitelyNotSubmitted,
            120,
            &rb,
            &UntrustedClient
        ),
        Err(Reason::ReceiptMismatch)
    );
    for mode in 0..4 {
        let mut bad = proposal.clone();
        match mode {
            0 => bad.key.instance = id("other"),
            1 => bad.based_on_readback_version = 8,
            2 => bad.key.binding_generation = 3,
            _ => bad.action = Action::ResumeModel,
        }
        assert_eq!(
            receipt(
                &mut engine,
                &bad,
                ExecutionOutcome::DefinitelyNotSubmitted,
                120,
                &rb,
                &TrustedLedger
            ),
            Err(Reason::ReceiptMismatch)
        );
    }
    assert_eq!(
        receipt(
            &mut engine,
            &proposal,
            ExecutionOutcome::SubmissionUnknown,
            120,
            &rb,
            &TrustedLedger
        ),
        Ok(())
    );
    assert_eq!(
        receipt(
            &mut engine,
            &proposal,
            ExecutionOutcome::DefinitelyNotSubmitted,
            130,
            &rb,
            &TrustedLedger
        ),
        Err(Reason::AwaitingReadback)
    );
    let mut fresh = rb.clone();
    fresh.observed_at = 500;
    assert_eq!(
        evaluate(&mut engine, evidence("a", 500, 10), &fresh).reason,
        Reason::AwaitingReadback
    );
    assert!(engine.pending(&key("a")).unwrap().unknown);
}

#[test]
fn review_rejected_resume_requires_new_independent_retests() {
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    let mut rb = readback(&key("a"));
    rb.state = ModelState::ManagedPaused { paused_at: 1 };
    let mut proposal = None;
    for run in 1..=3 {
        let mut e = evidence("a", 90 + run * 10, 100);
        e.kind = TrafficKind::ActiveProbe { run };
        proposal = evaluate(&mut engine, e, &rb).proposal;
    }
    let proposal = proposal.unwrap();
    assert_eq!(proposal.action, Action::ResumeModel);
    receipt(
        &mut engine,
        &proposal,
        ExecutionOutcome::RejectedBeforeApply,
        130,
        &rb,
        &TrustedLedger,
    )
    .unwrap();
    assert_eq!(engine.current_readback(&key("a")).unwrap().state, rb.state);
    for run in 4..=6 {
        let mut e = evidence("a", 90 + run * 10, 100);
        e.kind = TrafficKind::ActiveProbe { run };
        let r = evaluate(&mut engine, e, &rb);
        assert_eq!(r.proposal.is_some(), run == 6);
        if let Some(next) = r.proposal {
            assert!(next.sequence > proposal.sequence);
        }
    }
}

#[test]
fn review_only_new_matching_readback_resolves_concurrency_pending() {
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    let mut rb = readback(&key("a"));
    let mut e = evidence("a", 100, 10);
    e.counts.upstream_429 = 10;
    let proposal = evaluate(&mut engine, e, &rb).proposal.unwrap();
    assert_eq!(
        proposal.action,
        Action::TightenConcurrency { from: 8, to: 4 }
    );
    rb.concurrency_limit = Some(4);
    rb.observed_at = 120;
    assert_eq!(
        evaluate(&mut engine, evidence("a", 110, 100), &rb).reason,
        Reason::OldReadback
    );
    assert!(engine.pending(&key("a")).is_some());
    rb.version = 10;
    let p = permit(&key("a"));
    let manager = id("manager-a");
    let result = engine.evaluate(
        evidence("a", 110, 100),
        Context {
            permit: &p,
            readback: &rb,
            expected_manager: &manager,
            expected_version: 10,
            capacity: None,
            cost: None,
            now: 120,
        },
    );
    assert!(result.proposal.is_none());
    assert!(engine.pending(&key("a")).is_none());
    assert_eq!(
        engine
            .current_readback(&key("a"))
            .unwrap()
            .concurrency_limit,
        Some(4)
    );
}

#[test]
fn review_receipt_permission_time_and_binding_are_revalidated() {
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    let rb = readback(&key("a"));
    let proposal = paused_proposal(&mut engine, &rb);
    let manager = id("manager-a");
    for mode in 0..5 {
        let mut p = permit(&key("a"));
        let mut observed_at = 120;
        let mut now = 120;
        match mode {
            0 => p.production_allowed = false,
            1 => p.expires_at = 120,
            2 => p.key.binding_generation = 3,
            3 => observed_at = 119,
            _ => now = 300,
        }
        let mut fresh = rb.clone();
        fresh.observed_at = now;
        let r = engine.receive_receipt(
            &ExecutionReceipt {
                proposal: proposal.clone(),
                manager: manager.clone(),
                outcome: ExecutionOutcome::DefinitelyNotSubmitted,
                observed_at,
            },
            Context {
                permit: &p,
                readback: &fresh,
                expected_manager: &manager,
                expected_version: 9,
                capacity: None,
                cost: None,
                now,
            },
            &TrustedLedger,
        );
        assert_eq!(r, Err(Reason::ReceiptMismatch));
        assert!(engine.pending(&key("a")).is_some());
    }
}

#[test]
fn review_growth_is_single_pending_and_rejected_rates_preserve_accepted_snapshot() {
    let mut engine = Engine::new(2, Policy::default()).unwrap();
    let rb = readback(&key("a"));
    let p = permit(&key("a"));
    let manager = id("manager-a");
    for start in [100, 110, 120] {
        let e = evidence("a", start, 100);
        let c = capacity(&e);
        let r = engine.evaluate(
            e,
            Context {
                permit: &p,
                readback: &rb,
                expected_manager: &manager,
                expected_version: 9,
                capacity: Some(&c),
                cost: Some(UnitCost {
                    micro_usd_per_million_tokens: 1,
                }),
                now: start + 10,
            },
        );
        assert_eq!(r.proposal.is_some(), start == 110);
        assert!(r.rates.is_some());
    }
    let accepted = engine.accepted_evidence(&key("a"), false).unwrap().clone();
    let rejected = evaluate(&mut engine, evidence("a", 120, 0), &rb);
    assert_eq!(rejected.reason, Reason::Conflict);
    assert!(rejected.rates.is_none());
    assert_eq!(
        engine.accepted_evidence(&key("a"), false).unwrap(),
        &accepted
    );
}
