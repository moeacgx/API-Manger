//! 只含合成来源；本模块的许可和来源实现不会进入生产构建。
use super::*;
use crate::{
    Attempt, AttemptCoverage, Bill, BillState, BillingRule, Charge, Component, CoverageState,
    InputBasis, Meter, Money, Outcome, Rate, Request, Unit, Usage, Version,
};

fn evidence(id: &str, side: Side) -> Evidence {
    Evidence {
        side,
        source: "fixture".into(),
        instance_id: "instance".into(),
        binding_generation: 1,
        record_id: id.into(),
    }
}
fn money(amount: i64) -> Money {
    Money {
        amount: Decimal::from(amount),
        currency: Some("CNY".into()),
        fx: None,
    }
}
fn fixture() -> (Registration, Snapshot) {
    let scope = Scope {
        instance_id: "instance".into(),
        binding_generation: 1,
        channel_id: "channel".into(),
        group_id: "group".into(),
        model: "model".into(),
        purpose: "text".into(),
        unit: Unit::MillionTokens,
        window: Window {
            start: 100,
            end: 200,
        },
    };
    let registration = Registration {
        basis: Basis {
            scope: scope.clone(),
            upstream_model: "upstream".into(),
            currency: "CNY".into(),
        },
        revision: 1,
        namespaces: [
            Namespace::of(&evidence("r", Side::Downstream)),
            Namespace::of(&evidence("b", Side::Upstream)),
        ]
        .into(),
        provenance: Provenance::Synthetic,
        max_age_seconds: 60,
        billing_rules: vec![BillingRule {
            version: Version {
                id: "rule".into(),
                revision: 1,
            },
            model: "model".into(),
            purpose: "text".into(),
            unit: Unit::MillionTokens,
            valid: Window {
                start: 100,
                end: 200,
            },
            estimated: vec![Rate {
                component: Component::InputMiss,
                price: money(1),
            }],
            reference: vec![Rate {
                component: Component::InputMiss,
                price: money(1),
            }],
        }],
        exchange_rates: vec![],
        low_margin: Decimal::new(1, 1),
        cache_deviation: Decimal::new(5, 1),
        minimum_samples: 1,
    };
    let rule = Version {
        id: "rule".into(),
        revision: 1,
    };
    let meter = Meter {
        input_basis: InputBasis::Exclusive,
        items: vec![Usage {
            component: Component::InputMiss,
            quantity: Decimal::from(1_000_000),
        }],
    };
    let request = evidence("request", Side::Downstream);
    let attempts: Vec<_> = (0..2)
        .map(|i| Attempt {
            evidence: evidence(&format!("attempt-{i}"), Side::Downstream),
            request: request.clone(),
            scope: scope.clone(),
            rule: rule.clone(),
            outcome: if i == 0 {
                Outcome::Failed
            } else {
                Outcome::Success
            },
            meter: meter.clone(),
        })
        .collect();
    let bills = attempts
        .iter()
        .enumerate()
        .map(|(i, a)| Bill {
            evidence: evidence(&format!("bill-{i}"), Side::Upstream),
            attempt: a.evidence.clone(),
            scope: scope.clone(),
            rule: rule.clone(),
            settlement_id: format!("settlement-{i}"),
            revision: 1,
            state: BillState::Reconciled,
            complete: true,
            charges: vec![Charge {
                component: Component::InputMiss,
                money: money(2),
            }],
        })
        .collect();
    let input = Input {
        provenance: Provenance::Synthetic,
        currency: "CNY".into(),
        window: scope.window.clone(),
        minimum_samples: 1,
        low_margin: Decimal::new(1, 1),
        cache_deviation: Decimal::new(5, 1),
        rules: vec![BillingRule {
            version: rule.clone(),
            model: scope.model.clone(),
            purpose: scope.purpose.clone(),
            unit: scope.unit.clone(),
            valid: scope.window.clone(),
            estimated: vec![Rate {
                component: Component::InputMiss,
                price: money(1),
            }],
            reference: vec![Rate {
                component: Component::InputMiss,
                price: money(1),
            }],
        }],
        exchange_rates: vec![],
        requests: vec![Request {
            evidence: request.clone(),
            scope: scope.clone(),
            rule,
            authorized: true,
            final_revenue: Some(money(3)),
            meter,
        }],
        attempt_coverage: vec![AttemptCoverage {
            evidence: evidence("coverage", Side::Downstream),
            request,
            scope,
            authorized: true,
            state: CoverageState::Complete {
                attempt_ids: attempts.iter().map(|a| a.evidence.clone()).collect(),
            },
        }],
        attempts,
        bills,
    };
    let snapshot = Snapshot {
        registration: registration.clone(),
        input,
        updated_at: 210,
        frozen_at: 205,
        watermark: 200,
        scope_complete: true,
        traffic: None,
    };
    (registration, snapshot)
}
fn projected(snapshot: Snapshot) -> Detail {
    project(
        "target".into(),
        &snapshot.registration.clone(),
        snapshot,
        220,
    )
    .unwrap()
}

