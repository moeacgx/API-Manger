use api_manger_migration_plan::{
    Error, MAX_BYTES, MAX_LIST, MAX_ROWS, Plan, Status, dry_run, dry_run_reader,
};
use serde_json::{Value, json};
fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/synthetic-v1.json")).unwrap()
}
fn run(v: &Value) -> Plan {
    dry_run(&serde_json::to_vec(v).unwrap()).unwrap()
}
fn has(plan: &Plan, reason: &str) -> bool {
    plan.items
        .iter()
        .any(|i| i.reasons.iter().any(|r| r == reason))
}
#[test]
fn synthetic_mapping_keeps_accounts_and_sites_distinct() {
    let p = run(&fixture());
    let channels: Vec<_> = p.items.iter().filter(|i| i.kind == "channel").collect();
    assert_eq!(channels.len(), 4);
    assert_ne!(channels[0].proposed_key, channels[2].proposed_key);
    assert_ne!(
        channels[0].evidence["site_key"],
        channels[1].evidence["site_key"]
    );
    assert_eq!(
        channels[0].evidence["site_key"],
        channels[2].evidence["site_key"]
    );
    assert!(has(&p, "shared_url_runtime_identity_unmerged"));
    assert!(
        p.items
            .iter()
            .any(|i| i.kind == "group" && i.old_keys.len() == 2)
    );
    assert_eq!(p.items.iter().filter(|i| i.kind == "group").count(), 3);
}
#[test]
fn evidence_is_per_model_and_balance_scale_never_converts() {
    let p = run(&fixture());
    let lines: Vec<_> = p.items.iter().filter(|i| i.kind == "model").collect();
    let comparable: Vec<_> = lines
        .iter()
        .filter(|i| i.evidence.contains_key("effective_multiplier_preview"))
        .collect();
    assert_eq!(comparable.len(), 1);
    assert_eq!(
        comparable[0].evidence["effective_multiplier_preview"],
        "0.2"
    );
    assert!(lines.iter().any(|i| i.evidence["model"] == "model_b"
        && !i.evidence.contains_key("effective_multiplier_preview")));
    assert!(!lines.iter().any(|i| i.evidence["model"] == "scanned_only"));
    assert!(lines.iter().all(|i| i.status == Status::Review));
    assert!(has(&p, "duplicate_membership"));
    let prices = p.items.iter().find(|i| i.kind == "model_price").unwrap();
    assert!(prices.evidence["nominal_price_evidence"].contains("\"output_price\":null"));
}
#[test]
fn rules_are_disabled_single_target_drafts_and_bindings_never_owned() {
    let p = run(&fixture());
    let rules: Vec<_> = p.items.iter().filter(|i| i.kind == "rule_draft").collect();
    assert_eq!(rules.len(), 2);
    assert!(
        rules
            .iter()
            .all(|i| i.evidence["enabled"] == "false" && i.status == Status::Review)
    );
    for r in [
        "multiple_destinations_split_requires_confirmation",
        "candidate_manual_conflict",
        "candidate_manually_disabled_conflict",
        "manual_binding",
        "manually_disabled_binding",
        "current_ownership_unproven",
        "stable_target_instance_group_mapping_required",
        "disabled_rule_transaction_adapter_unavailable",
        "stable_tag_selection_pending",
    ] {
        if r != "stable_tag_selection_pending" {
            assert!(has(&p, r), "{r}");
        }
    }
    assert!(
        p.items
            .iter()
            .any(|i| i.kind == "credentials" && i.status == Status::Skipped)
    );
    assert!(!p.activation_preconditions.is_empty());
    assert!(!p.rollback_comparison_keys.is_empty());
}
fn reverse_arrays(v: &mut Value) {
    match v {
        Value::Array(a) => {
            a.reverse();
            for x in a {
                reverse_arrays(x);
            }
        }
        Value::Object(o) => {
            for x in o.values_mut() {
                reverse_arrays(x);
            }
        }
        _ => {}
    }
}
#[test]
fn replay_and_reordering_are_byte_identical() {
    let mut v = fixture();
    let p = run(&v);
    reverse_arrays(&mut v);
    assert_eq!(p, run(&v));
    assert_eq!(
        serde_json::to_vec(&p).unwrap(),
        serde_json::to_vec(&run(&v)).unwrap()
    );
    v["review"]["candidates"][0]["version"] = json!(8);
    assert_ne!(p.plan_id, run(&v).plan_id);
}
#[test]
fn all_unknown_and_sensitive_fields_fail_closed_without_echo() {
    for field in [
        "Credentials",
        "CaptchaConfigs",
        "secret",
        "SecretCipherText",
        "SecretHash",
        "Cookie",
        "ClientIp",
        "RequestId",
        "ResponseText",
        "CaptchaState",
    ] {
        let mut v = fixture();
        v["sources"][0][field] = json!("PRIVATE_MARKER");
        let error = dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err();
        assert_eq!(error, Error::Contract);
        assert_eq!(error.to_string(), "MIG_CONTRACT");
    }
    for path in [
        "/sources/0/channels/0",
        "/sources/0/tokens/0",
        "/sources/0/model_prices/0",
        "/review/prices/0",
        "/review/candidates/0",
    ] {
        let mut v = fixture();
        v.pointer_mut(path).unwrap()["unknown"] = json!("PRIVATE_MARKER");
        assert_eq!(
            dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
            Error::Contract
        );
    }
}
#[test]
fn malformed_version_and_no_attestation_rejected() {
    for input in [
        b"not json".as_slice(),
        b"{}",
        b"{\"version\":1,\"version\":1}",
        b"\xff",
    ] {
        assert_eq!(dry_run(input).unwrap_err(), Error::Contract);
    }
    let mut v = fixture();
    v["version"] = json!(2);
    assert_eq!(
        dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
        Error::Version
    );
    v = fixture();
    v["sanitized"] = json!(false);
    assert_eq!(
        dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
        Error::Contract
    );
}
#[test]
fn urls_are_origin_only_without_credentials_queries_ips_or_network() {
    for value in [
        "https://u:p@a.invalid",
        "https://@a.invalid",
        "https://a.invalid?api_key=x",
        "https://a.invalid?view=public",
        "https://a.invalid#token",
        "https://a.invalid/%74oken",
        "https://a.invalid/auth/key",
        "https://127.0.0.1",
        "https://[::1]",
        "file:///db",
        "https:\\a.invalid",
        "https:///a.invalid",
    ] {
        let mut v = fixture();
        v["sources"][0]["channels"][0]["official_url"] = json!(value);
        assert_eq!(
            dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
            Error::Url,
            "{value}"
        );
    }
    // .invalid 不可解析仍能规划：只有 URL 语法解析，没有 DNS 或客户端。
    assert_eq!(run(&fixture()).mode, "dry_run_only");
}
#[test]
fn duplicate_ids_and_orphan_membership_are_reviewed_never_first_wins() {
    let mut v = fixture();
    let c = v["sources"][0]["channels"][0].clone();
    v["sources"][0]["channels"].as_array_mut().unwrap().push(c);
    let p = run(&v);
    assert!(has(&p, "duplicate_or_invalid_old_id"));
    assert!(has(&p, "channel_missing_or_ambiguous"));
    assert!(
        !p.items
            .iter()
            .any(|i| i.kind == "channel" && i.old_keys.contains(&"legacy_a/Channels/1".into()))
    );
    v = fixture();
    v["sources"][0]["tokens"][0]["group_rate_ids"] = json!([999]);
    assert!(has(&run(&v), "group_missing_or_cross_account"));
}
#[test]
fn multi_group_and_unverified_prices_never_spread() {
    let mut v = fixture();
    v["sources"][0]["tokens"][0]["group_rate_ids"] = json!([10, 11]);
    let p = run(&v);
    assert!(has(&p, "multi_group_model_ambiguity"));
    assert!(
        p.items
            .iter()
            .all(|i| !i.evidence.contains_key("effective_multiplier_preview"))
    );
    for field in ["verified", "currency", "unit"] {
        let mut v = fixture();
        v["review"]["prices"][0][field] = if field == "verified" {
            json!(false)
        } else {
            json!("unsupported")
        };
        assert!(
            run(&v)
                .items
                .iter()
                .all(|i| !i.evidence.contains_key("effective_multiplier_preview"))
        );
    }
}
#[test]
fn tags_do_not_promote_model_or_object_labels_to_group() {
    let p = run(&fixture());
    assert!(has(&p, "unknown_or_ambiguous_tag"));
    assert!(has(&p, "object_labels_do_not_authorize_group"));
    assert!(
        p.items
            .iter()
            .filter(|i| i.kind == "object_tag" && i.status == Status::Confirmable)
            .all(|i| i.evidence["scope"].ends_with("_only"))
    );
}
#[test]
fn source_instances_never_merge_runtime_accounts() {
    let mut v = fixture();
    let mut second = v["sources"][0].clone();
    second["instance"] = json!("legacy_b");
    v["sources"].as_array_mut().unwrap().push(second);
    let p = run(&v);
    assert_eq!(p.items.iter().filter(|i| i.kind == "channel").count(), 8);
    let mut keys = p
        .items
        .iter()
        .filter(|i| i.kind == "channel")
        .map(|i| i.proposed_key.clone())
        .collect::<Vec<_>>();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), 8);
}
#[test]
fn byte_and_collection_limits_are_enforced_at_boundary() {
    let mut bytes = serde_json::to_vec(&fixture()).unwrap();
    bytes.resize(MAX_BYTES, b' ');
    assert!(dry_run(&bytes).is_ok());
    bytes.push(b' ');
    assert_eq!(dry_run(&bytes).unwrap_err(), Error::Size);
    assert_eq!(
        dry_run_reader(std::io::repeat(b' ')).unwrap_err(),
        Error::Size
    );
    let mut v = fixture();
    v["sources"][0]["tokens"][0]["cached_models"] = json!(vec!["model"; MAX_LIST]);
    assert!(dry_run(&serde_json::to_vec(&v).unwrap()).is_ok());
    v["sources"][0]["tokens"][0]["cached_models"] = json!(vec!["model"; MAX_LIST + 1]);
    assert_eq!(
        dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
        Error::Limit
    );
    assert_eq!(MAX_ROWS, 4096);
}
#[test]
fn manual_target_conflicts_are_not_hidden_by_same_name() {
    let mut v = fixture();
    v["review"]["candidates"][0]["official_url"] = json!("https://other.invalid");
    v["review"]["candidates"][0]["groups"] = json!(["other"]);
    let p = run(&v);
    assert!(has(&p, "candidate_url_conflict"));
    assert!(has(&p, "candidate_group_conflict"));
}
#[test]
fn cycles_and_conflicting_group_evidence_are_reviewed() {
    let mut v = fixture();
    v["sources"][0]["channels"][0]["parent_channel_id"] = json!(3);
    v["sources"][0]["group_rates"][1]["rate"] = json!("5");
    let p = run(&v);
    assert!(has(&p, "parent_missing_ambiguous_or_cycle"));
    assert!(has(&p, "group_evidence_conflict"));
}
#[test]
fn cli_rejects_apply_and_paths_without_opening_them() {
    for args in [
        vec!["apply"],
        vec!["dry-run", "PRIVATE_PATH.sqlite"],
        vec![],
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_api-manger-migration-plan"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            "MIG_CONTRACT"
        );
    }
}
#[test]
fn duplicate_model_mapping_key_cannot_silently_overwrite() {
    let text = serde_json::to_string(&fixture()).unwrap().replace(
        "\"model_a\":\"vendor_a\"",
        "\"model_a\":\"vendor_a\",\"model_a\":\"vendor_b\"",
    );
    assert_eq!(dry_run(text.as_bytes()).unwrap_err(), Error::Contract);
}
#[test]
fn total_row_limit_and_unknown_source_revision_are_bounded() {
    let mut v = fixture();
    let mut sources = Vec::new();
    for n in 0..200 {
        let mut s = v["sources"][0].clone();
        s["instance"] = json!(format!("source_{n}"));
        sources.push(s);
    }
    v["sources"] = json!(sources);
    assert_eq!(
        dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
        Error::Limit
    );
    v = fixture();
    v["sources"][0]["code_revision"] = json!("unknown");
    assert_eq!(
        dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
        Error::Version
    );
}
#[test]
fn consolidated_group_conflicts_block_prices_and_expose_tag_disagreement() {
    let mut v = fixture();
    assert!(has(&run(&v), "object_tag_disagreement"));
    v["sources"][0]["group_rates"][1]["rate"] = json!("3");
    assert!(
        run(&v)
            .items
            .iter()
            .all(|i| !i.evidence.contains_key("effective_multiplier_preview"))
    );
}
#[test]
fn duplicate_object_tags_are_all_review_and_drafts_report_overlap() {
    let mut v = fixture();
    let edge = v["sources"][0]["channel_tags"][0].clone();
    v["sources"][0]["channel_tags"]
        .as_array_mut()
        .unwrap()
        .push(edge);
    let p = run(&v);
    assert!(has(&p, "duplicate_tag_membership"));
    assert!(
        p.items
            .iter()
            .filter(|i| i.old_keys.iter().any(|k| k.contains("ChannelTags/1/40")))
            .all(|i| i.status == Status::Review)
    );
    assert!(has(&p, "overlapping_tags_target_conflict"));
}
#[test]
fn decimal_values_are_strings_and_unknown_orphan_reviews_are_visible() {
    let mut v = fixture();
    v["sources"][0]["group_rates"][0]["rate"] = json!(1.1);
    assert!(dry_run(&serde_json::to_vec(&v).unwrap()).is_err());
    v = fixture();
    v["review"]["prices"][0]["model"] = json!("not_selected");
    v["review"]["rule_tags"][0]["rule_id"] = json!(999);
    v["review"]["target_mappings"][0]["target_id"] = json!(999);
    let p = run(&v);
    for reason in [
        "price_model_not_selected",
        "orphan_or_ambiguous_rule_mapping",
        "orphan_or_ambiguous_target_mapping",
    ] {
        assert!(has(&p, reason));
    }
}
#[test]
fn raw_url_paths_and_cartesian_model_expansion_are_bounded() {
    let mut v = fixture();
    v["sources"][0]["channels"][0]["official_url"] = json!("https://alpha.invalid/private/..");
    assert_eq!(
        dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
        Error::Url
    );
    v = fixture();
    v["sources"][0]["tokens"][0]["group_rate_ids"] = json!((1..=65).collect::<Vec<_>>());
    v["sources"][0]["tokens"][0]["selected_models"] =
        json!((1..=65).map(|i| format!("model_{i}")).collect::<Vec<_>>());
    assert_eq!(
        dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
        Error::Limit
    );
}
#[test]
fn cli_replays_synthetic_input_without_input_mutation() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let input = include_bytes!("../fixtures/synthetic-v1.json");
    let execute = || {
        let mut child = Command::new(env!("CARGO_BIN_EXE_api-manger-migration-plan"))
            .arg("dry-run")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        output.stdout
    };
    let a = execute();
    let b = execute();
    assert_eq!(a, b);
    assert_eq!(
        a,
        serde_json::to_vec_pretty(&dry_run(input).unwrap()).unwrap()
    );
}
#[test]
fn explicit_group_tag_selection_is_accepted_by_whitelist() {
    let mut v = fixture();
    v["review"]["group_tags"] = json!([{
        "instance": "legacy_a",
        "group_rate_id": 10,
        "category_key": "coding",
        "stable_tags": ["codex"]
    }, {
        "instance": "legacy_a",
        "group_rate_id": 11,
        "category_key": "coding",
        "stable_tags": ["codex"]
    }]);
    let p = run(&v);
    let item = p
        .items
        .iter()
        .find(|i| i.kind == "group_tag_review")
        .unwrap();
    assert!(
        item.reasons
            .iter()
            .any(|r| r == "administrator_confirmation_required")
    );
    assert_eq!(item.evidence["proposed_stable_tags"], "[\"codex\"]");
}

