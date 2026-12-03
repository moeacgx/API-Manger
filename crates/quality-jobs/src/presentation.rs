//! 浏览器展示白名单。内部登记、授权、凭据和费用口径不作为 DTO 序列化。
use crate::domain::TargetSnapshot;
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
                result["samples"] = Value::Array(
                    check["samples"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .take(32)
                        .map(|sample| {
                            fields(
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
                            )
                        })
                        .collect(),
                );
                result
            })
            .collect(),
    );
    projected
}
