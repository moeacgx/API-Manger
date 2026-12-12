use std::io::{self, Cursor, Read};

use api_manger_traffic::{Window, newapi::*};
use serde_json::{Value, json};

const FIXTURE: &str = include_str!("fixtures/newapi-16e54faa-stability.json");

fn request() -> StabilityRequest {
    StabilityRequest::new(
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
    .unwrap()
}

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

fn read(value: &Value) -> Result<ReadOutcome, ReadError> {
    let body = serde_json::to_vec(value).unwrap();
    decode_stability(
        &request(),
        ReadResponse {
            status: 200,
            decoded_length: Some(body.len() as u64),
            body: Cursor::new(body),
        },
        1210,
        60,
    )
}

fn observed(value: &Value) -> Observation {
    match read(value).unwrap() {
        ReadOutcome::Observed(o) => *o,
        other => panic!("应为观察数据：{other:?}"),
    }
}

#[test]
fn actual_dto_fixture_keeps_all_denominators_and_usage_without_promoting() {
    let o = observed(&fixture());
    assert_eq!(o.metrics.channel_attempt_count, 20);
    assert_eq!(o.metrics.attempt_eligible_count, 20);
    assert_eq!(o.metrics.quality_eligible_count, 20);
    assert_eq!(o.metrics.upstream_status_sample_count, 20);
    assert_eq!(o.metrics.latency_sample_count, 20);
    assert_eq!(o.metrics.ttft_sample_count, 0);
    assert_eq!(o.metrics.avg_latency_ms, Some(100.0));
    assert_eq!(o.metrics.total_tokens, 150);
    assert_eq!(o.metrics.charged_quota, 1000);
    assert_eq!(o.metrics.charged_micro_usd, 2000);
    assert_eq!(
        o.reasons,
        vec![
            ObservationReason::NonAtomicAggregates,
            ObservationReason::NoTargetClosureWatermark,
            ObservationReason::FiltersNotEchoed,
            ObservationReason::UpstreamOriginNotReported
        ]
    );
}

#[test]
fn request_uses_real_plural_filters_full_hashes_and_one_fixed_window() {
    let request = request();
    assert_eq!(request.method(), "GET");
    assert_eq!(request.route(), "/api/channel-analytics/stability");
    let relative = request.relative_target();
    assert!(relative.contains("groups=Paid%2B%E7%BB%84"));
    let query: std::collections::BTreeMap<_, _> =
        url::form_urlencoded::parse(relative.split_once('?').unwrap().1.as_bytes())
            .into_owned()
            .collect();
    for (key, value) in [
        ("channel_ids", "7"),
        ("groups", "Paid+组"),
        ("dimension", "group_channel_model"),
        ("model_dimension", "requested"),
        ("data_origin", "live"),
        ("traffic_source", "relay"),
        ("windows", "300"),
        ("end_timestamp", "1200"),
        ("granularity", "5m"),
        ("page", "1"),
        ("page_size", "1"),
    ] {
        assert_eq!(query.get(key).map(String::as_str), Some(value));
    }
    // 独立固定夹具中的模型完整哈希，不从请求生成期望值。
    assert_eq!(
        query["requested_model_hashes"],
        fixture()["data"]["items"][0]["model_hash"]
            .as_str()
            .unwrap()
    );
    assert_eq!(
        query["upstream_model_hashes"],
        "0589381fe7bc64f058e7c14cb82ffa9be2624d3dee6e127805ecffcddc1af636"
    );
    assert!(!query.contains_key("requested_models"));
    assert!(!query.contains_key("upstream_models"));
    assert!(!query.contains_key("metric_scope"));
    let lower = StabilityRequest::new(
        7,
        "Paid+组",
        "model,a",
        "Up/Model?B",
        ("5m", 300),
        Window {
            start: 900,
            end: 1200,
        },
        1210,
    )
    .unwrap();
    assert_ne!(request.relative_target(), lower.relative_target());
}

#[test]
fn unrepresentable_group_and_invalid_window_never_reach_transport() {
    for group in ["A,B", " Paid", "Paid ", &"g".repeat(65)] {
        assert!(matches!(
            StabilityRequest::new(
                7,
                group,
                "a",
                "b",
                ("5m", 300),
                Window {
                    start: 900,
                    end: 1200
                },
                1210
            ),
            Err(ReadError::UnrepresentableGroup)
        ));
    }
    for (channel, group, model) in [(0, "g", "m"), (7, "", "m"), (7, "g", ""), (7, "g", "m\n")] {
        assert!(matches!(
            StabilityRequest::new(
                channel,
                group,
                model,
                "b",
                ("5m", 300),
                Window {
                    start: 900,
                    end: 1200
                },
                1210
            ),
            Err(ReadError::InvalidTarget)
        ));
    }
    for window in [
        Window {
            start: 901,
            end: 1200,
        },
        Window {
            start: 900,
            end: 1201,
        },
        Window {
            start: 1200,
            end: 900,
        },
        Window {
            start: 900,
            end: 1500,
        },
    ] {
        assert!(matches!(
            StabilityRequest::new(7, "g", "a", "b", ("5m", 300), window, 1210),
            Err(ReadError::InvalidWindow)
        ));
    }
    assert_eq!(
        read_stability(&mut DisabledClient, &request(), 1210, 60),
        Err(ReadError::Disabled)
    );
}

#[test]
fn exact_hash_channel_and_group_reject_siblings_even_when_names_match() {
    for (field, value) in [
        ("channel_id", json!(8)),
        ("group", json!("paid+组")),
        ("model_hash", json!("b".repeat(64))),
    ] {
        let mut v = fixture();
        v["data"]["items"][0][field] = value;
        assert_eq!(read(&v), Err(ReadError::TargetMismatch));
    }
    let mut v = fixture();
    v["data"]["items"][0]["channel_name"] = json!("不能用于匹配的名称");
    assert!(matches!(read(&v), Ok(ReadOutcome::Observed(_))));
}

#[test]
fn total_is_authoritative_no_page_scan_to_find_a_match() {
    let mut v = fixture();
    v["data"]["total"] = json!(2);
    assert_eq!(read(&v), Err(ReadError::Ambiguous));
    v = fixture();
    let item = v["data"]["items"][0].clone();
    v["data"]["items"].as_array_mut().unwrap().push(item);
    assert_eq!(read(&v), Err(ReadError::Ambiguous));
    v = fixture();
    v["data"]["items"] = json!([]);
    assert_eq!(read(&v), Err(ReadError::MissingData));
    v["data"]["total"] = json!(0);
    assert!(matches!(read(&v), Ok(ReadOutcome::NoMatchingRow { .. })));
}

#[test]
fn absent_counts_are_missing_data_never_zero() {
    for field in [
        "channel_attempt_count",
        "upstream_429_count",
        "upstream_status_sample_count",
        "latency_sample_count",
        "charged_micro_usd",
    ] {
        let mut v = fixture();
        v["data"]["items"][0]["windows"][0]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert_eq!(read(&v), Err(ReadError::MissingData), "{field}");
    }
    for field in [
        "partial",
        "last_flushed_at",
        "data_start_ts",
        "dropped_failure_event_count",
    ] {
        let mut v = fixture();
        v["data"]["meta"].as_object_mut().unwrap().remove(field);
        assert_eq!(read(&v), Err(ReadError::MissingData), "{field}");
    }
}

#[test]
fn explicit_zero_samples_are_observation_not_empty_or_healthy() {
    let mut v = fixture();
    let w = v["data"]["items"][0]["windows"][0].as_object_mut().unwrap();
    for (key, value) in w.iter_mut() {
        if key.ends_with("_count") && key != "minimum_sample_count" {
            *value = json!(0);
        }
        if key.ends_with("_rate") || key.starts_with("avg_") || key.starts_with("p95_") {
            *value = Value::Null;
        }
    }
    w.insert("sample_sufficient".into(), json!(false));
    let o = observed(&v);
    assert!(o.reasons.contains(&ObservationReason::NoSamples));
    assert_eq!(o.metrics.attempt_success_rate, None);
}

#[test]
fn cancellations_quality_status_and_latency_have_distinct_denominators() {
    let mut v = fixture();
    let w = &mut v["data"]["items"][0]["windows"][0];
    for (key, value) in [
        ("attempt_eligible_count", 18),
        ("client_cancelled_count", 2),
        ("attempt_success_count", 15),
        ("failure_count", 3),
        ("quality_eligible_count", 16),
        ("quality_success_count", 14),
        ("upstream_call_count", 25),
        ("upstream_status_sample_count", 23),
        ("upstream_429_count", 2),
        ("upstream_4xx_count", 2),
        ("http_error_count", 2),
        ("transport_error_count", 1),
        ("latency_sample_count", 19),
    ] {
        w[key] = json!(value);
    }
    let o = observed(&v);
    assert_eq!(
        (
            o.metrics.channel_attempt_count,
            o.metrics.attempt_eligible_count,
            o.metrics.quality_eligible_count
        ),
        (20, 18, 16)
    );
    assert_eq!(
        (
            o.metrics.upstream_429_count,
            o.metrics.upstream_status_sample_count,
            o.metrics.upstream_call_count
        ),
        (2, 23, 25)
    );
    assert!(o.reasons.contains(&ObservationReason::MissingStatus));
    assert!(o.reasons.contains(&ObservationReason::MissingLatency));
    assert_eq!(o.metrics.transport_error_count, 1);
}

#[test]
fn quality_source_watermark_and_freshness_reasons_remain_independent() {
    for (field, value, reason) in [
        ("partial", json!(true), ObservationReason::Partial),
        (
            "runtime_pending_batch_count",
            json!(1),
            ObservationReason::PendingFlush,
        ),
        (
            "runtime_flush_failure_count",
            json!(1),
            ObservationReason::FlushFailure,
        ),
        (
            "last_flushed_at",
            json!(1199),
            ObservationReason::WatermarkLag,
        ),
        (
            "data_end_ts",
            json!(1199),
            ObservationReason::CoverageInsufficient,
        ),
        (
            "reliable_from_ts",
            json!(1000),
            ObservationReason::CoverageInsufficient,
        ),
        (
            "uncovered_channel_types",
            json!([1]),
            ObservationReason::CoverageInsufficient,
        ),
        (
            "dropped_metric_event_count",
            json!(1),
            ObservationReason::DataLoss,
        ),
        (
            "dimension_hash_collision_count",
            json!(1),
            ObservationReason::DataLoss,
        ),
        (
            "last_flushed_at",
            json!(1211),
            ObservationReason::UnknownTimestamp,
        ),
    ] {
        let mut v = fixture();
        v["data"]["meta"][field] = value;
        assert!(observed(&v).reasons.contains(&reason), "{field}");
    }
    let mut v = fixture();
    v["data"]["items"][0]["windows"][0]["live_event_count"] = json!(19);
    assert!(
        observed(&v)
            .reasons
            .contains(&ObservationReason::UnknownSource)
    );
    v["data"]["items"][0]["windows"][0]["legacy_event_count"] = json!(1);
    assert!(
        observed(&v)
            .reasons
            .contains(&ObservationReason::LegacyBackfill)
    );
    v = fixture();
    v["data"]["items"][0]["windows"][0]["quality_eligible_count"] = json!(9);
    v["data"]["items"][0]["windows"][0]["quality_success_count"] = json!(9);
    v["data"]["items"][0]["windows"][0]["sample_sufficient"] = json!(false);
    assert!(observed(&v).reasons.contains(&ObservationReason::LowVolume));
    let result = decode_stability(
        &request(),
        ReadResponse {
            status: 200,
            decoded_length: None,
            body: FIXTURE.as_bytes(),
        },
        1500,
        60,
    )
    .unwrap();
    assert!(
        matches!(result,ReadOutcome::Observed(o) if o.reasons.contains(&ObservationReason::Stale))
    );
}

#[test]
fn wrong_bucket_or_window_is_rejected_not_silently_realigned() {
    for field in ["start_timestamp", "end_timestamp", "window_seconds"] {
        let mut v = fixture();
        v["data"]["items"][0]["windows"][0][field] = json!(1234);
        assert_eq!(read(&v), Err(ReadError::WindowMismatch));
    }
    for (field, value) in [
        ("bucket_level", json!("1m")),
        ("bucket_seconds", json!(60)),
        ("generated_at", json!(1211)),
    ] {
        let mut v = fixture();
        v["data"]["meta"][field] = value;
        assert_eq!(read(&v), Err(ReadError::WindowMismatch));
    }
    let mut v = fixture();
    v["data"]["items"][0]["windows"] = json!([]);
    assert_eq!(read(&v), Err(ReadError::WindowMismatch));
}

struct MustNotRead;
impl Read for MustNotRead {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("不得读取错误体")
    }
}

