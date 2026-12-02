use api_manger_discovery::{ImportRequest, SourceConfig, prepare};
use serde_json::json;

fn config() -> SourceConfig {
    serde_json::from_value(json!({"id":"original_fixture","kind":"original_new_api","enabled":true,"permission":"approved_export","permission_reference":"fixture-grant","acquisition":"administrator_import"})).unwrap()
}

fn request() -> ImportRequest {
    serde_json::from_value(json!({"operation_id":"op1","captured_at":"2026-12-01T00:00:00Z","status":"success","items":[{"stable_id":"site1","detail_url":"https://origin.example.test/api/pricing","record":{"kind":"original_new_api","name":"虚构原站","website_url":"https://ORIGIN.example.test:443/","api_url":"https://gateway.example.test/v1","pricing_url":"https://origin.example.test/api/pricing","pricing":{"success":true,"data":[{"model_name":"fiction-model","quota_type":1,"model_price":0.25,"enable_groups":["default"]}],"group_ratio":{"default":2},"group_names":{"default":"原始组名"}}}}]})).unwrap()
}

#[test]
fn newapi_fields_are_evidence_without_implicit_quote_or_authorization() {
    let batch = prepare(&config(), &request()).unwrap();
    let snapshot = &batch[0];
    assert_eq!(snapshot.entry_url, "https://origin.example.test");
    assert_eq!(
        snapshot.payload["declared_models"]["value"][0]["name"],
        "fiction-model"
    );
    assert_eq!(
        snapshot.payload["detected_models"]["state"],
        "not_published"
    );
    assert_eq!(snapshot.payload["recharge"]["state"], "not_published");
    assert_eq!(
        snapshot.payload["declared_models"]["value"][0]["price"],
        "0.25"
    );
    assert_eq!(
        snapshot.payload["declared_models"]["value"][0]["billing_unit"],
        "request"
    );
    assert_eq!(snapshot.payload["groups"]["value"][0]["name"], "原始组名");
    assert_eq!(
        snapshot.payload["api_url"]["value"],
        "https://gateway.example.test/v1"
    );
    assert_eq!(
        snapshot.payload["groups"]["source_url"],
        "https://origin.example.test/api/pricing"
    );
}

#[test]
fn timestamp_does_not_change_content_version_and_disabled_sources_cannot_import() {
    let req = request();
    let first = prepare(&config(), &req).unwrap();
    let mut later = request();
    later.captured_at += chrono::Duration::hours(1);
    let second = prepare(&config(), &later).unwrap();
    assert_eq!(first[0].revision_key, second[0].revision_key);
    let mut disabled = config();
    disabled.enabled = false;
    assert!(prepare(&disabled, &req).is_err());
    disabled.enabled = true;
    disabled.permission_reference.clear();
    assert!(prepare(&disabled, &req).is_err());
}

#[test]
fn unknown_fields_and_source_kind_mismatch_do_not_become_stored_evidence() {
    let mut req = request();
    let mut cfg = config();
    cfg.kind = api_manger_discovery::SourceKind::PriceAi;
    assert!(prepare(&cfg, &req).is_err());
    let mut json = serde_json::to_value(&req).unwrap();
    json["items"][0]["record"]["pricing"]["raw_html"] = json!("private response must disappear");
    req = serde_json::from_value(json).unwrap();
    assert!(
        !serde_json::to_string(&prepare(&config(), &req).unwrap()[0].payload)
            .unwrap()
            .contains("private response")
    );
}

#[test]
fn absent_price_and_cross_domain_claims_remain_reviewable() {
    let mut raw = serde_json::to_value(request()).unwrap();
    raw["items"][0]["record"]["pricing"] = json!({"success":true});
    let req = serde_json::from_value(raw).unwrap();
    let snapshot = prepare(&config(), &req).unwrap().remove(0);
    assert_eq!(
        snapshot.payload["declared_models"]["state"],
        "not_published"
    );
    assert!(snapshot.ambiguous, "跨域官网/API 对应未确认，不能自动合站");
}
