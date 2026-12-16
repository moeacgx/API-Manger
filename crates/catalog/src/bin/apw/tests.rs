use super::*;
use serde_json::{Value, json};

pub(super) fn sample() -> Value {
    json!({"schema":"apw.catalog.v1","source_instance":"apw1","snapshot_id":"s1","source_revision":"rev1","exported_at":"2026-01-01T00:00:00Z",
    "counts":{"channels":3,"group_rates":2,"token_entries":0,"model_prices":0,"tags":0,"channel_tags":0,"token_tags":0,"model_links":0,"group_confirmations":0,"quote_reviews":0},
    "channels":[{"id":"10","name":"父","base_url":"https://relay.example/","platform":"a","enabled":true,"balance_scale":"2","parent_channel_id":null},
    {"id":"11","name":"子","base_url":"https://relay.example","platform":"a","enabled":false,"parent_channel_id":"10","balance_scale":null},
    {"id":"12","name":"待核对","base_url":null,"platform":"b","enabled":true,"balance_scale":null,"parent_channel_id":null}],
    "group_rates":[{"id":"101","channel_id":"10","upstream_id":null,"code":"pro","name":"Pro","rate":"1.2","available":true},
    {"id":"102","channel_id":"11","upstream_id":null,"code":"pro","name":"Pro","rate":"0.8","available":false}],
    "token_entries":[],"model_prices":[],"tags":[],"channel_tags":[],"token_tags":[],"model_links":[],"group_confirmations":[],"quote_reviews":[]})
}
#[test]
fn require_named_fields_and_explicit_nulls() {
    let mut v = sample();
    v["channels"][2] = json!(["12", null, "待核对", "b", true, null, null]);
    assert!(parse(v.to_string().as_bytes()).is_err());
    let mut v = sample();
    v["channels"][2]
        .as_object_mut()
        .unwrap()
        .remove("balance_scale");
    assert!(parse(v.to_string().as_bytes()).is_err());
}
#[test]
fn preserve_disabled_child_and_unresolved_channel() {
    let s = parse(sample().to_string().as_bytes()).unwrap();
    let p = s
        .project(
            "batch",
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            Utc::now(),
        )
        .unwrap();
    assert_eq!(
        (p.sites.len(), p.groups.len(), p.unresolved, p.facts.len()),
        (1, 2, 1, 5)
    );
    assert_eq!(p.groups[0]["site_id"], p.groups[1]["site_id"]);
    assert_ne!(p.groups[0]["upstream_key"], p.groups[1]["upstream_key"]);
    assert_eq!(p.facts[1]["data"]["enabled"], false);
    assert_eq!(p.facts[1]["data"]["parent_channel_id"], "10");
    assert_eq!(p.facts[2]["disposition"], "unresolved");
    let p = s
        .project(
            "batch",
            &BTreeMap::from([("https://relay.example".into(), "existing".into())]),
            &BTreeMap::from([
                (("10".into(), "101".into()), "group-10-101".into()),
                (("11".into(), "102".into()), "group-11-102".into()),
            ]),
            &BTreeMap::new(),
            Utc::now(),
        )
        .unwrap();
    assert!(p.sites.is_empty());
    assert_eq!(p.groups.len(), 0);
    let group_101 = p
        .facts
        .iter()
        .find(|fact| fact["kind"] == "group_rates" && fact["data"]["id"] == "101")
        .unwrap();
    assert_eq!(group_101["target_id"], "group-10-101");
    assert_eq!(group_101["disposition"], "reused");
    let group_102 = p
        .facts
        .iter()
        .find(|fact| fact["kind"] == "group_rates" && fact["data"]["id"] == "102")
        .unwrap();
    assert_eq!(group_102["target_id"], "group-11-102");
    assert_eq!(group_102["disposition"], "reused");
    let channel_10 = p
        .facts
        .iter()
        .find(|fact| fact["kind"] == "channels" && fact["data"]["id"] == "10")
        .unwrap();
    assert_eq!(channel_10["disposition"], "reused");
}

