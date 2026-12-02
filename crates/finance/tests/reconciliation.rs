use api_manger_finance::*;
use rust_decimal::Decimal;

fn d(value: &str) -> Decimal {
    value.parse().unwrap()
}
fn money(amount: &str) -> Money {
    Money {
        amount: d(amount),
        currency: Some("CNY".into()),
        fx: None,
    }
}
fn version() -> Version {
    Version {
        id: "synthetic-rule".into(),
        revision: 1,
    }
}
fn window() -> Window {
    Window {
        start: 100,
        end: 200,
    }
}
fn scope() -> Scope {
    Scope {
        instance_id: "synthetic-instance".into(),
        binding_generation: 1,
        channel_id: "channel".into(),
        group_id: "group".into(),
        model: "synthetic-model".into(),
        purpose: "text".into(),
        unit: Unit::MillionTokens,
        window: window(),
    }
}
fn evidence(id: &str, side: Side) -> Evidence {
    Evidence {
        side,
        source: "synthetic-source".into(),
        instance_id: scope().instance_id,
        binding_generation: 1,
        record_id: id.into(),
    }
}
fn meter() -> Meter {
    Meter {
        input_basis: InputBasis::Exclusive,
        items: vec![
            Usage {
                component: Component::InputMiss,
                quantity: d("900000"),
            },
            Usage {
                component: Component::CacheRead,
                quantity: d("100000"),
            },
        ],
    }
}
fn fixture() -> Input {
    Input {
        provenance: Provenance::Synthetic,
        currency: "CNY".into(),
        window: window(),
        minimum_samples: 1,
        low_margin: d("0.1"),
        cache_deviation: d("0.5"),
        exchange_rates: vec![],
        rules: vec![BillingRule {
            version: version(),
            model: scope().model,
            purpose: "text".into(),
            unit: Unit::MillionTokens,
            valid: window(),
            estimated: vec![
                Rate {
                    component: Component::InputMiss,
                    price: money("0.1"),
                },
                Rate {
                    component: Component::CacheRead,
                    price: money("0.01"),
                },
            ],
            reference: vec![
                Rate {
                    component: Component::InputMiss,
                    price: money("1"),
                },
                Rate {
                    component: Component::CacheRead,
                    price: money("0.1"),
                },
            ],
        }],
        requests: vec![Request {
            evidence: evidence("request", Side::Downstream),
            scope: scope(),
            rule: version(),
            authorized: true,
            final_revenue: Some(money("1")),
            meter: meter(),
        }],
        attempt_coverage: vec![AttemptCoverage {
            evidence: evidence("coverage-1", Side::Downstream),
            request: evidence("request", Side::Downstream),
            scope: scope(),
            authorized: true,
            state: CoverageState::Complete {
                attempt_ids: (0..2)
                    .map(|i| evidence(&format!("attempt-{i}"), Side::Downstream))
                    .collect(),
            },
        }],
        attempts: (0..2)
            .map(|i| Attempt {
                evidence: evidence(&format!("attempt-{i}"), Side::Downstream),
                request: evidence("request", Side::Downstream),
                scope: scope(),
                rule: version(),
                outcome: if i == 0 {
                    Outcome::Failed
                } else {
                    Outcome::Success
                },
                meter: meter(),
            })
            .collect(),
        bills: (0..2)
            .map(|i| Bill {
                evidence: evidence(&format!("bill-{i}"), Side::Upstream),
                attempt: evidence(&format!("attempt-{i}"), Side::Downstream),
                scope: scope(),
                rule: version(),
                settlement_id: format!("settlement-{i}"),
                revision: 1,
                state: BillState::Reconciled,
                complete: true,
                charges: vec![
                    Charge {
                        component: Component::InputMiss,
                        money: money("0.7"),
                    },
                    Charge {
                        component: Component::CacheRead,
                        money: money("0.1"),
                    },
                ],
            })
            .collect(),
    }
}

#[test]
fn cheap_quote_high_nominal_revenue_still_loses_on_retry_and_low_cache_hit() {
    let report = reconcile(&fixture()).unwrap();
    assert_eq!(report.request_count, 1);
    assert_eq!(report.attempt_count, 2);
    assert_eq!(report.revenue.total, Some(d("1")));
    assert_eq!(report.actual_cost.total, Some(d("1.6")));
    assert_eq!(report.estimated_cost.total, Some(d("0.182")));
    assert_eq!(report.gross_profit, Some(d("-0.6")));
    assert_eq!(report.gross_margin, Some(d("-0.6")));
    assert_eq!(report.multiplier.numerator, d("1.6"));
    assert_eq!(report.multiplier.denominator, d("0.91"));
    assert_eq!(report.multiplier.real_coverage, None);
    assert!(
        report
            .advice
            .iter()
            .any(|a| a.kind == AdviceKind::LowMargin)
    );
    assert!(
        report
            .advice
            .iter()
            .any(|a| a.kind == AdviceKind::CacheCostDeviation)
    );
}

