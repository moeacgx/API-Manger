mod projection;
mod store;
#[cfg(test)]
mod tests;
pub use store::run;

use api_manger_catalog::domain::{QuoteInput, normalize_entry, valid_key, validate_source_url};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, &'static str>;
pub const LIMIT: usize = 64 * 1024 * 1024;
pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn check(ok: bool, code: &'static str) -> Result<()> {
    if ok { Ok(()) } else { Err(code) }
}
macro_rules! dto {
    ($name:ident {$($field:ident:$ty:ty),+}) => {
        #[derive(Serialize,Deserialize)]
        #[serde(deny_unknown_fields)]
        struct $name { $($field:$ty),+ }
    };
}
type Text = String;
type Nullable = Option<String>;
dto!(Counts {
    channels: usize,
    group_rates: usize,
    token_entries: usize,
    model_prices: usize,
    tags: usize,
    channel_tags: usize,
    token_tags: usize,
    model_links: usize,
    group_confirmations: usize,
    quote_reviews: usize
});
dto!(Channel {
    id: Text,
    parent_channel_id: Nullable,
    name: Text,
    platform: Text,
    enabled: bool,
    base_url: Nullable,
    balance_scale: Nullable
});
dto!(Group {
    id: Text,
    channel_id: Text,
    upstream_id: Nullable,
    code: Nullable,
    name: Text,
    rate: Nullable,
    available: bool
});
dto!(Token {id:Text,channel_id:Text,enabled:bool,group_id:Nullable,group_name:Nullable,main_model:Nullable,selected_models:Vec<Text>,manual_rate_multiplier:Nullable});
dto!(Price {
    id: Nullable,
    channel_id: Text,
    model: Text,
    platform_model: Nullable,
    unit: Nullable,
    currency: Nullable,
    input_price: Nullable,
    output_price: Nullable,
    cache_write_price: Nullable,
    cache_read_price: Nullable,
    image_price: Nullable
});
dto!(Tag {
    id: Text,
    name: Text,
    color: Nullable
});
dto!(ChannelTag {
    channel_id: Text,
    tag_id: Text
});
dto!(TokenTag {
    token_id: Text,
    tag_id: Text
});
dto!(Link {channel_id:Text,group_rate_id:Text,model_key:Text,relation:Text,token_entry_ids:Vec<Text>,evidence_ref:Text});
dto!(Confirmation {channel_id:Text,group_rate_id:Text,category_key:Text,target_tag_keys:Vec<Text>,source_tag_ids:Vec<Text>,review_ref:Text});
dto!(Review {
    channel_id: Text,
    group_rate_id: Text,
    model_key: Text,
    nominal_multiplier: Text,
    already_effective: bool,
    paid_cny: Nullable,
    credited_usd: Nullable,
    currency: Text,
    billing_unit: Text,
    checked_at: Text,
    valid_until: Text,
    evidence_ref: Text
});
dto!(Snapshot {schema:Text,source_instance:Text,source_revision:Text,snapshot_id:Text,exported_at:Text,counts:Counts,channels:Vec<Channel>,group_rates:Vec<Group>,token_entries:Vec<Token>,model_prices:Vec<Price>,tags:Vec<Tag>,channel_tags:Vec<ChannelTag>,token_tags:Vec<TokenTag>,model_links:Vec<Link>,group_confirmations:Vec<Confirmation>,quote_reviews:Vec<Review>});

fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b))
}
fn model(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.len() <= 200
}
fn decimal(v: &str) -> bool {
    let number = v.strip_prefix('-').unwrap_or(v);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    v.len() <= 80
        && number
            .split_once('.')
            .map_or_else(|| digits(number), |(a, b)| digits(a) && digits(b))
}
fn sane(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.len() <= 100_000 && a.iter().all(sane),
        Value::Object(o) => o.values().all(sane),
        Value::String(s) => {
            s.len() <= 2048
                && !s.chars().any(char::is_control)
                && !["bearer ", "sk-", "sk_proj_", "-----begin "]
                    .iter()
                    .any(|p| s.trim().to_ascii_lowercase().starts_with(p) && s.len() > 20)
        }
        _ => true,
    }
}
fn parse(bytes: &[u8]) -> Result<Snapshot> {
    check(bytes.len() <= LIMIT, "size")?;
    // Direct typed decoding preserves duplicate-field errors at every level.
    let s: Snapshot = serde_json::from_slice(bytes).map_err(|_| "contract")?;
    let raw = serde_json::to_value(&s).map_err(|_| "contract")?;
    // Serde also accepts positional structs and omitted Option fields. Only the
    // named, complete wire format is valid, including explicit nulls.
    check(
        raw == serde_json::from_slice::<Value>(bytes).map_err(|_| "contract")?,
        "contract",
    )?;
    check(
        sane(&raw)
            && s.schema == "apw.catalog.v1"
            && key(&s.source_instance)
            && key(&s.source_revision)
            && key(&s.snapshot_id)
            && s.exported_at.parse::<DateTime<Utc>>().is_ok(),
        "manifest",
    )?;
    for (name, n) in raw["counts"].as_object().unwrap() {
        check(
            raw[name].as_array().unwrap().len() as u64 == n.as_u64().unwrap(),
            "count_mismatch",
        )?;
    }
    drop(raw);
    check(
        !s.channels.is_empty() && s.channels.len() <= 2000,
        "channel_count",
    )?;
    let mut channels = BTreeMap::new();
    for c in &s.channels {
        check(
            key(&c.id)
                && channels.insert(&c.id, c).is_none()
                && !c.name.trim().is_empty()
                && c.balance_scale.as_deref().is_none_or(decimal),
            "channel",
        )?;
        if let Some(url) = &c.base_url {
            check(
                validate_source_url(url).is_ok()
                    && normalize_entry(url).is_ok()
                    && !url.contains(['\\', '%'])
                    && !url.chars().any(char::is_whitespace),
                "unsafe_url",
            )?;
        }
    }
    for c in &s.channels {
        let mut current = c;
        let mut seen = BTreeSet::new();
        while let Some(parent) = &current.parent_channel_id {
            check(seen.insert(parent), "parent_cycle")?;
            current = channels.get(parent).ok_or("parent_missing")?;
        }
    }
    let mut groups = BTreeMap::new();
    let mut tokens = BTreeMap::new();
    let mut tags = BTreeSet::new();
    for g in &s.group_rates {
        check(
            key(&g.id)
                && groups.insert(&g.id, g).is_none()
                && channels.contains_key(&g.channel_id)
                && g.rate.as_deref().is_none_or(decimal),
            "group",
        )?;
    }
    for t in &s.token_entries {
        check(
            key(&t.id)
                && tokens.insert(&t.id, t).is_none()
                && channels.contains_key(&t.channel_id)
                && t.manual_rate_multiplier.as_deref().is_none_or(decimal),
            "token_meta",
        )?;
    }
    let mut prices = BTreeSet::new();
    for p in &s.model_prices {
        check(
            channels.contains_key(&p.channel_id)
                && !p.model.is_empty()
                && p.id.as_deref().is_none_or(key)
                && prices.insert(
                    match &p.id {
                        Some(id) => json!([id]),
                        None => {
                            json!([p.channel_id, p.model, p.platform_model, p.unit, p.currency])
                        }
                    }
                    .to_string(),
                )
                && [
                    &p.input_price,
                    &p.output_price,
                    &p.cache_write_price,
                    &p.cache_read_price,
                    &p.image_price,
                ]
                .iter()
                .all(|v| v.as_deref().is_none_or(decimal)),
            "price",
        )?;
    }
    for t in &s.tags {
        check(key(&t.id) && tags.insert(&t.id), "tag")?;
    }
    let mut pairs = BTreeSet::new();
    for x in &s.channel_tags {
        check(
            channels.contains_key(&x.channel_id)
                && tags.contains(&x.tag_id)
                && pairs.insert((&x.channel_id, &x.tag_id)),
            "channel_tag",
        )?;
    }
    let mut token_pairs = BTreeSet::new();
    for x in &s.token_tags {
        check(
            tokens.contains_key(&x.token_id)
                && tags.contains(&x.tag_id)
                && token_pairs.insert((&x.token_id, &x.tag_id)),
            "token_tag",
        )?;
    }
    let mut links = BTreeSet::new();
    for l in &s.model_links {
        check(
            groups
                .get(&l.group_rate_id)
                .is_some_and(|g| g.channel_id == l.channel_id)
                && model(&l.model_key)
                && links.insert((&l.group_rate_id, &l.model_key))
                && !l.evidence_ref.trim().is_empty()
                && matches!(l.relation.as_str(), "main" | "selected" | "explicit")
                && (!l.token_entry_ids.is_empty() || l.relation == "explicit"),
            "model_link",
        )?;
        let mut seen = BTreeSet::new();
        for id in &l.token_entry_ids {
            let t = tokens.get(id).ok_or("missing_token")?;
            check(
                seen.insert(id)
                    && t.channel_id == l.channel_id
                    && match l.relation.as_str() {
                        "main" => t.main_model.as_ref() == Some(&l.model_key),
                        "selected" => t.selected_models.contains(&l.model_key),
                        _ => true,
                    },
                "link_evidence",
            )?;
        }
    }
    let mut confirmed = BTreeSet::new();
    for x in &s.group_confirmations {
        let mut ids = BTreeSet::new();
        let mut keys = BTreeSet::new();
        check(
            groups
                .get(&x.group_rate_id)
                .is_some_and(|g| g.channel_id == x.channel_id)
                && confirmed.insert(&x.group_rate_id)
                && valid_key(&x.category_key)
                && !x.review_ref.trim().is_empty()
                && x.target_tag_keys
                    .iter()
                    .all(|k| valid_key(k) && keys.insert(k))
                && x.source_tag_ids.iter().all(|id| {
                    tags.contains(id)
                        && ids.insert(id)
                        && (pairs.contains(&(&x.channel_id, id))
                            || s.token_tags.iter().any(|t| {
                                t.tag_id == *id && tokens[&t.token_id].channel_id == x.channel_id
                            }))
                })
                && (keys.is_empty() || !ids.is_empty()),
            "confirmation",
        )?;
    }
    let mut reviewed = BTreeSet::new();
    for q in &s.quote_reviews {
        check(
            groups
                .get(&q.group_rate_id)
                .is_some_and(|g| g.channel_id == q.channel_id)
                && links.contains(&(&q.group_rate_id, &q.model_key))
                && reviewed.insert((&q.group_rate_id, &q.model_key))
                && !q.evidence_ref.trim().is_empty(),
            "quote_link",
        )?;
        q.rank(Utc::now())?;
    }
    Ok(s)
}
impl Review {
    fn rank(&self, now: DateTime<Utc>) -> Result<String> {
        let num = |s: &str| {
            check(decimal(s), "decimal")?;
            rust_decimal::Decimal::from_str_exact(s).map_err(|_| "decimal")
        };
        let q = QuoteInput {
            nominal_multiplier: Some(num(&self.nominal_multiplier)?),
            paid_cny: self.paid_cny.as_deref().map(num).transpose()?,
            credited_usd: self.credited_usd.as_deref().map(num).transpose()?,
            already_effective: self.already_effective,
            currency: Some(self.currency.clone()),
            billing_unit: Some(self.billing_unit.clone()),
            checked_at: Some(self.checked_at.parse().map_err(|_| "checked_at")?),
            valid_until: Some(self.valid_until.parse().map_err(|_| "valid_until")?),
        };
        q.validate(now).map_err(|_| "quote_invalid")?;
        q.evaluate(now)
            .effective_multiplier
            .ok_or("quote_unverified")
    }
}
