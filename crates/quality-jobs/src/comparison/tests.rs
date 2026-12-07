use super::*;
use serde_json::json;

fn query() -> ComparisonQuery {
    serde_json::from_value(json!({
        "plan_version":1,"model":"model","check_kind":"availability",
        "source":"protocol_fixture","from":"2026-12-01T16:00:00Z",
        "until":"2026-12-03T16:00:00Z","timezone":"Asia/Singapore",
        "executor_version":"executor-v1","check_version":"1",
        "sample_bank_version":"bank-v1","mapping_version":"1"
    }))
    .unwrap()
}

#[test]
fn pooled_percentile_and_real_zero_are_recomputable() {
    let mut metrics = Accumulator::default();
    assert_eq!(metrics.metrics().pass_rate, None);
    assert_eq!(metrics.metrics().attempted_samples, None);
    metrics.add(&RoundMetrics {
        outcome: Outcome::Failed,
        attempted: 0,
        latencies: vec![],
    });
    assert_eq!(metrics.metrics().pass_rate, Some(0.0));
    assert_eq!(metrics.metrics().attempted_samples, Some(0));
    for _ in 0..19 {
        metrics.add(&RoundMetrics {
            outcome: Outcome::Passed,
            attempted: 1,
            latencies: vec![0],
        });
    }
    metrics.add(&RoundMetrics {
        outcome: Outcome::InsufficientEvidence,
        attempted: 1,
        latencies: vec![1000],
    });
    let actual = metrics.metrics();
    assert_eq!(actual.p95_latency_ms, Some(0));
    assert_eq!(actual.timed_success_samples, 20);
    assert_eq!(actual.completed, 20);
    assert_eq!(actual.passed, 19);
    assert_eq!(actual.insufficient_evidence, 1);
    assert_eq!(actual.latency_state, MetricState::Ready);
}

#[test]
fn query_is_bounded_and_exact() {
    let q = query();
    q.validate().unwrap();
    assert_eq!(
        q.dates()
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["2026-12-02", "2026-12-03"]
    );
    for change in 0..7 {
        let mut invalid = q.clone();
        match change {
            0 => {
                invalid.until =
                    invalid.from + chrono::Duration::days(31) + chrono::Duration::milliseconds(1)
            }
            1 => invalid.timezone = "local".into(),
            2 => invalid.limit = Some(101),
            3 => invalid.after = Some(-1),
            4 => {
                invalid.channel_id = Some("site".into());
                invalid.unknown_channel = true;
            }
            5 => invalid.date = Some("2026-12-01".parse().unwrap()),
            _ => invalid.model = "model\n".into(),
        }
        assert_eq!(invalid.validate(), Err(Error::Invalid));
    }
    let mut value = serde_json::to_value(&q).unwrap();
    value["channel_name"] = json!("not-an-id");
    assert!(serde_json::from_value::<ComparisonQuery>(value).is_err());
}

fn record(id: i64, channel: &str, group: &str, outcome: Outcome) -> Record {
    let q = query();
    Record {
        id,
        job_id: format!("job-{id}"),
        round: 1,
        recorded_at: q.from + Duration::hours(1),
        binding: ModelBinding {
            line_id: format!("line-{group}"),
            group_id: group.into(),
            request_model: "alias".into(),
            expected_model: "model".into(),
            mapping_version: "1".into(),
        },
        source: Source::ProtocolFixture,
        channel_id: Some(channel.into()),
        channel_name: Some("相同显示名".into()),
        group_id: Some(group.into()),
        group_name: Some("相同组名".into()),
        evidence: json!({"executor_version":"executor-v1","checks":[{
            "kind":"availability","check_version":"1","sample_bank_version":"bank-v1",
            "outcome":outcome,"reason":"measured","statistics":{"attempted":1},
            "samples":[{"sample_id":format!("s-{id}"),"request_attempted":true,
                "outcome":outcome,"http_status":200,"request_started_at_ms":100,
                "request_ended_at_ms":100,"latency_ms":0}]
        }]}),
    }
}