#[test]
fn errors_do_not_read_or_disclose_response_identity() {
    for (status, error) in [
        (401, ReadError::Unauthorized),
        (403, ReadError::Forbidden),
        (302, ReadError::RedirectRejected),
        (500, ReadError::HttpStatus(500)),
    ] {
        assert_eq!(
            decode_stability(
                &request(),
                ReadResponse {
                    status,
                    decoded_length: None,
                    body: MustNotRead
                },
                1210,
                60
            ),
            Err(error)
        );
    }
    let v = json!({"success":false,"message":"SECRET_IDENTITY","data":{"private":"SECRET_BODY"}});
    assert_eq!(read(&v), Err(ReadError::RemoteRejected));
    assert!(!format!("{:?}", read(&v)).contains("SECRET"));
    let mut v = fixture();
    v["data"]["items"][0]["channel_name"] = json!("SECRET_IDENTITY");
    v["data"]["instance_id"] = json!("SECRET_IDENTITY");
    v["data"]["permit"] = json!(true);
    assert!(!format!("{:?}", observed(&v)).contains("SECRET"));
}

#[test]
fn size_truncation_malformed_and_missing_data_are_distinct() {
    for (body, length, error) in [
        (
            vec![b' '; MAX_RESPONSE_BYTES + 1],
            None,
            ReadError::TooLarge,
        ),
        (b"{\"success\":".to_vec(), None, ReadError::Truncated),
        (b"not-json SECRET".to_vec(), None, ReadError::Malformed),
        (FIXTURE.as_bytes().to_vec(), Some(1), ReadError::Truncated),
        (b"{\"success\":true}".to_vec(), None, ReadError::MissingData),
    ] {
        assert_eq!(
            decode_stability(
                &request(),
                ReadResponse {
                    status: 200,
                    decoded_length: length,
                    body: Cursor::new(body)
                },
                1210,
                60
            ),
            Err(error)
        );
    }
    assert_eq!(
        decode_stability(
            &request(),
            ReadResponse {
                status: 200,
                decoded_length: Some(MAX_RESPONSE_BYTES as u64 + 1),
                body: MustNotRead
            },
            1210,
            60
        ),
        Err(ReadError::TooLarge)
    );
    let mut v = fixture();
    v["data"]["items"][0]["channel_name"] = json!("x".repeat(MAX_FIELD_BYTES + 1));
    assert_eq!(read(&v), Err(ReadError::FieldTooLarge));
    let mut v = fixture();
    v["data"]["items"][0]["windows"][0]["upstream_429_count"] = json!(-1);
    assert_eq!(read(&v), Err(ReadError::Malformed));
    let mut v = fixture();
    v["data"]["items"][0]["windows"][0]["channel_attempt_count"] = json!(u64::MAX);
    assert_eq!(read(&v), Err(ReadError::InvalidMetrics));
}

