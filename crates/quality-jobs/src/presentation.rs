//! 浏览器展示白名单。内部登记、授权、凭据和费用口径不作为 DTO 序列化。
use crate::domain::TargetSnapshot;
use crate::output_performance;
use api_manger_quality::CheckKind;
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) fn snapshot(snapshot: &TargetSnapshot) -> Value {
    json!({"binding":snapshot.binding,"source":snapshot.source,
        "registration_version":snapshot.registration_version,"expires_at":snapshot.expires_at})
}

fn fields(value: &Value, names: &[&str]) -> Value {
    Value::Object(
        names
            .iter()
            .filter_map(|name| value.get(*name).map(|v| ((*name).into(), v.clone())))
            .collect(),
    )
}

/// 即使旧版本曾写入额外调试字段，也不能经历史读取透传。
pub(crate) fn evidence(value: &Value, snapshot: &TargetSnapshot) -> Value {
    let mut projected = fields(
        value,
        &[
            "executor_version",
            "plan_key",
            "plan_version",
            "round",
            "started_at_ms",
            "ended_at_ms",
            "duration_ms",
            "maximum_duration_ms",
            "outcome",
            "requests_used",
            "qualifies_for_intake",
        ],
    );
    projected["binding"] = json!(snapshot.binding);
    projected["source"] = json!(snapshot.source);
    projected["checks"] = Value::Array(
        value["checks"]
            .as_array()
            .into_iter()
            .flatten()
            .take(7)
            .map(|check| {
                let kind = CheckKind::deserialize(&check["kind"]).ok();
                let mut result = fields(
                    check,
                    &[
                        "kind",
                        "check_version",
                        "sample_bank_version",
                        "required",
                        "outcome",
                        "reason",
                    ],
                );
                result["statistics"] = fields(
                    &check["statistics"],
                    &[
                        "attempted",
                        "successful",
                        "cache_fields_present",
                        "cache_hits",
                        "minimum_latency_ms",
                        "maximum_latency_ms",
                        "observation_ms",
                    ],
                );
                if let Some(fingerprint) = fingerprint(check, &snapshot.binding) {
                    result["statistics"]["fingerprint"] = fingerprint;
                }
                result["samples"] = Value::Array(
                    check["samples"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .take(32)
                        .map(|sample| {
                            let mut projected = fields(
                                sample,
                                &[
                                    "sample_id",
                                    "started_at_ms",
                                    "ended_at_ms",
                                    "latency_ms",
                                    "request_attempted",
                                    "request_started_at_ms",
                                    "request_ended_at_ms",
                                    "outcome",
                                    "reason",
                                    "http_status",
                                    "response_sha256",
                                    "cached_tokens",
                                    "prompt_tokens",
                                    "score",
                                ],
                            );
                            match output_performance::normalize(kind, &sample["output_performance"])
                            {
                                Ok(Some(performance)) => {
                                    projected["output_performance"] = json!(performance)
                                }
                                Ok(None) => {}
                                Err(_) => projected["output_performance"] = json!("invalid"),
                            }
                            projected
                        })
                        .collect(),
                );
                result
            })
            .collect(),
    );
    projected
}

fn fingerprint(check: &Value, binding: &api_manger_quality::ModelBinding) -> Option<Value> {
    let result: api_manger_quality::FingerprintEvidence =
        serde_json::from_value(check["statistics"]["fingerprint"].clone()).ok()?;
    if check["kind"] != "model_authenticity"
        || check["check_version"] != result.detector_version
        || check["sample_bank_version"] != result.reference_version
        || !result.valid_for(binding)
    {
        return None;
    }
    let samples = check["samples"].as_array()?;
    if result.sample_ids.iter().any(|id| {
        samples
            .iter()
            .filter(|s| s["sample_id"] == *id && s["request_attempted"] == true)
            .count()
            != 1
    }) {
        return None;
    }
    serde_json::to_value(result).ok()
}
#[cfg(test)]
mod fingerprint_tests {
    use super::*;
    use api_manger_quality::*;
    #[test]
    fn fingerprint_projection_is_bounded_exact_and_never_forwards_unknown_fields() {
        let binding = ModelBinding {
            line_id: "line".into(),
            group_id: "group".into(),
            request_model: "alias".into(),
            expected_model: "canonical".into(),
            mapping_version: "1".into(),
        };
        let ids: Vec<String> = (1..=3)
            .map(|i| format!("ModelAuthenticity-{:064x}", i))
            .collect();
        let f = FingerprintEvidence {
            binding: binding.clone(),
            outcome: Outcome::InsufficientEvidence,
            reason: Reason::RankedCandidatesOnly,
            detector_version: FINGERPRINT_CHECK_VERSION.into(),
            challenge_version: FINGERPRINT_CHALLENGE_VERSION.into(),
            reference_version: "bank-v1".into(),
            reference_bank_sha256: "a".repeat(64),
            reference_detector_sha256: "b".repeat(64),
            candidates: vec![FingerprintCandidate {
                model: "canonical".into(),
                rank: 1,
                score: 0.1,
                probability: None,
            }],
            used_samples: 3,
            sample_ids: ids.clone(),
        };
        let check = json!({"kind":"model_authenticity","check_version":FINGERPRINT_CHECK_VERSION,"sample_bank_version":"bank-v1","statistics":{"fingerprint":f},
            "samples":ids.iter().map(|id|json!({"sample_id":id,"request_attempted":true})).collect::<Vec<_>>()});
        assert!(fingerprint(&check, &binding).is_some());
        for field in ["raw", "line", "score", "ids", "kind", "version"] {
            let mut bad = check.clone();
            match field {
                "raw" => bad["statistics"]["fingerprint"]["raw_text"] = json!("sensitive"),
                "line" => bad["statistics"]["fingerprint"]["binding"]["line_id"] = json!("other"),
                "score" => {
                    bad["statistics"]["fingerprint"]["candidates"][0]["score"] = json!("secret")
                }
                "ids" => bad["samples"] = json!([]),
                "kind" => bad["kind"] = json!("candy"),
                _ => bad["sample_bank_version"] = json!("other"),
            }
            assert!(fingerprint(&bad, &binding).is_none(), "{field}");
        }
    }
}