#[test]
fn conversion_is_explicit_and_missing_currency_keeps_result_pending() {
    let mut input = fixture();
    let fx = Version {
        id: "fx-2026-12-03".into(),
        revision: 1,
    };
    input.exchange_rates.push(ExchangeRate {
        version: fx.clone(),
        from: "USD".into(),
        to: "CNY".into(),
        rate: d("7"),
        source: "synthetic-fx-source".into(),
        date: "2026-12-03".into(),
        valid: window(),
    });
    input.requests[0].final_revenue = Some(Money {
        amount: d("1"),
        currency: Some("USD".into()),
        fx: Some(fx.clone()),
    });
    for bill in &mut input.bills {
        for charge in &mut bill.charges {
            charge.money = Money {
                amount: d("0.1"),
                currency: Some("USD".into()),
                fx: Some(fx.clone()),
            };
        }
    }
    let converted = reconcile(&input).unwrap();
    assert_eq!(converted.revenue.total, Some(d("7")));
    assert_eq!(converted.actual_cost.total, Some(d("2.8")));
    assert_eq!(converted.conversions.len(), 5);
    input.requests[0].final_revenue.as_mut().unwrap().fx = None;
    let pending = reconcile(&input).unwrap();
    assert_eq!(pending.revenue.total, None);
    assert_eq!(pending.revenue.known_records, 0);
    assert!(
        pending
            .issues
            .iter()
            .any(|i| i.reason == "missing_explicit_exchange_rate")
    );
}

#[test]
fn a_settlement_replay_is_deduplicated_and_old_rule_is_not_accepted() {
    let mut input = fixture();
    input.bills.push(input.bills[0].clone());
    let deduplicated = reconcile(&input).unwrap();
    assert_eq!(deduplicated.reconciled_cost.total, Some(d("1.6")));
    input.requests[0].rule.revision += 1;
    let old = reconcile(&input).unwrap();
    assert_eq!(old.reconciled_cost.total, None);
    assert!(
        old.issues
            .iter()
            .any(|i| i.reason == "unknown_or_ineffective_rule")
    );
}

#[test]
fn identical_record_names_across_instances_never_cross_attribute() {
    let mut input = fixture();
    let mut other = input.requests[0].clone();
    other.scope.instance_id = "other-instance".into();
    other.evidence.instance_id = "other-instance".into();
    other.final_revenue = Some(money("5"));
    input.requests.push(other);
    let report = reconcile(&input).unwrap();
    assert_eq!(report.request_count, 2);
    assert_eq!(report.revenue.total, Some(d("6")));
    assert_eq!(report.requests.len(), 2);
    assert!(
        report
            .requests
            .iter()
            .any(|r| r.scope.instance_id == "other-instance" && r.actual_cost.is_none())
    );
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.reason == "missing_attempt_coverage")
    );
}

#[test]
fn weighted_multiplier_rejects_per_request_and_per_image_mix() {
    let report = reconcile(&fixture()).unwrap();
    let mut image = report.requests[0].clone();
    image.scope.unit = Unit::Image;
    assert_eq!(
        weighted_multiplier(&[report.requests[0].clone(), image], 1, window()),
        Err(Error::Invalid("mixed_multiplier_basis"))
    );
    let mut paid_per_image = fixture();
    paid_per_image.requests[0].scope.unit = Unit::Image;
    paid_per_image.requests[0].meter.items = vec![Usage {
        component: Component::Image,
        quantity: d("1"),
    }];
    paid_per_image.rules[0].unit = Unit::Image;
    paid_per_image.rules[0].estimated = vec![Rate {
        component: Component::Image,
        price: money("0.2"),
    }];
    paid_per_image.rules[0].reference.clear();
    for attempt in &mut paid_per_image.attempts {
        attempt.scope.unit = Unit::Image;
        attempt.meter = paid_per_image.requests[0].meter.clone();
    }
    for bill in &mut paid_per_image.bills {
        bill.scope.unit = Unit::Image;
        bill.charges = vec![Charge {
            component: Component::Image,
            money: money("0.3"),
        }];
    }
    let report = reconcile(&paid_per_image).unwrap();
    assert_eq!(report.requests[0].reference_cost, None);
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.reason == "missing_component_rate")
    );
}