struct FixtureClient {
    calls: usize,
}
impl ReadClient for FixtureClient {
    type Body = Cursor<Vec<u8>>;
    fn get(&mut self, request: &StabilityRequest) -> Result<ReadResponse<Self::Body>, ReadError> {
        self.calls += 1;
        assert_eq!(request.method(), "GET");
        let mut v = fixture();
        v["data"]["total"] = json!(2);
        Ok(ReadResponse {
            status: 200,
            decoded_length: None,
            body: Cursor::new(serde_json::to_vec(&v).unwrap()),
        })
    }
}

#[test]
fn callable_port_performs_exactly_one_read_and_never_falls_back() {
    let mut client = FixtureClient { calls: 0 };
    assert_eq!(
        read_stability(&mut client, &request(), 1210, 60),
        Err(ReadError::Ambiguous)
    );
    assert_eq!(client.calls, 1);
}

#[test]
fn backfill_progress_is_retained_but_free_text_never_is() {
    let mut v = fixture();
    v["data"]["meta"]["backfill"] = json!({"status":"running","backfill_start_ts":300,
        "live_cutover_ts":900,"total_rows":20,"scanned_rows":10,"converted_rows":8,
        "skipped_rows":2,"metric_bucket_count":2,"failure_event_count":1,
        "last_error":"SECRET_IDENTITY","updated_at":1200,"completed_at":0});
    let o = observed(&v);
    assert_eq!(
        o.metadata.backfill.as_ref().unwrap().status,
        BackfillStatus::Running
    );
    assert!(!o.reasons.contains(&ObservationReason::LegacyBackfill));
    assert!(!o.coverage.complete);
    assert!(!format!("{o:?}").contains("SECRET"));
    v["data"]["meta"]["backfill"]["status"] = json!("SECRET_IDENTITY");
    assert_eq!(
        observed(&v).metadata.backfill.unwrap().status,
        BackfillStatus::Unknown
    );
}