#[test]
fn confirmed_retry_loss_is_traceable_and_only_advisory() {
    let (_, snapshot) = fixture();
    let view = projected(snapshot);
    assert_eq!(view.state, State::Complete);
    let report = view.report.as_ref().unwrap();
    assert_eq!(report.revenue.total, Some(Decimal::from(3)));
    assert_eq!(report.actual_cost.total, Some(Decimal::from(4)));
    assert_eq!(report.estimated_cost.total, Some(Decimal::from(2)));
    assert_eq!(report.gross_profit, Some(Decimal::from(-1)));
    assert_eq!(report.multiplier.real_coverage, None);
    let suggestion = view
        .suggestions
        .iter()
        .find(|s| s.kind == SuggestionKind::ReviewLoss)
        .unwrap();
    assert!(
        suggestion
            .evidence
            .contains(&evidence("bill-0", Side::Upstream))
    );
    assert!(
        suggestion
            .evidence
            .contains(&evidence("attempt-0", Side::Downstream))
    );
    assert!(suggestion.requires_human_review);
    assert_eq!(view.updated_at, 210);
    assert_eq!(view.watermark, 200);
}

#[test]
fn unknown_bill_or_attempt_coverage_never_becomes_profit() {
    for missing_coverage in [true, false] {
        let (_, mut snapshot) = fixture();
        if missing_coverage {
            snapshot.input.attempt_coverage.clear();
        } else {
            snapshot.input.bills.pop();
        }
        let view = projected(snapshot);
        assert_eq!(view.state, State::Insufficient);
        let report = view.report.unwrap();
        assert!(report.actual_cost.known_amount > Decimal::ZERO);
        assert_eq!(report.actual_cost.total, None);
        assert_eq!(report.gross_profit, None);
        assert_eq!(report.multiplier.value, None);
        assert!(
            !view
                .suggestions
                .iter()
                .any(|s| s.kind == SuggestionKind::ReviewLoss)
        );
    }
}

#[test]
fn partial_stale_or_unclosed_scope_suppresses_totals_and_profit() {
    for case in 0..3 {
        let (_, mut snapshot) = fixture();
        match case {
            0 => snapshot.scope_complete = false,
            1 => snapshot.updated_at = 205,
            _ => snapshot.watermark = 199,
        }
        let as_of = if case == 1 { 300 } else { 220 };
        let view = project(
            "target".into(),
            &snapshot.registration.clone(),
            snapshot,
            as_of,
        )
        .unwrap();
        let report = view.report.unwrap();
        assert_eq!(report.actual_cost.known_amount, Decimal::from(4));
        assert_eq!(report.actual_cost.total, None);
        assert_eq!(report.gross_profit, None);
        assert_eq!(report.requests[0].gross_profit, None);
        assert_eq!(report.multiplier.value, None);
        assert!(!view.scope_complete);
    }
}

