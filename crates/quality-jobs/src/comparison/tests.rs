use super::*;
use api_manger_quality::Reason;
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
        speed_checks: Vec::new(),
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
fn output_speed_uses_full_weighted_scope_and_independent_timing_observations() {
    let make = || {
        (1..=10).map(|id| {
            let mut row = record(id,"cedar","group",Outcome::Passed);
            let sample = &mut row.evidence["checks"][0]["samples"][0];
            let (duration, tokens, first, last, post) = match id {
                1 => (100, Some(10), 0, 50, Some(8)),
                2 => (400, Some(20), 100, 300, None),
                3 => (90, None, 8, 18, None),
                4 => (0, Some(0), 0, 0, None),
                _ => (50, Some(2), 20, 10, None),
            };
            if id <= 4 || id == 8 {
                sample["output_performance"] = json!({"version":1,"mode":"text_stream",
                    "output_token_source":tokens.map(|_| "completion_tokens"), "output_tokens":tokens,
                    "request_duration_ms":duration,"first_text_ms":first,"last_text_ms":last,
                    "post_first_output_tokens":post,"first_preview_ms":null,"final_image_ms":null});
            }
            if id >= 9 {
                let (mode, source) = if id == 9 {
                    ("text_stream", "output_tokens")
                } else {
                    ("text_final", "completion_tokens")
                };
                sample["output_performance"] = json!({"version":1,"mode":mode,
                    "output_token_source":source,"output_tokens":30,"request_duration_ms":10,
                    "first_text_ms":null,"last_text_ms":null,"post_first_output_tokens":null,
                    "first_preview_ms":null,"final_image_ms":null});
            }
            if id == 6 { sample["outcome"] = json!(Outcome::Failed); }
            if id == 7 {
                sample["request_attempted"] = json!(false);
                row.evidence["checks"][0]["statistics"]["attempted"] = json!(0);
            }
            row.speed_checks = read_speed_checks(&row.evidence);
            Some(row)
        }).collect()
    };
    let mut q = query();
    q.channel_id = Some("cedar".into());
    q.date = Some("2026-12-02".parse().unwrap());
    q.limit = Some(2);
    let first = build("plan", &q, make(), q.until).unwrap();
    q.after = Some(2);
    let second = build("plan", &q, make(), q.until).unwrap();
    let speed = &first["channels"][0]["summary"]["output_speed"];
    assert_eq!(*speed, second["channels"][0]["summary"]["output_speed"]);
    assert_eq!(
        *speed,
        first["channels"][0]["daily"][0]["summary"]["output_speed"]
    );
    assert_eq!(*speed, second["groups"][0]["summary"]["output_speed"]);
    assert_eq!(
        speed["excluded"],
        json!({"historical":1,"missing_usage":1,"zero_duration":1,
        "failed":1,"not_applicable":1,"invalid":1})
    );
    let buckets = speed["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 4);
    let used = buckets
        .iter()
        .find(|b| b["mode"] == "text_stream" && b["output_token_source"] == "completion_tokens")
        .unwrap();
    assert_eq!(
        used["request"],
        json!({"samples":2,"tokens":30,"duration_ms":500})
    );
    assert_eq!(
        used["post_first"],
        json!({"samples":1,"tokens":8,"duration_ms":50})
    );
    assert_eq!(used["first_text"], json!({"samples":3,"p95_ms":100}));
    for separate in buckets.iter().filter(|bucket| {
        bucket["mode"] == "text_final" || bucket["output_token_source"] == "output_tokens"
    }) {
        assert_eq!(
            separate["request"],
            json!({"samples":1,"tokens":30,"duration_ms":10})
        );
        assert_eq!(separate["first_text"], json!({"samples":0,"p95_ms":null}));
    }
    let no_usage = &second["evidence"]["items"][0]["summary"]["output_speed"]["buckets"][0];
    assert_eq!(no_usage["output_token_source"], Value::Null);
    assert_eq!(no_usage["first_text"], json!({"samples":1,"p95_ms":8}));
    let zero = &second["evidence"]["items"][1]["summary"]["output_speed"]["buckets"][0];
    assert_eq!(zero["first_text"], json!({"samples":1,"p95_ms":0}));
    assert_eq!(zero["request"]["samples"], 0);
}

#[test]
fn output_speed_wire_projection_and_summary_agree_across_pages() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../apps/admin-web/src/components/quality/output-speed-wire.fixture.json"
    ))
    .unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    let mut q = query();
    q.check_kind = CheckKind::HtmlDrawing;
    q.channel_id = Some("cedar".into());
    q.limit = Some(6);
    let make = || {
        let mut rows: Vec<_> = cases.iter().enumerate().map(|(index, case)| {
            let mut row = record(index as i64 + 1, "cedar", "group", Outcome::InsufficientEvidence);
            let check = &mut row.evidence["checks"][0];
            check["kind"] = fixture["kind"].clone();
            let sample = &mut check["samples"][0];
            sample["reason"] = json!(Reason::ManualReviewRequired);
            if case["failed"] == true {
                sample["outcome"] = json!(Outcome::Failed);
                sample["http_status"] = Value::Null;
            }
            if let Some(patch) = case["patch"].as_object() {
                let mut raw = fixture["base"].as_object().unwrap().clone();
                raw.extend(patch.clone());
                if let Some(key) = case["remove"].as_str() {
                    raw.remove(key);
                }
                sample["output_performance"] = Value::Object(raw);
            }
            row.speed_checks = read_speed_checks(&row.evidence);
            let snapshot = serde_json::from_value(json!({
                "binding":row.binding,"source":row.source,"site_id":"fixture","site_version":1,
                "line_version":1,"classification_version":1,"authorization_version":1,
                "quote_id":"fixture","registration_version":1,"authorized":true,"periodic_allowed":true,
                "validator_configured":true,"credential_ready":true,"request_token_ceiling":100,
                "request_cost_micros_cny":0,"billing_version":"fixture","expires_at":row.recorded_at,
            })).unwrap();
            row.evidence = crate::presentation::evidence(&row.evidence, &snapshot);
            Some(row)
        }).collect();
        rows.push(None);
        let mut other = record(99, "cedar", "group", Outcome::Passed);
        other.binding.expected_model = "another-model".into();
        rows.push(Some(other));
        rows
    };
    let first = build("plan", &q, make(), q.until).unwrap();
    q.after = first["evidence"]["next_after"].as_i64();
    assert_eq!(q.after, Some(6));
    let second = build("plan", &q, make(), q.until).unwrap();
    for (case, row) in cases.iter().zip(
        [&first, &second]
            .into_iter()
            .flat_map(|page| page["evidence"]["items"].as_array().unwrap()),
    ) {
        let sample = &row["evidence"]["checks"][0]["samples"][0];
        let mut patched = fixture["base"].as_object().unwrap().clone();
        let expected = match case["projected"].as_str().unwrap() {
            "invalid" => json!("invalid"),
            "patched" => {
                patched.extend(case["patch"].as_object().unwrap().clone());
                Value::Object(patched)
            }
            "base" => fixture["base"].clone(),
            "historical" => {
                assert!(sample.get("output_performance").is_none());
                Value::Null
            }
            variant => panic!("unknown fixture variant: {variant}"),
        };
        assert_eq!(sample["output_performance"], expected, "row {}", row["id"]);
        let excluded = row["summary"]["output_speed"]["excluded"]
            .as_object()
            .unwrap();
        for (name, count) in excluded {
            assert_eq!(
                *count,
                json!(usize::from(case["exclusion"].as_str() == Some(name)))
            );
        }
    }
    for page in [&first, &second] {
        assert_eq!(page["evidence"]["total"], cases.len());
        assert_eq!(
            page["channels"][0]["summary"]["output_speed"],
            fixture["outputSpeed"]
        );
        assert_eq!(
            page["channels"][0]["daily"][0]["summary"]["output_speed"],
            fixture["outputSpeed"]
        );
        assert_eq!(
            page["groups"][0]["summary"]["output_speed"],
            fixture["outputSpeed"]
        );
    }
}

