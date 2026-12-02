use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Unix 秒，左闭右开；输入必须是精确结算区间，不做模糊时间匹配。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub start: i64,
    pub end: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    MillionTokens,
    Image,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub instance_id: String,
    pub binding_generation: u64,
    pub channel_id: String,
    pub group_id: String,
    pub model: String,
    pub purpose: String,
    pub unit: Unit,
    pub window: Window,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Downstream,
    Upstream,
}

/// 来源命名空间含实例和绑定代数，上下游即使使用相同 record_id 也不是同一证据。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub side: Side,
    pub source: String,
    pub instance_id: String,
    pub binding_generation: u64,
    pub record_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Version {
    pub id: String,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Money {
    pub amount: Decimal,
    pub currency: Option<String>,
    pub fx: Option<Version>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExchangeRate {
    pub version: Version,
    pub from: String,
    pub to: String,
    pub rate: Decimal,
    pub source: String,
    pub date: String,
    pub valid: Window,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Component {
    InputMiss,
    CacheRead,
    CacheWrite,
    Output,
    Image,
}

/// Token 数是原始 Token，不是百万；生图是次数。组件必须互斥。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    pub component: Component,
    pub quantity: Decimal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputBasis {
    Exclusive,
    IncludesCache,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meter {
    pub input_basis: InputBasis,
    pub items: Vec<Usage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    pub component: Component,
    pub price: Money,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BillingRule {
    pub version: Version,
    pub model: String,
    pub purpose: String,
    pub unit: Unit,
    pub valid: Window,
    pub estimated: Vec<Rate>,
    pub reference: Vec<Rate>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub evidence: Evidence,
    pub scope: Scope,
    pub rule: Version,
    pub authorized: bool,
    pub final_revenue: Option<Money>,
    pub meter: Meter,
}

/// 已授权下游计量源对一个请求的终态覆盖证明，尝试键应由源端稳定生成。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageState {
    Complete { attempt_ids: Vec<Evidence> },
    NoBillableAttempts,
    Incomplete { known_attempt_ids: Vec<Evidence> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptCoverage {
    pub evidence: Evidence,
    pub request: Evidence,
    pub scope: Scope,
    pub authorized: bool,
    pub state: CoverageState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Success,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    pub evidence: Evidence,
    pub request: Evidence,
    pub scope: Scope,
    pub rule: Version,
    pub outcome: Outcome,
    pub meter: Meter,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BillState {
    Paid,
    Reconciled,
    Pending,
    Disputed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Charge {
    pub component: Component,
    pub money: Money,
}

/// 一个尝试只有一份最终结算，修订是整份替代；多条费用先由适配器归为互斥组件。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bill {
    pub evidence: Evidence,
    pub attempt: Evidence,
    pub scope: Scope,
    pub rule: Version,
    pub settlement_id: String,
    pub revision: u64,
    pub state: BillState,
    pub complete: bool,
    pub charges: Vec<Charge>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Synthetic,
    Observed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub provenance: Provenance,
    pub currency: String,
    pub window: Window,
    pub minimum_samples: usize,
    pub low_margin: Decimal,
    pub cache_deviation: Decimal,
    pub rules: Vec<BillingRule>,
    pub exchange_rates: Vec<ExchangeRate>,
    pub requests: Vec<Request>,
    pub attempt_coverage: Vec<AttemptCoverage>,
    pub attempts: Vec<Attempt>,
    pub bills: Vec<Bill>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Error {
    Invalid(&'static str),
    Overflow,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub evidence: Evidence,
    pub reason: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Conversion {
    pub evidence: Evidence,
    pub original: Money,
    pub converted: Decimal,
    pub rate: ExchangeRate,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Total {
    pub known_amount: Decimal,
    pub known_records: usize,
    pub expected_records: usize,
    /// 不完整时只有已知小计；不得把小计伪装成完整总额。
    pub total: Option<Decimal>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RequestResult {
    pub evidence: Evidence,
    pub scope: Scope,
    pub rule: Version,
    pub attempts: usize,
    pub expected_attempts: Option<usize>,
    pub coverage: CoverageStatus,
    pub coverage_ratio: Option<Decimal>,
    pub actual_known_cost: Decimal,
    pub reconciled_known_cost: Decimal,
    pub revenue: Option<Decimal>,
    pub actual_cost: Option<Decimal>,
    pub estimated_cost: Option<Decimal>,
    pub reconciled_cost: Option<Decimal>,
    pub reference_cost: Option<Decimal>,
    pub actual_components: BTreeMap<Component, Decimal>,
    pub estimated_components: BTreeMap<Component, Decimal>,
    pub bill_evidence: Vec<Evidence>,
    pub gross_profit: Option<Decimal>,
    pub gross_margin: Option<Decimal>,
    pub(crate) basis: ResultBasis,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageStatus {
    Complete,
    NoBillableAttempts,
    Incomplete,
    Unknown,
    Conflict,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum MultiplierState {
    Complete,
    PartialCoverage,
    InsufficientSamples,
    NoComparableSamples,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ResultBasis {
    pub report_currency: String,
    pub benchmark_version: Version,
    pub group_id: String,
    pub model: String,
    pub purpose: String,
    pub unit: Unit,
    pub provenance: Provenance,
    pub eligible_group_requests: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Multiplier {
    pub numerator: Decimal,
    pub denominator: Decimal,
    pub included_requests: usize,
    pub eligible_requests: usize,
    pub minimum_samples: usize,
    pub value: Option<Decimal>,
    pub state: MultiplierState,
    pub coverage: Option<Decimal>,
    pub currency: String,
    pub benchmark_version: Version,
    pub group_id: String,
    pub model: String,
    pub purpose: String,
    pub unit: Unit,
    pub provenance: Provenance,
    pub window: Window,
    /// 合成数据永远没有真实线上覆盖。
    pub real_coverage: Option<Decimal>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum AdviceKind {
    LowMargin,
    CacheCostDeviation,
    PersistentLoss,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Advice {
    pub kind: AdviceKind,
    pub evidence: Vec<Evidence>,
    pub windows: Vec<Window>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub provenance: Provenance,
    pub currency: String,
    pub window: Window,
    pub request_count: usize,
    pub attempt_count: usize,
    pub revenue: Total,
    pub actual_cost: Total,
    pub estimated_cost: Total,
    pub reconciled_cost: Total,
    pub gross_profit: Option<Decimal>,
    pub gross_margin: Option<Decimal>,
    pub multiplier: Multiplier,
    pub requests: Vec<RequestResult>,
    pub issues: Vec<Issue>,
    pub conversions: Vec<Conversion>,
    pub advice: Vec<Advice>,
}