#[test]
fn exact_scope_revision_and_namespace_must_match() {
    for field in 0..10 {
        let (registration, mut snapshot) = fixture();
        match field {
            0 => snapshot.input.requests[0].scope.instance_id = "other".into(),
            1 => snapshot.input.requests[0].scope.binding_generation += 1,
            2 => snapshot.input.requests[0].scope.channel_id = "other".into(),
            3 => snapshot.input.requests[0].scope.group_id = "other".into(),
            4 => snapshot.input.requests[0].scope.model = "other".into(),
            5 => snapshot.input.requests[0].scope.purpose = "other".into(),
            6 => snapshot.input.requests[0].scope.unit = Unit::Image,
            7 => snapshot.input.currency = "USD".into(),
            8 => snapshot.registration.revision += 1,
            _ => snapshot.input.requests[0].evidence.source = "other".into(),
        }
        assert_eq!(
            project("target".into(), &registration, snapshot, 220).unwrap_err(),
            Error::ScopeMismatch
        );
    }
}

#[test]
fn overlapping_sources_and_comparison_scopes_are_not_stitched() {
    let (r, _) = fixture();
    let mut other = r.clone();
    other.basis.scope.window = Window {
        start: 150,
        end: 250,
    };
    other.basis.currency = "USD".into();
    other.basis.upstream_model = "another".into();
    assert_eq!(
        validate_distinct(&[r.clone(), other.clone()]),
        Err(Error::OverlappingScopes)
    );
    other.basis.scope.instance_id = "instance-b".into();
    assert!(validate_distinct(&[r.clone(), other.clone()]).is_ok());
    other.basis.scope.instance_id = r.basis.scope.instance_id.clone();
    other.basis.scope.window = Window {
        start: 200,
        end: 300,
    };
    assert!(validate_distinct(&[r, other]).is_ok());
}

fn traffic(r: &Registration) -> TrafficObservation {
    let mut observation_evidence = evidence("aggregate", Side::Downstream);
    observation_evidence.source = format!("{TRAFFIC_SOURCE_PREFIX}fixture");
    TrafficObservation {
        basis: r.basis.clone(),
        evidence: observation_evidence,
        received_at: 210,
        window: r.basis.scope.window.clone(),
        upstream_calls: 10,
        upstream_status_samples: 6,
        upstream_429: 2,
        failed_attempts: 3,
        channel_attempts: 10,
        conflicting: false,
        stale: false,
        trial_passed: true,
    }
}

#[test]
fn aggregate_errors_after_trial_do_not_complete_bills_or_prove_health() {
    let (r, mut snapshot) = fixture();
    snapshot.input.bills.clear();
    snapshot.traffic = Some(traffic(&r));
    let view = projected(snapshot);
    assert_eq!(view.report.unwrap().actual_cost.total, None);
    let observation = view.traffic.unwrap();
    assert!(!observation.complete);
    assert!(!observation.stable_sample);
    assert_eq!(observation.suitability, "aggregate_only");
    assert!(
        view.suggestions
            .iter()
            .any(|s| s.kind == SuggestionKind::ReviewOnlineErrors)
    );
    assert!(
        view.suggestions
            .iter()
            .any(|s| s.kind == SuggestionKind::TrialIsNotOnlineHealth)
    );
    assert!(
        !view
            .suggestions
            .iter()
            .any(|s| s.kind == SuggestionKind::ReviewLoss)
    );
}

#[test]
fn stale_or_conflicting_observation_is_not_current_online_error_advice() {
    let (r, mut snapshot) = fixture();
    let mut t = traffic(&r);
    t.conflicting = true;
    snapshot.traffic = Some(t);
    let view = projected(snapshot);
    assert!(
        view.suggestions
            .iter()
            .any(|s| s.kind == SuggestionKind::ReviewObservation)
    );
    assert!(
        !view
            .suggestions
            .iter()
            .any(|s| s.kind == SuggestionKind::ReviewOnlineErrors)
    );
}