#[test]
fn zero_revenue_has_no_margin_and_negative_cost_is_explicitly_pending() {
    let mut input = fixture();
    input.requests[0].final_revenue = Some(money("0"));
    input.bills[0].charges[0].money.amount = d("-1");
    let report = reconcile(&input).unwrap();
    assert_eq!(report.gross_margin, None);
    assert_eq!(report.gross_profit, None);
    assert_eq!(report.actual_cost.total, None);
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.reason == "negative_amount_requires_separate_adjustment")
    );
}

#[test]
fn included_cache_tokens_are_partitioned_once_and_duplicate_components_rejected() {
    let mut input = fixture();
    for attempt in &mut input.attempts {
        attempt.meter = Meter {
            input_basis: InputBasis::IncludesCache,
            items: vec![
                Usage {
                    component: Component::InputMiss,
                    quantity: d("1000000"),
                },
                Usage {
                    component: Component::CacheRead,
                    quantity: d("100000"),
                },
            ],
        };
    }
    let report = reconcile(&input).unwrap();
    assert_eq!(report.requests[0].estimated_cost, Some(d("0.182")));
    input.requests[0].meter.items.push(Usage {
        component: Component::InputMiss,
        quantity: d("500"),
    });
    let invalid = reconcile(&input).unwrap();
    assert!(
        invalid
            .issues
            .iter()
            .any(|i| i.reason == "overlapping_or_incompatible_components")
    );
}

#[test]
fn group_multiplier_is_weighted_by_cost_and_reference_cost() {
    let mut input = fixture();
    let mut request = input.requests[0].clone();
    request.evidence = Evidence {
        instance_id: "instance-2".into(),
        ..evidence("request-2", Side::Downstream)
    };
    request.scope.instance_id = "instance-2".into();
    input.requests.push(request.clone());
    let mut coverage = input.attempt_coverage[0].clone();
    coverage.evidence.instance_id = "instance-2".into();
    coverage.evidence.record_id = "coverage-2".into();
    coverage.request = request.evidence.clone();
    coverage.scope = request.scope.clone();
    if let CoverageState::Complete { attempt_ids } = &mut coverage.state {
        for (i, key) in attempt_ids.iter_mut().enumerate() {
            key.instance_id = "instance-2".into();
            key.record_id = format!("attempt-2-{i}");
        }
    }
    input.attempt_coverage.push(coverage);
    for i in 0..2 {
        let mut attempt = input.attempts[i].clone();
        attempt.evidence.instance_id = "instance-2".into();
        attempt.evidence.record_id = format!("attempt-2-{i}");
        attempt.request = request.evidence.clone();
        attempt.scope = request.scope.clone();
        input.attempts.push(attempt);
        let mut bill = input.bills[i].clone();
        bill.evidence.record_id = format!("bill-2-{i}");
        bill.attempt = Evidence {
            instance_id: "instance-2".into(),
            ..evidence(&format!("attempt-2-{i}"), Side::Downstream)
        };
        bill.scope = request.scope.clone();
        bill.settlement_id = format!("settlement-2-{i}");
        input.bills.push(bill);
    }
    let report = reconcile(&input).unwrap();
    let mut first = report.requests[0].clone();
    first.reconciled_cost = Some(d("1"));
    first.reference_cost = Some(d("1"));
    let mut second = report.requests[1].clone();
    second.reconciled_cost = Some(d("9"));
    second.reference_cost = Some(d("3"));
    let result = weighted_multiplier(&[first, second], 2, window()).unwrap();
    assert_eq!(result.numerator, d("10"));
    assert_eq!(result.denominator, d("4"));
    assert_eq!(result.value, Some(d("2.5")));
    assert_eq!(result.coverage, Some(d("1")));
    assert_eq!(result.real_coverage, None);
}

#[test]
fn a_new_disputed_revision_does_not_fall_back_to_an_old_reconciled_bill() {
    let mut input = fixture();
    let mut revision = input.bills[0].clone();
    revision.revision = 2;
    revision.state = BillState::Disputed;
    revision.charges[0].money.amount = d("99");
    input.bills.push(revision);
    let report = reconcile(&input).unwrap();
    assert_eq!(report.actual_cost.total, None);
    assert_eq!(report.reconciled_cost.total, None);
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.reason == "superseded_revision")
    );
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.reason == "bill_incomplete_pending_or_disputed")
    );
}