#[test]
fn duplicate_bindings_are_reviewed_without_echoing_remote_identity() {
    let mut v = fixture();
    let mut duplicate = v["sources"][0]["sub2_bindings"][0].clone();
    duplicate["id"] = json!(999);
    let remote_id = duplicate["remote_id"].as_str().unwrap().to_owned();
    v["sources"][0]["sub2_bindings"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    let p = run(&v);
    let duplicate = p.items.iter().find(|item| {
        item.kind == "binding_evidence"
            && item
                .reasons
                .iter()
                .any(|reason| reason == "duplicate_binding_mapping")
    });
    assert!(duplicate.is_some());
    assert!(has(&p, "managed_receipt_model_unavailable"));
    assert!(!serde_json::to_string(&p).unwrap().contains(&remote_id));
}
#[test]
fn reviewed_rule_has_explicit_spec_without_legacy_semantic_inference() {
    let input = include_bytes!("../../migration-apply/fixtures/reviewed-rule.json");
    let plan = dry_run(input).unwrap();
    let row = plan
        .items
        .iter()
        .find(|r| r.kind == "reviewed_rule")
        .unwrap();
    assert_eq!(row.reasons, ["administrator_confirmation_required"]);
    assert!(row.evidence.contains_key("reviewed"));
}
#[test]
fn reviewed_rule_choices_reject_ambiguous_unsupported_or_inferred_values() {
    let original: Value = serde_json::from_slice(include_bytes!(
        "../../migration-apply/fixtures/reviewed-rule.json"
    ))
    .unwrap();
    for (path, value, reason) in [
        (
            "/review/rules/0/semantics",
            json!("infer"),
            "unsupported_reviewed_semantics",
        ),
        (
            "/sources/0/rules/0/match_kind",
            json!("other"),
            "unsupported_reviewed_semantics",
        ),
        (
            "/review/rules/0/spec/enabled",
            json!(true),
            "invalid_reviewed_rule_spec",
        ),
        (
            "/review/rules/0/spec/allow_suggested_tags",
            json!(true),
            "invalid_reviewed_rule_spec",
        ),
        (
            "/review/rules/0/spec/max_multiplier",
            json!("0"),
            "invalid_reviewed_rule_spec",
        ),
        (
            "/review/rules/0/spec/plan/executor",
            json!("remote"),
            "invalid_reviewed_rule_spec",
        ),
        (
            "/review/rules/0/group",
            json!("another"),
            "destination_unknown_or_ambiguous",
        ),
        (
            "/review/rules/0/registration_version",
            json!(0),
            "invalid_reviewed_rule_spec",
        ),
    ] {
        let mut v = original.clone();
        *v.pointer_mut(path).unwrap() = value;
        let plan = run(&v);
        assert!(has(&plan, reason), "{path}");
        assert!(
            plan.items
                .iter()
                .filter(|r| r.kind == "reviewed_rule")
                .all(|r| !r.evidence.contains_key("reviewed"))
        );
    }
    for field in ["match_mode", "tag_keys", "max_multiplier", "plan", "target"] {
        let mut v = original.clone();
        v["review"]["rules"][0]["spec"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert_eq!(
            dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
            Error::Contract
        );
    }
    for path in ["/review/rules", "/sources/0/destinations"] {
        let mut v = original.clone();
        let list = v.pointer_mut(path).unwrap().as_array_mut().unwrap();
        list.push(list[0].clone());
        let p = run(&v);
        assert!(
            p.items
                .iter()
                .filter(|r| r.kind == "reviewed_rule")
                .all(|r| !r.evidence.contains_key("reviewed"))
        );
    }
    let mut v = original.clone();
    v["review"]["rules"][0]["actor"] = json!("administrator");
    assert_eq!(
        dry_run(&serde_json::to_vec(&v).unwrap()).unwrap_err(),
        Error::Contract
    );
}
