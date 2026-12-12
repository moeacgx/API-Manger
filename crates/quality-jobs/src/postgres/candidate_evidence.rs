use crate::domain::PlanSpec;
use api_manger_quality::{CheckKind, ModelBinding, Outcome};
use serde_json::Value;

pub(super) struct CandidateRound {
    pub number: i32,
    pub source: String,
    pub outcome: String,
    pub snapshot: Value,
    pub evidence: Value,
}

pub(super) fn eligible(
    spec: &PlanSpec,
    key: &str,
    version: i64,
    line: &str,
    snapshot: &Value,
    rounds: &[CandidateRound],
) -> bool {
    let Ok(binding) = serde_json::from_value::<ModelBinding>(snapshot["binding"].clone()) else {
        return false;
    };
    let mut selections = spec.selections.iter().filter(|s| s.line_id == line);
    let Some(selection) = selections.next() else {
        return false;
    };
    if selections.next().is_some()
        || selection.group_id != binding.group_id
        || binding.line_id != line
        || snapshot["source"] != "authorized_trial"
        || version <= 0
        || !(2..=20).contains(&spec.rounds)
        || rounds.len() != spec.rounds as usize
        || !selection.checks.iter().any(|c| c.required)
        || selection.checks.iter().enumerate().any(|(i, c)| {
            selection.checks[..i]
                .iter()
                .any(|previous| previous.kind == c.kind)
        })
    {
        return false;
    }
    let version = version.to_string();
    for (index, round) in rounds.iter().enumerate() {
        let data = &round.evidence;
        if round.number != index as i32 + 1
            || round.source != "authorized_trial"
            || round.outcome != "passed"
            || round.snapshot != *snapshot
            || data["binding"] != snapshot["binding"]
            || data["source"] != "authorized_trial"
            || data["plan_key"] != key
            || data["plan_version"] != version
            || data["round"].as_u64() != Some(index as u64 + 1)
            || data["qualifies_for_intake"] != false
            || data["outcome"] != "passed"
            || !data["started_at_ms"]
                .as_u64()
                .zip(data["ended_at_ms"].as_u64())
                .is_some_and(|(start, end)| end >= start)
        {
            return false;
        }
        let Some(checks) = data["checks"].as_array() else {
            return false;
        };
        if checks.len() != selection.checks.len() {
            return false;
        }
        // 只核对原方案的精确测项和必选位，不把受信指纹扩展的题库版本降回基础默认值。
        let mut seen = Vec::with_capacity(selection.checks.len());
        for check in checks {
            let Ok(kind) = serde_json::from_value::<CheckKind>(check["kind"].clone()) else {
                return false;
            };
            let Some(expected) = selection.checks.iter().find(|c| c.kind == kind) else {
                return false;
            };
            let Ok(outcome) = serde_json::from_value::<Outcome>(check["outcome"].clone()) else {
                return false;
            };
            if seen.contains(&kind)
                || check["required"].as_bool() != Some(expected.required)
                || (expected.required && outcome != Outcome::Passed)
            {
                return false;
            }
            seen.push(kind);
        }
    }
    // 每轮均已核对；只用真实首轮开始和末轮结束，倒序不能饱和为零。
    rounds
        .first()
        .zip(rounds.last())
        .is_some_and(|(first, last)| {
            first.evidence["started_at_ms"]
                .as_u64()
                .zip(last.evidence["ended_at_ms"].as_u64())
                .and_then(|(start, end)| end.checked_sub(start))
                .is_some_and(|elapsed| {
                    elapsed >= u64::from(spec.minimum_observation_seconds) * 1000
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> (PlanSpec, Value, Vec<CandidateRound>) {
        let spec = serde_json::from_value(json!({
            "name":"合成候选反例", "enabled":true,
            "selections":[{"line_id":"line", "group_id":"group", "checks":[
                {"kind":"availability","required":true,"samples":1,"minimum_samples":1},
                {"kind":"model_authenticity","required":false,"samples":1,"minimum_samples":1}
            ]}],
            "rounds":2,"interval_seconds":1,"minimum_observation_seconds":0,
            "sample_observation_ms":0,"periodic_seconds":null,"maximum_concurrency":1,
            "round_requests":2,"round_timeout_seconds":5,"request_timeout_seconds":1,
            "line_budget":{"requests":10,"tokens":4096,"cost_micros_cny":10},
            "plan_budget":{"requests":10,"tokens":4096,"cost_micros_cny":10},
            "cache_policy":null
        }))
        .unwrap();
        // 仅构造候选判据输入；这些值不代表真实上游试测或持久授权。
        let snapshot = json!({
            "binding":{"line_id":"line","group_id":"group","request_model":"alias",
                "expected_model":"model","mapping_version":"mapping-v2"},
            "source":"authorized_trial","registration_version":3,"quote_id":"quote",
            "site_id":"site","site_version":2,"line_version":3,"classification_version":4,
            "authorization_version":5,"instance_id":6,"upstream_target_id":7,
            "credential_id":8,"credential_version":9,"authorized":true,
            "periodic_allowed":false,"validator_configured":true,"credential_ready":true,
            "request_token_ceiling":4096,"request_cost_micros_cny":10,
            "billing_version":"billing-v1","expires_at":"2099-01-01T00:00:00Z"
        });
        let rounds = (1..=2).map(|number| CandidateRound {
            number,
            source:"authorized_trial".into(),
            outcome:"passed".into(),
            snapshot:snapshot.clone(),
            evidence:json!({
                "binding":snapshot["binding"],"source":"authorized_trial",
                "plan_key":"plan","plan_version":"7","round":number,
                "outcome":"passed","qualifies_for_intake":false,
                "started_at_ms":number * 1000,"ended_at_ms":number * 1000,
                "checks":[
                    {"kind":"availability","required":true,"outcome":"passed",
                     "check_version":"1","sample_bank_version":"fixed-v1"},
                    {"kind":"model_authenticity","required":false,"outcome":"not_configured",
                     "check_version":"approved-v2","sample_bank_version":"registered-fingerprint-v2"}
                ]
            }),
        }).collect();
        (spec, snapshot, rounds)
    }

    #[test]
    fn valid_control() {
        let (spec, snapshot, rounds) = fixture();
        spec.validate().unwrap();
        serde_json::from_value::<crate::domain::TargetSnapshot>(snapshot.clone()).unwrap();
        assert!(eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
    }

    #[test]
    fn missing_required_check() {
        let (spec, snapshot, mut rounds) = fixture();
        rounds[0].evidence["checks"]
            .as_array_mut()
            .unwrap()
            .remove(0);
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
    }

    #[test]
    fn substituted_check_kind() {
        let (spec, snapshot, mut rounds) = fixture();
        rounds[0].evidence["checks"][0]["kind"] = json!("candy");
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
    }

    #[test]
    fn wrong_plan_version() {
        let (spec, snapshot, mut rounds) = fixture();
        rounds[0].evidence["plan_version"] = json!("07");
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
    }

    #[test]
    fn wrong_binding() {
        let (spec, snapshot, mut rounds) = fixture();
        rounds[0].evidence["binding"]["request_model"] = json!("other");
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
    }

    #[test]
    fn reversed_clock() {
        let (spec, snapshot, mut rounds) = fixture();
        rounds[1].evidence["ended_at_ms"] = json!(0);
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
    }

    #[test]
    fn missing_first_start() {
        let (spec, snapshot, mut rounds) = fixture();
        rounds[0]
            .evidence
            .as_object_mut()
            .unwrap()
            .remove("started_at_ms");
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
    }

    #[test]
    fn every_round_requires_exact_envelope() {
        for index in 0..2 {
            for (field, value) in [
                ("source", json!("protocol_fixture")),
                ("plan_key", json!("other")),
                ("plan_version", json!("8")),
                ("plan_version", json!(7)),
                ("round", json!(0)),
                ("round", json!(2 - index)),
                ("qualifies_for_intake", json!(true)),
                ("qualifies_for_intake", json!("false")),
                ("outcome", json!("insufficient_evidence")),
            ] {
                let (spec, snapshot, mut rounds) = fixture();
                rounds[index].evidence[field] = value;
                assert!(
                    !eligible(&spec, "plan", 7, "line", &snapshot, &rounds),
                    "{index}:{field}"
                );
            }
            for field in [
                "binding",
                "source",
                "plan_key",
                "plan_version",
                "round",
                "qualifies_for_intake",
                "outcome",
            ] {
                let (spec, snapshot, mut rounds) = fixture();
                rounds[index]
                    .evidence
                    .as_object_mut()
                    .unwrap()
                    .remove(field);
                assert!(
                    !eligible(&spec, "plan", 7, "line", &snapshot, &rounds),
                    "{index}:{field}"
                );
            }
        }
    }

    #[test]
    fn every_round_requires_all_binding_fields() {
        for index in 0..2 {
            for field in [
                "line_id",
                "group_id",
                "request_model",
                "expected_model",
                "mapping_version",
            ] {
                let (spec, snapshot, mut rounds) = fixture();
                rounds[index].evidence["binding"][field] = json!("other");
                assert!(
                    !eligible(&spec, "plan", 7, "line", &snapshot, &rounds),
                    "{index}:{field}"
                );
            }
        }
    }

    #[test]
    fn every_database_round_requires_original_snapshot_and_metadata() {
        for index in 0..2 {
            let (_, original, _) = fixture();
            for field in original.as_object().unwrap().keys() {
                let (spec, snapshot, mut rounds) = fixture();
                rounds[index].snapshot[field] = Value::Null;
                assert!(
                    !eligible(&spec, "plan", 7, "line", &snapshot, &rounds),
                    "{index}:{field}"
                );
            }
            let (spec, snapshot, mut rounds) = fixture();
            rounds[index].number = 0;
            assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
            let (spec, snapshot, mut rounds) = fixture();
            rounds[index].source = "protocol_fixture".into();
            assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
            let (spec, snapshot, mut rounds) = fixture();
            rounds[index].outcome = "failed".into();
            assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
        }
    }

    #[test]
    fn check_set_and_required_bits_are_exact_in_every_round() {
        for index in 0..2 {
            for mutation in 0..10 {
                let (spec, snapshot, mut rounds) = fixture();
                let checks = rounds[index].evidence["checks"].as_array_mut().unwrap();
                match mutation {
                    0 => {
                        checks.remove(1);
                    }
                    1 => {
                        checks.push(checks[0].clone());
                    }
                    2 => {
                        checks[1] = checks[0].clone();
                    }
                    3 => {
                        checks[0]["kind"] = json!("unknown");
                    }
                    4 => {
                        checks[0]["required"] = json!(false);
                    }
                    5 => {
                        checks[1]["required"] = json!(true);
                    }
                    6 => {
                        checks[0]["required"] = json!("true");
                    }
                    7 => {
                        checks[0].as_object_mut().unwrap().remove("required");
                    }
                    8 => {
                        checks[1]["outcome"] = json!("unknown");
                    }
                    9 => {
                        checks.clear();
                    }
                    _ => unreachable!(),
                }
                assert!(
                    !eligible(&spec, "plan", 7, "line", &snapshot, &rounds),
                    "{index}:{mutation}"
                );
            }
        }
    }

    #[test]
    fn optional_outcomes_and_registered_bank_metadata_remain_allowed() {
        for outcome in [
            "passed",
            "failed",
            "insufficient_evidence",
            "not_configured",
            "not_applicable",
            "budget_exhausted",
        ] {
            let (spec, snapshot, mut rounds) = fixture();
            for round in &mut rounds {
                round.evidence["checks"][1]["outcome"] = json!(outcome);
                round.evidence["checks"].as_array_mut().unwrap().reverse();
            }
            assert!(
                eligible(&spec, "plan", 7, "line", &snapshot, &rounds),
                "{outcome}"
            );
        }
        // 已批准的正式指纹可作为必选项，扩展题库元数据不要求等于 fixed-v1。
        let (mut spec, snapshot, mut rounds) = fixture();
        spec.selections[0].checks[1].required = true;
        for round in &mut rounds {
            round.evidence["checks"][1]["required"] = json!(true);
            round.evidence["checks"][1]["outcome"] = json!("passed");
        }
        assert!(eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
    }

    #[test]
    fn required_outcomes_must_pass_in_every_round() {
        for index in 0..2 {
            for outcome in [
                "failed",
                "insufficient_evidence",
                "not_configured",
                "not_applicable",
                "budget_exhausted",
            ] {
                let (spec, snapshot, mut rounds) = fixture();
                rounds[index].evidence["checks"][0]["outcome"] = json!(outcome);
                assert!(
                    !eligible(&spec, "plan", 7, "line", &snapshot, &rounds),
                    "{index}:{outcome}"
                );
            }
        }
    }

    #[test]
    fn selection_must_be_unique_and_match_job_line_and_group() {
        for mutation in 0..7 {
            let (mut spec, snapshot, rounds) = fixture();
            match mutation {
                0 => {
                    spec.selections.clear();
                }
                1 => {
                    spec.selections.push(spec.selections[0].clone());
                }
                2 => {
                    spec.selections[0].line_id = "other".into();
                }
                3 => {
                    spec.selections[0].group_id = "other".into();
                }
                4 => {
                    spec.selections[0].checks[0].required = false;
                }
                5 => {
                    spec.selections[0].checks.clear();
                }
                6 => {
                    let duplicate = spec.selections[0].checks[0].clone();
                    spec.selections[0].checks.push(duplicate);
                }
                _ => unreachable!(),
            }
            assert!(
                !eligible(&spec, "plan", 7, "line", &snapshot, &rounds),
                "{mutation}"
            );
        }
        let (mut spec, snapshot, rounds) = fixture();
        let mut unrelated = spec.selections[0].clone();
        unrelated.line_id = "same-group-other-line".into();
        unrelated.checks[0].kind = CheckKind::Candy;
        spec.selections.push(unrelated);
        assert!(eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
        assert!(!eligible(
            &spec,
            "plan",
            7,
            "same-group-other-line",
            &snapshot,
            &rounds
        ));
    }

    #[test]
    fn each_timestamp_is_required_and_each_interval_is_nonnegative() {
        for index in 0..2 {
            for field in ["started_at_ms", "ended_at_ms"] {
                for value in [Value::Null, json!(-1), json!("1000")] {
                    let (spec, snapshot, mut rounds) = fixture();
                    rounds[index].evidence[field] = value;
                    assert!(
                        !eligible(&spec, "plan", 7, "line", &snapshot, &rounds),
                        "{index}:{field}"
                    );
                }
            }
            let (spec, snapshot, mut rounds) = fixture();
            rounds[index].evidence["ended_at_ms"] = json!(index * 1000 + 999);
            assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
        }
        // 两轮分别不倒序，但全程首尾倒序也不能当成零时长。
        let (spec, snapshot, mut rounds) = fixture();
        rounds[1].evidence["started_at_ms"] = json!(0);
        rounds[1].evidence["ended_at_ms"] = json!(0);
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
    }

    #[test]
    fn observation_threshold_uses_verified_first_and_last_times() {
        let (mut spec, snapshot, mut rounds) = fixture();
        spec.minimum_observation_seconds = 1;
        assert!(eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
        rounds[0].evidence["started_at_ms"] = json!(1001);
        rounds[0].evidence["ended_at_ms"] = json!(1001);
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
        spec.minimum_observation_seconds = 0;
        for round in &mut rounds {
            round.evidence["started_at_ms"] = json!(2000);
            round.evidence["ended_at_ms"] = json!(2000);
        }
        assert!(eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
    }

    #[test]
    fn rounds_must_be_complete_ordered_and_bounded() {
        let (spec, snapshot, mut rounds) = fixture();
        rounds.swap(0, 1);
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
        rounds.pop();
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
        let (mut spec, snapshot, mut rounds) = fixture();
        let template = rounds.remove(0);
        rounds = (1..=20)
            .map(|number| {
                let mut evidence = template.evidence.clone();
                evidence["round"] = json!(number);
                CandidateRound {
                    number,
                    source: template.source.clone(),
                    outcome: template.outcome.clone(),
                    snapshot: snapshot.clone(),
                    evidence,
                }
            })
            .collect();
        spec.rounds = 20;
        assert!(eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
        rounds.push(template);
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
        spec.rounds = 21;
        assert!(!eligible(&spec, "plan", 7, "line", &snapshot, &rounds));
    }
}