#[test]
fn output_speed_cumulative_limits_match_round_display_fixture() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../apps/admin-web/src/components/quality/output-speed-wire.fixture.json"
    ))
    .unwrap();
    let mut query = query();
    query.check_kind = CheckKind::HtmlDrawing;
    query.channel_id = Some("cedar".into());
    for case in fixture["cumulativeCases"].as_array().unwrap() {
        let mut row = record(1, "cedar", "group", Outcome::InsufficientEvidence);
        let check = &mut row.evidence["checks"][0];
        check["kind"] = fixture["kind"].clone();
        let mut template = check["samples"][0].clone();
        template["reason"] = json!(Reason::ManualReviewRequired);
        let independent = json!({"output_token_source":"output_tokens"});
        let samples: Vec<_> = case["patches"]
            .as_array()
            .unwrap()
            .iter()
            .chain([&independent])
            .enumerate()
            .map(|(index, patch)| {
                let mut sample = template.clone();
                sample["sample_id"] = json!(format!("cumulative-{index}"));
                let mut raw = fixture["base"].as_object().unwrap().clone();
                raw.extend(patch.as_object().unwrap().clone());
                sample["output_performance"] = Value::Object(raw);
                sample
            })
            .collect();
        check["statistics"]["attempted"] = json!(samples.len());
        check["samples"] = json!(samples);
        row.speed_checks = read_speed_checks(&row.evidence);
        for speed in &row.speed_checks[0] {
            let mut single = output_speed::Accumulator::default();
            single.add(std::slice::from_ref(speed));
            let single = serde_json::to_value(single.summary()).unwrap();
            assert_eq!(
                single["buckets"][0]["request"]["samples"], 1,
                "{}",
                case["name"]
            );
        }
        let response = build("plan", &query, vec![Some(row)], query.until).unwrap();
        let channel = &response["channels"][0]["summary"]["output_speed"];
        let round = &response["evidence"]["items"][0]["summary"]["output_speed"];
        assert_eq!(channel, round, "{}", case["name"]);
        let primary = &round["buckets"][0];
        for field in ["request", "post_first", "first_text"] {
            assert_eq!(primary[field], case[field], "{}: {field}", case["name"]);
        }
        assert_eq!(
            round["excluded"]["invalid"], case["invalid"],
            "{}",
            case["name"]
        );
        let independent = &round["buckets"][1];
        assert_eq!(independent["output_token_source"], "output_tokens");
        assert_eq!(
            independent["request"],
            json!({"samples":1,"tokens":0,"duration_ms":2000})
        );
    }
}