#[test]
fn directory_quotes_only_compete_when_model_purpose_unit_and_validity_match() {
    use api_manger_finance::quote::*;
    let quote = |id: &str, model: &str, multiplier| DirectoryQuote {
        quote_id: id.into(),
        channel_id: format!("channel-{id}"),
        group_id: "group".into(),
        model: model.into(),
        purpose: "text".into(),
        unit: Unit::MillionTokens,
        currency: "CNY".into(),
        billing_amount: Decimal::ONE,
        effective_multiplier: d(multiplier),
        valid: window(),
    };
    let result = compare_short_lived_quotes(
        &[
            quote("a", "synthetic-model", "0.2"),
            quote("b", "other-model", "0.01"),
        ],
        "synthetic-model",
        "text",
        Unit::MillionTokens,
        "CNY",
        Decimal::ONE,
        100,
    )
    .unwrap();
    assert_eq!(result.minimum_effective_multiplier, Some(d("0.2")));
    assert_eq!(result.compared_quotes, 1);
    let expired = compare_short_lived_quotes(
        &[quote("a", "synthetic-model", "0.2")],
        "synthetic-model",
        "text",
        Unit::MillionTokens,
        "CNY",
        Decimal::ONE,
        200,
    )
    .unwrap();
    assert_eq!(expired.minimum_effective_multiplier, None);
}

#[test]
fn missing_retry_coverage_keeps_known_cost_but_blocks_complete_cost_and_margin() {
    let mut input = fixture();
    input.attempts.pop();
    input.bills.pop();
    let report = reconcile(&input).unwrap();
    assert_eq!(report.actual_cost.known_amount, d("0.8"));
    assert_eq!(report.actual_cost.total, None);
    assert_eq!(report.requests[0].actual_known_cost, d("0.8"));
    assert_eq!(report.requests[0].actual_cost, None);
    assert_eq!(report.requests[0].coverage, CoverageStatus::Incomplete);
    assert_eq!(report.requests[0].coverage_ratio, Some(d("0.5")));
    assert_eq!(report.gross_profit, None);
    assert_eq!(report.multiplier.value, None);
    assert!(report.advice.is_empty());
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.reason == "attempt_coverage_mismatch")
    );
}

#[test]
fn explicitly_confirmed_no_billable_attempts_is_zero_and_not_missing_data() {
    let mut input = fixture();
    input.attempts.clear();
    input.bills.clear();
    input.attempt_coverage[0].state = CoverageState::NoBillableAttempts;
    let report = reconcile(&input).unwrap();
    assert_eq!(
        report.requests[0].coverage,
        CoverageStatus::NoBillableAttempts
    );
    assert_eq!(report.requests[0].attempts, 0);
    assert_eq!(report.requests[0].actual_cost, Some(Decimal::ZERO));
    assert_eq!(report.actual_cost.total, Some(Decimal::ZERO));
}

#[test]
fn conflicting_coverage_attestations_never_prove_full_cost() {
    let mut input = fixture();
    let mut conflict = input.attempt_coverage[0].clone();
    conflict.state = CoverageState::Complete {
        attempt_ids: vec![],
    };
    input.attempt_coverage.push(conflict);
    let report = reconcile(&input).unwrap();
    assert_eq!(report.requests[0].coverage, CoverageStatus::Conflict);
    assert_eq!(report.actual_cost.total, None);
    assert_eq!(report.requests[0].actual_known_cost, d("1.6"));
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.reason == "conflicting_replay")
    );
}