#[test]
fn mismatched_or_invalid_traffic_is_rejected() {
    for case in 0..3 {
        let (r, mut snapshot) = fixture();
        let mut t = traffic(&r);
        match case {
            0 => t.basis.upstream_model = "wrong".into(),
            1 => t.upstream_429 = 7,
            _ => t.window.end = 199,
        }
        snapshot.traffic = Some(t);
        assert_eq!(
            project("t".into(), &r, snapshot, 220).unwrap_err(),
            Error::ScopeMismatch
        );
    }
}

#[test]
fn no_records_is_not_confirmed_zero_and_bounds_fail_closed() {
    let (r, mut snapshot) = fixture();
    snapshot.input.requests.clear();
    snapshot.input.attempts.clear();
    snapshot.input.bills.clear();
    snapshot.input.attempt_coverage.clear();
    let view = projected(snapshot);
    assert_eq!(view.state, State::NoRecords);
    assert!(view.report.is_none());
    let (_, mut snapshot) = fixture();
    snapshot.input.requests = vec![snapshot.input.requests[0].clone(); MAX_RECORDS + 1];
    assert_eq!(
        project("t".into(), &r, snapshot, 220).unwrap_err(),
        Error::Limit
    );
}

struct Never;
impl TrustedHomePorts for Never {
    type Subject = ();
    fn now(&self) -> i64 {
        panic!("默认关闭不能调用端口")
    }
    async fn confirm_current(&self, _: &mut PgConnection, _: &()) -> Result<(), Error> {
        panic!("关闭或非法输入不能到达最终身份核验")
    }
    async fn resolve(&self, _: &mut PgConnection, _: &(), _: &str) -> Result<Registration, Error> {
        panic!("默认关闭不能解析许可")
    }
    async fn load(&self, _: &mut PgConnection, _: &Registration) -> Result<Snapshot, Error> {
        panic!("默认关闭不能加载快照")
    }
}
#[tokio::test]
async fn disabled_or_invalid_request_does_not_connect_or_call_ports() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://fixture:fixture@127.0.0.1:1/fixture")
        .unwrap();
    let reader = HomeReader::<Never>::new(pool.clone(), None);
    assert_eq!(
        reader.detail(&(), "target").await.unwrap_err(),
        Error::Disabled
    );
    let reader = HomeReader::new(pool, Some(Never));
    assert_eq!(
        reader
            .home(&(), &vec!["t".into(); MAX_TARGETS + 1])
            .await
            .unwrap_err(),
        Error::Limit
    );
    assert_eq!(
        reader
            .home(&(), &["t".into(), "t".into()])
            .await
            .unwrap_err(),
        Error::Invalid
    );
}

#[test]
fn genuine_low_margin_and_missing_income_are_distinguished() {
    let (_, mut snapshot) = fixture();
    snapshot.input.requests[0]
        .final_revenue
        .as_mut()
        .unwrap()
        .amount = Decimal::new(41, 1);
    let view = projected(snapshot);
    assert!(
        view.suggestions
            .iter()
            .any(|s| s.kind == SuggestionKind::ReviewLowMargin)
    );
    let (_, mut snapshot) = fixture();
    snapshot.input.requests[0].final_revenue = None;
    let view = projected(snapshot);
    assert_eq!(view.state, State::Insufficient);
    assert_eq!(view.report.unwrap().gross_profit, None);
    assert!(
        !view
            .suggestions
            .iter()
            .any(|s| s.kind == SuggestionKind::ReviewLowMargin)
    );
}