#[test]
fn contradictory_reported_rates_are_visible_but_never_recomputed_over_the_wire() {
    let mut v = fixture();
    v["data"]["items"][0]["windows"][0]["attempt_success_rate"] = json!(0.5);
    let o = observed(&v);
    assert!(o.reasons.contains(&ObservationReason::ReportedRateMismatch));
    assert_eq!(o.metrics.attempt_success_rate, Some(0.5));
    assert_eq!(o.metrics.attempt_success_count, 20);
    assert!(!o.coverage.complete);
}

struct FailingBody(io::ErrorKind);
impl Read for FailingBody {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(self.0, "SECRET_BODY"))
    }
}

#[test]
fn interrupted_reads_are_not_missing_data_and_never_include_io_messages() {
    for (kind, want) in [
        (io::ErrorKind::UnexpectedEof, ReadError::Truncated),
        (io::ErrorKind::TimedOut, ReadError::Timeout),
        (io::ErrorKind::ConnectionReset, ReadError::Transport),
    ] {
        let result = decode_stability(
            &request(),
            ReadResponse {
                status: 200,
                decoded_length: None,
                body: FailingBody(kind),
            },
            1210,
            60,
        );
        assert_eq!(result, Err(want));
        assert!(!format!("{result:?}").contains("SECRET"));
    }
}

#[test]
fn reader_is_capped_even_when_length_is_absent_or_false() {
    let mut reader = io::repeat(b'x');
    assert_eq!(
        decode_stability(
            &request(),
            ReadResponse {
                status: 200,
                decoded_length: None,
                body: (&mut reader).take(100_000)
            },
            1210,
            60
        ),
        Err(ReadError::TooLarge)
    );
    let duplicate = FIXTURE.replacen("\"total\":  1", "\"total\": 1, \"total\": 1", 1);
    assert_eq!(
        decode_stability(
            &request(),
            ReadResponse {
                status: 200,
                decoded_length: None,
                body: duplicate.as_bytes()
            },
            1210,
            60
        ),
        Err(ReadError::Malformed)
    );
}