#[test]
fn weighted_multiplier_rejects_currency_and_provenance_mixes() {
    let cny = reconcile(&fixture()).unwrap();
    let mut usd_input = fixture();
    usd_input.currency = "USD".into();
    usd_input.requests[0].final_revenue = Some(Money {
        amount: d("1"),
        currency: Some("USD".into()),
        fx: None,
    });
    for rate in &mut usd_input.rules[0].estimated {
        rate.price = Money {
            amount: rate.price.amount,
            currency: Some("USD".into()),
            fx: None,
        };
    }
    for rate in &mut usd_input.rules[0].reference {
        rate.price = Money {
            amount: rate.price.amount,
            currency: Some("USD".into()),
            fx: None,
        };
    }
    for bill in &mut usd_input.bills {
        for charge in &mut bill.charges {
            charge.money = Money {
                amount: charge.money.amount,
                currency: Some("USD".into()),
                fx: None,
            };
        }
    }
    let usd = reconcile(&usd_input).unwrap();
    assert_eq!(
        weighted_multiplier(
            &[cny.requests[0].clone(), usd.requests[0].clone()],
            1,
            window()
        ),
        Err(Error::Invalid("mixed_multiplier_basis"))
    );
    usd_input.provenance = Provenance::Observed;
    let observed = reconcile(&usd_input).unwrap();
    assert_eq!(
        weighted_multiplier(
            &[usd.requests[0].clone(), observed.requests[0].clone()],
            1,
            window()
        ),
        Err(Error::Invalid("mixed_multiplier_basis"))
    );
    assert_eq!(
        weighted_multiplier(&usd.requests, 1, window())
            .unwrap()
            .provenance,
        Provenance::Synthetic
    );
}

#[test]
fn partial_sample_is_labeled_and_never_returns_a_full_multiplier() {
    let mut input = fixture();
    let mut second = input.requests[0].clone();
    second.evidence = evidence("request-2", Side::Downstream);
    second.scope.instance_id = "instance-2".into();
    second.evidence.instance_id = "instance-2".into();
    second.final_revenue = Some(money("1"));
    input.requests.push(second.clone());
    input.attempt_coverage.push(AttemptCoverage {
        evidence: Evidence {
            instance_id: "instance-2".into(),
            ..evidence("coverage-2", Side::Downstream)
        },
        request: second.evidence,
        scope: second.scope,
        authorized: true,
        state: CoverageState::Incomplete {
            known_attempt_ids: vec![],
        },
    });
    let report = reconcile(&input).unwrap();
    assert_eq!(report.multiplier.state, MultiplierState::PartialCoverage);
    assert_eq!(report.multiplier.coverage, Some(d("0.5")));
    assert_eq!(report.multiplier.value, None);
    let selected_only = weighted_multiplier(&report.requests[..1], 1, window()).unwrap();
    assert_eq!(selected_only.state, MultiplierState::PartialCoverage);
    assert_eq!(selected_only.coverage, Some(Decimal::ZERO));
    assert_eq!(selected_only.value, None);
}

#[test]
fn indexed_reconciliation_scales_across_many_requests_and_retries() {
    let mut input = fixture();
    input.requests.clear();
    input.attempt_coverage.clear();
    input.attempts.clear();
    input.bills.clear();
    for request_index in 0..400 {
        let mut request = fixture().requests.remove(0);
        request.evidence = evidence(&format!("request-{request_index}"), Side::Downstream);
        request.scope.instance_id = format!("instance-{request_index}");
        request.evidence.instance_id = request.scope.instance_id.clone();
        let mut ids = Vec::new();
        for retry in 0..3 {
            let id = evidence(
                &format!("attempt-{request_index}-{retry}"),
                Side::Downstream,
            );
            let id = Evidence {
                instance_id: request.scope.instance_id.clone(),
                ..id
            };
            ids.push(id.clone());
            let mut attempt = fixture().attempts[retry.min(1)].clone();
            attempt.evidence = id.clone();
            attempt.request = request.evidence.clone();
            attempt.scope = request.scope.clone();
            input.attempts.push(attempt.clone());
            let mut bill = fixture().bills[retry.min(1)].clone();
            bill.evidence.record_id = format!("bill-{request_index}-{retry}");
            bill.attempt = id;
            bill.scope = request.scope.clone();
            bill.settlement_id = format!("settlement-{request_index}-{retry}");
            input.bills.push(bill);
        }
        input.attempt_coverage.push(AttemptCoverage {
            evidence: Evidence {
                instance_id: request.scope.instance_id.clone(),
                ..evidence(&format!("coverage-{request_index}"), Side::Downstream)
            },
            request: request.evidence.clone(),
            scope: request.scope.clone(),
            authorized: true,
            state: CoverageState::Complete { attempt_ids: ids },
        });
        input.requests.push(request);
    }
    let report = reconcile(&input).unwrap();
    assert_eq!(report.request_count, 400);
    assert_eq!(report.attempt_count, 1200);
    assert_eq!(report.requests.len(), 400);
    assert!(
        report
            .requests
            .iter()
            .all(|r| r.attempts == 3 && r.coverage == CoverageStatus::Complete)
    );
}