fn evidence() -> Value {
    let mut v = sample();
    v["counts"]["model_prices"] = json!(1);
    v["counts"]["token_entries"] = json!(1);
    v["token_entries"] = json!([{"id":"30","channel_id":"10","enabled":true,"group_id":"101","group_name":"Pro","main_model":"m","selected_models":["m"],"manual_rate_multiplier":"1.4"}]);
    v["model_prices"] = json!([{"id":"555","channel_id":"10","model":"m","platform_model":null,"unit":null,"currency":null,"input_price":"0","output_price":null,"cache_write_price":null,"cache_read_price":null,"image_price":null}]);
    v
}
#[test]
fn no_cartesian_join_and_no_implicit_quote() {
    let mut v = evidence();
    let s = parse(v.to_string().as_bytes()).unwrap();
    let p = s
        .project(
            "batch",
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            Utc::now(),
        )
        .unwrap();
    assert!(p.lines.is_empty() && p.quotes.is_empty());
    let price = &p
        .facts
        .iter()
        .find(|r| r["kind"] == "model_prices")
        .unwrap()["data"];
    assert_eq!(price["input_price"], "0");
    assert!(price["output_price"].is_null());
    v["counts"]["model_links"] = json!(1);
    v["model_links"] = json!([{"group_rate_id":"101","channel_id":"10","model_key":"m","relation":"selected","token_entry_ids":["30"],"evidence_ref":"review_1"}]);
    let s = parse(v.to_string().as_bytes()).unwrap();
    let p = s
        .project(
            "batch",
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            Utc::now(),
        )
        .unwrap();
    assert_eq!(p.lines.len(), 1);
    assert!(p.quotes.is_empty());
    let reused = s
        .project(
            "next",
            &BTreeMap::from([("https://relay.example".into(), "existing-site".into())]),
            &BTreeMap::from([
                (("10".into(), "101".into()), "group-account-10".into()),
                (("11".into(), "101".into()), "group-account-11".into()),
            ]),
            &BTreeMap::from([
                (
                    ("10".into(), "101".into(), "m".into()),
                    "line-account-10".into(),
                ),
                (
                    ("11".into(), "101".into(), "m".into()),
                    "line-account-11".into(),
                ),
            ]),
            Utc::now(),
        )
        .unwrap();
    assert!(reused.lines.is_empty());
    let reused_line = reused
        .facts
        .iter()
        .find(|fact| fact["kind"] == "model_links")
        .unwrap();
    assert_eq!(reused_line["target_id"], "line-account-10");
    assert_eq!(reused_line["disposition"], "reused");
    v["model_links"][0]["group_rate_id"] = json!("102");
    assert!(parse(v.to_string().as_bytes()).is_err());
    v["model_links"][0]["channel_id"] = json!("11");
    assert!(parse(v.to_string().as_bytes()).is_err());
}

#[test]
fn review_must_be_exact_and_comparable() {
    let mut v = evidence();
    v["counts"]["quote_reviews"] = json!(1);
    v["quote_reviews"] = json!([{"group_rate_id":"101","channel_id":"10","model_key":"m","nominal_multiplier":"1.2","already_effective":false,"paid_cny":"1","credited_usd":"10","currency":"CNY","billing_unit":"token_reference","checked_at":"2020-01-01T00:00:00Z","valid_until":"2099-01-01T00:00:00Z","evidence_ref":"verified_1"}]);
    assert!(parse(v.to_string().as_bytes()).is_err());
    v["counts"]["model_links"] = json!(1);
    v["model_links"] = json!([{"group_rate_id":"101","channel_id":"10","model_key":"m","relation":"main","token_entry_ids":["30"],"evidence_ref":"review_1"}]);
    let s = parse(v.to_string().as_bytes()).unwrap();
    let p = s
        .project(
            "batch",
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            Utc::now(),
        )
        .unwrap();
    assert_eq!(p.quotes[0]["rank_multiplier"], "0.12");
    v["quote_reviews"][0]["already_effective"] = json!(true);
    assert!(parse(v.to_string().as_bytes()).is_err());
}
#[test]
fn reject_unknown_fields_duplicates_cycles_and_unsafe_addresses() {
    for (path, value) in [
        ("/channels/0/parent_channel_id", json!("11")),
        ("/channels/0/base_url", json!("https://relay.example/?q=1")),
        ("/counts/channels", json!(4)),
        ("/group_rates/0/channel_id", json!("99")),
        ("/group_rates/1/id", json!("101")),
        ("/group_rates/1/rate", json!(0.8)),
    ] {
        let mut v = sample();
        *v.pointer_mut(path).unwrap() = value;
        assert!(parse(v.to_string().as_bytes()).is_err(), "{path}");
    }
    let mut v = sample();
    v["channels"][0]["credential"] = json!("not allowed");
    assert!(parse(v.to_string().as_bytes()).is_err());
    assert!(
        parse(
            sample()
                .to_string()
                .replacen("\"id\":", "\"id\":\"10\",\"id\":", 1)
                .as_bytes()
        )
        .is_err()
    );
}