#[test]
fn oversized_nested_data_and_future_timestamps_fail_closed() {
    let (r, mut snapshot) = fixture();
    snapshot.input.rules[0].version.id = "x".repeat(MAX_BYTES + 1);
    assert_eq!(
        project("t".into(), &r, snapshot, 220).unwrap_err(),
        Error::Limit
    );
    let (r, mut snapshot) = fixture();
    snapshot.updated_at = 221;
    assert_eq!(
        project("t".into(), &r, snapshot, 220).unwrap_err(),
        Error::Invalid
    );
}

#[cfg(feature = "postgres-integration")]
#[tokio::test]
async fn homepage_transaction_reads_current_license_and_rejects_revocation() {
    use sqlx::postgres::PgPoolOptions;
    struct Ports {
        final_allowed: bool,
    }
    impl TrustedHomePorts for Ports {
        type Subject = i64;
        fn now(&self) -> i64 {
            220
        }
        async fn confirm_current(&self, tx: &mut PgConnection, subject: &i64) -> Result<(), Error> {
            if !self.final_allowed {
                return Err(Error::Unauthenticated);
            }
            // 仅此旧隔离测试的当前许可，显式装配，不能成为生产会话的替代品。
            let allowed: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM fixture_license WHERE subject=$1 AND allowed)",
            )
            .bind(subject)
            .fetch_one(tx)
            .await?;
            if allowed { Ok(()) } else { Err(Error::Denied) }
        }
        async fn resolve(
            &self,
            tx: &mut PgConnection,
            subject: &i64,
            target: &str,
        ) -> Result<Registration, Error> {
            let allowed: Option<bool> = sqlx::query_scalar(
                "SELECT allowed FROM fixture_license WHERE subject=$1 AND target=$2 FOR SHARE",
            )
            .bind(subject)
            .bind(target)
            .fetch_optional(tx)
            .await?;
            if allowed != Some(true) {
                return Err(Error::Denied);
            }
            Ok(fixture().0)
        }
        async fn load(
            &self,
            _: &mut PgConnection,
            registration: &Registration,
        ) -> Result<Snapshot, Error> {
            let mut snapshot = fixture().1;
            snapshot.registration = registration.clone();
            Ok(snapshot)
        }
    }
    // 仅 CI 隔离库。失败也先清理本测试 schema，再传播测试失败。
    let admin = api_manger_runtime::DatabaseConfig::from_env()
        .expect("仅 CI 配置合成数据库")
        .pool();
    let schema = format!(
        "finance_home_{}",
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap()
            .unsigned_abs()
    );
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let options = admin.connect_options();
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .after_connect({
            let schema = schema.clone();
            move |conn, _| {
                let query = format!("SET search_path TO {schema}");
                Box::pin(async move {
                    sqlx::query(&query).execute(conn).await?;
                    Ok(())
                })
            }
        })
        .connect_with((*options).clone())
        .await
        .unwrap();
    let test_pool = pool.clone();
    let outcome = tokio::spawn(async move {
        sqlx::raw_sql("CREATE TABLE fixture_license (subject BIGINT, target TEXT, allowed BOOLEAN); INSERT INTO fixture_license VALUES (1,'target',TRUE)")
            .execute(&test_pool).await.unwrap();
        let reader = HomeReader::new(test_pool.clone(), Some(Ports { final_allowed: true }));
        let final_denied = HomeReader::new(test_pool.clone(), Some(Ports { final_allowed: false }));
        assert_eq!(final_denied.detail(&1, "target").await.unwrap_err(), Error::Unauthenticated);
        assert_eq!(final_denied.home(&1, &["target".into()]).await.unwrap_err(), Error::Unauthenticated);
        let view = reader.detail(&1, "target").await.unwrap();
        assert_eq!(view.state, State::Complete);
        assert_eq!(view.report.unwrap().actual_cost.total, Some(Decimal::from(4)));
        assert_eq!(reader.detail(&2, "target").await.unwrap_err(), Error::Denied);
        sqlx::query("UPDATE fixture_license SET allowed=FALSE WHERE subject=1").execute(&test_pool).await.unwrap();
        assert_eq!(reader.detail(&1, "target").await.unwrap_err(), Error::Denied);
        assert_eq!(reader.home(&1, &["target".into()]).await.unwrap_err(), Error::Denied);
    }).await;
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    api_manger_runtime::close_pool(&admin).await.unwrap();
    outcome.unwrap();
}