#[test]
fn groups_daily_and_pages_keep_the_same_full_denominator() {
    let make = || {
        (1..=11)
            .map(|id| {
                Some(record(
                    id,
                    "cedar",
                    if id <= 6 { "pro" } else { "default" },
                    if id <= 6 {
                        Outcome::Failed
                    } else if id <= 10 {
                        Outcome::Passed
                    } else {
                        Outcome::InsufficientEvidence
                    },
                ))
            })
            .collect()
    };
    let mut q = query();
    q.channel_id = Some("cedar".into());
    q.date = Some("2026-12-02".parse().unwrap());
    q.limit = Some(2);
    let first = build("plan", &q, make(), q.until).unwrap();
    let metrics = &first["channels"][0]["summary"];
    assert_eq!(metrics["passed"], 4);
    assert_eq!(metrics["completed"], 10);
    assert_eq!(metrics["pass_rate"], 0.4);
    assert_eq!(metrics["attempted_samples"], 11);
    assert_eq!(metrics["insufficient_evidence"], 1);
    let pro = first["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["group_id"] == "pro")
        .unwrap();
    assert_eq!(pro["summary"]["pass_rate"], 0.0);
    assert_eq!(pro["summary"]["completed"], 6);
    assert_eq!(first["ranking"]["pass_rate"], json!(["cedar"]));
    assert_eq!(
        first["channels"][0]["daily"][1]["summary"]["attempted_samples"],
        Value::Null
    );
    assert_eq!(
        first["channels"][0]["daily"][1]["summary"]["pass_rate_state"],
        "no_data"
    );
    assert_eq!(first["evidence"]["total"], 11);
    assert_eq!(first["evidence"]["returned"], 2);
    assert_eq!(first["evidence"]["next_after"], 2);
    q.after = Some(10);
    let last = build("plan", &q, make(), q.until).unwrap();
    assert_eq!(last["channels"], first["channels"]);
    assert_eq!(last["groups"], first["groups"]);
    assert_eq!(last["evidence"]["items"][0]["id"], 11);
    assert_eq!(last["evidence"]["returned"], 1);
    assert_eq!(last["evidence"]["has_more"], false);
    assert!(last["evidence"]["next_after"].is_null());
    q.after = Some(i64::MAX);
    let empty = build("plan", &q, make(), q.until).unwrap();
    assert_eq!(empty["evidence"]["total"], 11);
    assert_eq!(empty["evidence"]["items"], json!([]));
    assert_eq!(empty["channels"], first["channels"]);
}

#[test]
fn exact_ids_dates_and_unknown_channel_do_not_merge_by_name() {
    let make = || {
        let a = record(1, "site-a", "g-a", Outcome::Passed);
        let mut b = record(2, "site-b", "g-b", Outcome::Failed);
        b.recorded_at = query().from + Duration::days(1);
        let mut unknown = record(3, "unused", "unused", Outcome::NotConfigured);
        unknown.channel_id = None;
        unknown.channel_name = None;
        unknown.group_id = None;
        unknown.group_name = None;
        vec![Some(a), Some(b), Some(unknown)]
    };
    let mut q = query();
    q.date = Some("2026-12-02".parse().unwrap());
    let result = build("plan", &q, make(), q.until).unwrap();
    assert_eq!(result["channels"].as_array().unwrap().len(), 3);
    assert_eq!(result["groups"].as_array().unwrap().len(), 2);
    assert_eq!(result["evidence"]["total"], 2);
    assert_eq!(result["ranking"]["pass_rate"], json!([]));
    assert_eq!(
        result["ranking"]["attempted_samples"],
        json!(["site-a", "site-b"])
    );
    for id in ["SITE-A", "site", "相同显示名", "site%"] {
        q.channel_id = Some(id.into());
        assert_eq!(
            build("plan", &q, make(), q.until).unwrap()["evidence"]["total"],
            0
        );
    }
    q.channel_id = None;
    q.unknown_channel = true;
    let unknown = build("plan", &q, make(), q.until).unwrap();
    assert_eq!(unknown["evidence"]["total"], 1);
    assert!(unknown["groups"][0]["channel_id"].is_null());
}

#[test]
fn exclusions_are_disjoint_and_missing_checks_or_versions_never_pass() {
    let q = query();
    let mut records = vec![None];
    for id in 1..=8 {
        let mut row = record(id, "site", "group", Outcome::Passed);
        match id {
            1 => row.binding.expected_model = "MODEL".into(),
            2 => row.source = Source::Simulation,
            3 => row.binding.mapping_version = "2".into(),
            4 => row.evidence["executor_version"] = json!("new"),
            5 => row.evidence["checks"][0]["check_version"] = json!("new"),
            6 => row.evidence["checks"][0]["sample_bank_version"] = json!("new"),
            7 => row.evidence["checks"] = json!([]),
            _ => row.evidence["checks"][0]["samples"] = json!([]),
        }
        records.push(Some(row));
    }
    let result = build("plan", &q, records, q.until).unwrap();
    assert_eq!(
        result["coverage"]["excluded"],
        json!({"invalid_identity":1,"other_model":1,
        "other_source":1,"other_version":4,"missing_check":1,"invalid_evidence":1})
    );
    assert_eq!(result["coverage"]["included_rounds"], 0);
    assert_eq!(
        result["channels"][0]["summary"]["attempted_samples"],
        Value::Null
    );
}

#[test]
fn only_selected_check_real_success_timings_enter_p95() {
    let mut row = record(1, "site", "group", Outcome::Passed);
    let original = row.evidence["checks"][0]["samples"][0].clone();
    let samples: Vec<_> = (0..6)
        .map(|i| {
            let mut sample = original.clone();
            sample["sample_id"] = json!(format!("sample-{i}"));
            sample["latency_ms"] = json!(i * 100);
            match i {
                0 => {}
                1 => sample["outcome"] = json!("failed"),
                2 => sample["request_attempted"] = json!(false),
                3 => sample["http_status"] = json!(500),
                4 => sample["request_ended_at_ms"] = json!(99),
                _ => sample["request_started_at_ms"] = Value::Null,
            }
            sample
        })
        .collect();
    row.evidence["checks"][0]["samples"] = json!(samples);
    row.evidence["checks"][0]["statistics"]["attempted"] = json!(5);
    let mut other = row.evidence["checks"][0].clone();
    other["kind"] = json!("candy");
    row.evidence["checks"].as_array_mut().unwrap().push(other);
    let q = query();
    let result = build("plan", &q, vec![Some(row)], q.until).unwrap();
    let metrics = &result["channels"][0]["summary"];
    assert_eq!(metrics["attempted_samples"], 5);
    assert_eq!(metrics["timed_success_samples"], 1);
    assert_eq!(metrics["p95_latency_ms"], 0);
    assert_eq!(metrics["latency_state"], "low_sample");
}

#[test]
fn oversized_windows_rows_and_duplicate_samples_fail_closed() {
    let q = query();
    let too_many = std::iter::repeat_with(|| None)
        .take(MAX_ROUNDS + 1)
        .collect();
    assert_eq!(build("plan", &q, too_many, q.until), Err(Error::Invalid));
    for mode in 0..3 {
        let mut row = record(1, "site", "group", Outcome::Passed);
        let sample = row.evidence["checks"][0]["samples"][0].clone();
        match mode {
            0 => row.evidence["checks"][0]["samples"] = json!([sample.clone(), sample]),
            1 => row.evidence["checks"][0]["samples"] = json!(vec![sample; 33]),
            _ => row.evidence["checks"][0]["samples"][0]["request_attempted"] = Value::Null,
        }
        let result = build("plan", &q, vec![Some(row)], q.until).unwrap();
        assert_eq!(result["coverage"]["excluded"]["invalid_evidence"], 1);
        assert_eq!(result["coverage"]["included_rounds"], 0);
    }
}

#[test]
fn all_noncompleted_outcomes_stay_separate_and_no_drill_means_no_evidence() {
    let outcomes = [
        Outcome::InsufficientEvidence,
        Outcome::NotApplicable,
        Outcome::NotConfigured,
        Outcome::BudgetExhausted,
    ];
    let q = query();
    let records = outcomes
        .into_iter()
        .enumerate()
        .map(|(i, outcome)| Some(record(i as i64 + 1, "site", "group", outcome)))
        .collect();
    let result = build("plan", &q, records, q.until).unwrap();
    let summary = &result["channels"][0]["summary"];
    for field in [
        "insufficient_evidence",
        "not_applicable",
        "not_configured",
        "budget_exhausted",
    ] {
        assert_eq!(summary[field], 1);
    }
    assert_eq!(summary["completed"], 0);
    assert_eq!(summary["pass_rate"], Value::Null);
    assert_eq!(result["groups"], json!([]));
    assert_eq!(result["evidence"]["items"], json!([]));
}

#[test]
fn channel_p95_pools_unequal_group_samples_instead_of_group_percentiles() {
    let mut many = record(1, "site", "many", Outcome::Passed);
    let template = many.evidence["checks"][0]["samples"][0].clone();
    many.evidence["checks"][0]["samples"] = json!(
        (0..19)
            .map(|index| {
                let mut sample = template.clone();
                sample["sample_id"] = json!(format!("many-{index}"));
                sample
            })
            .collect::<Vec<_>>()
    );
    many.evidence["checks"][0]["statistics"]["attempted"] = json!(19);
    let mut one = record(2, "site", "one", Outcome::Passed);
    one.evidence["checks"][0]["samples"][0]["latency_ms"] = json!(1000);
    one.evidence["checks"][0]["samples"][0]["request_ended_at_ms"] = json!(1100);
    let mut q = query();
    q.channel_id = Some("site".into());
    let result = build("plan", &q, vec![Some(many), Some(one)], q.until).unwrap();
    assert_eq!(result["channels"][0]["summary"]["p95_latency_ms"], 0);
    assert_eq!(
        result["channels"][0]["summary"]["timed_success_samples"],
        20
    );
    assert_eq!(result["channels"][0]["summary"]["attempted_samples"], 20);
    assert_eq!(result["groups"][0]["summary"]["p95_latency_ms"], 0);
    assert_eq!(result["groups"][1]["summary"]["p95_latency_ms"], 1000);
    assert_eq!(result["ranking"]["p95_latency_ms"], json!(["site"]));
    assert_eq!(result["ranking"]["pass_rate"], json!([]));
}
