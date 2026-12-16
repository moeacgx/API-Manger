//! 旧系统的白名单快照契约；不接受数据库、凭据或任意 JSON 字符串。
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

macro_rules! record {
    ($name:ident { $($field:ident: $ty:ty),* $(,)? }) => {
        #[derive(Clone, Debug, Deserialize, Serialize)]
        #[serde(deny_unknown_fields)]
        pub(crate) struct $name { $(pub $field: $ty),* }
    };
}
record!(Snapshot {
    version: u32,
    sanitized: bool,
    sources: Vec<Source>,
    review: Review
});
record!(Source {
    instance: String,
    code_revision: String,
    channels: Vec<Channel>,
    group_rates: Vec<GroupRate>,
    tokens: Vec<Token>,
    model_prices: Vec<ModelPrice>,
    tags: Vec<Tag>,
    channel_tags: Vec<ObjectTag>,
    token_tags: Vec<ObjectTag>,
    targets: Vec<Target>,
    rules: Vec<Rule>,
    destinations: Vec<Destination>,
    sub2_bindings: Vec<Binding>,
    gateway_bindings: Vec<GatewayBinding>
});
record!(Channel {
    id: u64, parent_channel_id: Option<u64>, account_label: Option<String>,
    name: String, official_url: String, balance_scale: Option<Decimal>
});
record!(GroupRate {
    id: u64, channel_id: u64, upstream_id: Option<String>, code: Option<String>,
    name: String, rate: Option<Decimal>
});
record!(Token {
    id: u64, channel_id: u64, group_rate_ids: Vec<u64>,
    cached_models: Vec<String>, selected_models: Vec<String>,
    model_mappings: BTreeMap<String, String>, is_manual: bool
});
record!(ModelPrice {
    id: u64, channel_id: u64, model: String, platform_model: Option<String>,
    input_price: Option<Decimal>, output_price: Option<Decimal>,
    cache_write_price: Option<Decimal>, cache_read_price: Option<Decimal>, image_price: Option<Decimal>
});
record!(Tag {
    id: u64,
    name: String
});
record!(ObjectTag {
    object_id: u64,
    tag_id: u64
});
record!(Target {
    id: u64,
    name: String,
    official_url: String
});
record!(Rule {
    id: u64,
    name: String,
    enabled: bool,
    match_kind: MatchKind
});
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MatchKind {
    Keyword,
    Regex,
    Other,
}
// 主表及目的地表里的多分组 JSON 必须先展开；不保留 regex 正文或策略开关。
record!(Destination {
    rule_id: u64,
    target_id: u64,
    group: String
});
record!(Binding {
    id: u64, token_id: u64, target_id: u64, rule_id: Option<u64>, group: String,
    remote_id: String, schedulable: bool, manual: bool, manually_disabled: bool
});
record!(GatewayBinding {
    id: u64,
    rule_id: u64,
    enabled: bool
});
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Review {
    pub tag_mappings: Vec<TagMapping>,
    pub prices: Vec<PriceReview>,
    pub rule_tags: Vec<RuleTags>,
    pub target_mappings: Vec<TargetMapping>,
    pub candidates: Vec<Candidate>,
    #[serde(default)]
    pub group_tags: Vec<GroupTagSelection>,
    #[serde(default)]
    pub rules: Vec<ReviewedRule>,
}
/// 新规则语义由管理员逐项重建；不解释旧关键字/正则，也不继承旧权限。
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedRule {
    pub instance: String,
    pub rule_id: u64,
    pub target_id: u64,
    pub group: String,
    pub semantics: String,
    pub registration_version: i64,
    #[serde(deserialize_with = "reviewed_spec")]
    pub spec: api_manger_intake::domain::RuleSpec,
}

fn reviewed_spec<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<api_manger_intake::domain::RuleSpec, D::Error> {
    let spec = api_manger_intake::domain::RuleSpec::deserialize(deserializer)?;
    if spec.max_multiplier.is_none() {
        return Err(serde::de::Error::custom(
            "reviewed rules require an explicit multiplier cap",
        ));
    }
    Ok(spec)
}
record!(GroupTagSelection {
    instance: String,
    group_rate_id: u64,
    category_key: String,
    stable_tags: Vec<String>
});
record!(TagMapping {
    instance: String,
    tag_id: u64,
    stable_tag: String
});
record!(RuleTags { instance: String, rule_id: u64, stable_tags: Vec<String> });
record!(TargetMapping {
    instance: String,
    target_id: u64,
    candidate_id: String
});
record!(Candidate {
    id: String, official_url: String, groups: Vec<String>, version: u64,
    manual: bool, manually_disabled: bool
});
// 独立复核记录不来自 BalanceScale；精确到旧分组和模型，不传播到整组。
record!(PriceReview {
    instance: String,
    group_rate_id: u64,
    model: String,
    evidence_ref: String,
    verified: bool,
    currency: String,
    unit: String,
    paid_cny: Decimal,
    credited_usd: Decimal
});