#[test]
fn final_image_summary_records_only_final_timing_without_usage() {
    let mut query = query();
    query.check_kind = CheckKind::ImageGeneration;
    let mut row = record(1, "cedar", "group", Outcome::InsufficientEvidence);
    let check = &mut row.evidence["checks"][0];
    check["kind"] = json!(CheckKind::ImageGeneration);
    check["samples"][0]["reason"] = json!(Reason::ManualReviewRequired);
    check["samples"][0]["output_performance"] = json!({"version":1,"mode":"image_final",
        "request_duration_ms":120,"final_image_ms":95,"first_preview_ms":null,
        "first_text_ms":null,"last_text_ms":null,"post_first_output_tokens":null,
        "output_tokens":null,"output_token_source":null});
    row.speed_checks = read_speed_checks(&row.evidence);
    let result = build("plan", &query, vec![Some(row)], query.until).unwrap();
    let bucket = &result["channels"][0]["summary"]["output_speed"]["buckets"][0];
    assert_eq!(bucket["mode"], "image_final");
    assert_eq!(bucket["final_image"], json!({"samples":1,"p95_ms":95}));
    assert_eq!(bucket["first_preview"], json!({"samples":0,"p95_ms":null}));
    assert_eq!(bucket["first_text"], json!({"samples":0,"p95_ms":null}));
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