#[test]
fn independent_observation_never_changes_financial_report_or_bill_evidence() {
    let (_, plain) = fixture();
    let before = projected(plain);
    let (r, mut with) = fixture();
    let mut observation = traffic(&r);
    observation.trial_passed = false;
    with.traffic = Some(observation);
    let after = projected(with);
    assert_eq!(
        serde_json::to_value(&before.report).unwrap(),
        serde_json::to_value(&after.report).unwrap()
    );
    assert_eq!(before.evidence, after.evidence);
    assert_eq!(before.scope_complete, after.scope_complete);
    assert!(
        !after
            .suggestions
            .iter()
            .any(|s| s.kind == SuggestionKind::TrialIsNotOnlineHealth)
    );
    let (r, mut wrong) = fixture();
    let mut t = traffic(&r);
    t.evidence.source = r.namespaces.iter().next().unwrap().source.clone();
    wrong.traffic = Some(t);
    assert_eq!(
        project("t".into(), &r, wrong, 220).unwrap_err(),
        Error::ScopeMismatch
    );
}
#[cfg(feature = "isolated-loss-fixture")]
#[test]
fn isolated_loss_complete_projection_preserves_synthetic_provenance() {
    use crate::{closure::isolated_loss, ledger::FinanceEvent};
    let registration = isolated_loss::registration();
    let batch = isolated_loss::batch();
    let mut input = Input {
        provenance: batch.provenance,
        currency: batch.currency,
        window: batch.scope.window,
        minimum_samples: registration.minimum_samples,
        low_margin: registration.low_margin,
        cache_deviation: registration.cache_deviation,
        rules: registration.billing_rules.clone(),
        exchange_rates: registration.exchange_rates.clone(),
        requests: vec![],
        attempt_coverage: vec![],
        attempts: vec![],
        bills: vec![],
    };
    for event in batch.events {
        match event {
            FinanceEvent::Request(r) => input.requests.push(r),
            FinanceEvent::Coverage(c) => input.attempt_coverage.push(c),
            FinanceEvent::Attempt(a) => input.attempts.push(a),
            FinanceEvent::Bill(b) => input.bills.push(b),
        }
    }
    let snapshot = Snapshot {
        registration: registration.clone(),
        input,
        updated_at: 1000,
        frozen_at: 200,
        watermark: 200,
        scope_complete: true,
        traffic: None,
    };
    // 这里只测试已封窗投影合同；持久封窗正确性另由能力测试及待执行 PG 回归验证。
    let detail = project(isolated_loss::TARGET.into(), &registration, snapshot, 1000).unwrap();
    assert_eq!(detail.state, State::Complete);
    assert!(detail.scope_complete);
    assert_eq!(detail.provenance, Provenance::Synthetic);
    let report = detail.report.as_ref().unwrap();
    assert_eq!(report.actual_cost.total, Some(Decimal::from(4)));
    assert_eq!(report.gross_profit, Some(Decimal::NEGATIVE_ONE));
    assert_eq!(report.multiplier.value, Some(Decimal::from(4)));
    assert_eq!(report.multiplier.real_coverage, None);
    assert!(
        report.requests[0]
            .bill_evidence
            .iter()
            .all(|e| e.side == Side::Upstream)
    );
    let value = serde_json::to_value(&detail).unwrap();
    assert!(value["provenance"] == "synthetic" && value["report"]["provenance"] == "synthetic");
    assert!(
        value["report"]["multiplier"]["provenance"] == "synthetic"
            && value["report"]["multiplier"]["real_coverage"].is_null()
    );
}
