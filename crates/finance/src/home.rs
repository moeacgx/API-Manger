//! 有界运营首页/详情只读投影；可信端口在同一事务中锁定当前身份、登记及来源。
use crate::{
    BillingRule, Evidence, ExchangeRate, Input, Provenance, Report, Scope, Side, Window, reconcile,
};
use rust_decimal::Decimal;
use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use std::{collections::BTreeSet, future::Future, io::Write, time::Duration};

pub const MAX_TARGETS: usize = 20;
pub const MAX_RECORDS: usize = 5_000;
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
pub const TRAFFIC_SOURCE_PREFIX: &str = "traffic-observation:";
pub const READ_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Disabled,
    Unauthenticated,
    Denied,
    Invalid,
    Limit,
    ScopeMismatch,
    OverlappingScopes,
    Unavailable,
    Calculation(crate::Error),
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Basis {
    pub scope: Scope,
    pub upstream_model: String,
    pub currency: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Namespace {
    pub side: Side,
    pub source: String,
    pub instance_id: String,
    pub binding_generation: u64,
}
impl Namespace {
    fn of(e: &Evidence) -> Self {
        Self {
            side: e.side.clone(),
            source: e.source.clone(),
            instance_id: e.instance_id.clone(),
            binding_generation: e.binding_generation,
        }
    }
}

/// 仅由正式会话/登记适配器生成，不从 HTTP 反序列化；来源允许集也必须锁定核验。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registration {
    pub basis: Basis,
    pub revision: u64,
    pub namespaces: BTreeSet<Namespace>,
    pub provenance: Provenance,
    pub max_age_seconds: i64,
    pub billing_rules: Vec<BillingRule>,
    pub exchange_rates: Vec<ExchangeRate>,
    pub low_margin: Decimal,
    pub cache_deviation: Decimal,
    pub minimum_samples: usize,
}

/// 来源端口对本次精确范围快照的声明，不是客户端上报的 complete 布尔值。
pub struct Snapshot {
    pub registration: Registration,
    pub input: Input,
    pub updated_at: i64,
    pub frozen_at: i64,
    pub watermark: i64,
    pub scope_complete: bool,
    pub traffic: Option<TrafficObservation>,
}

/// 固定 #18 合同的观察性投影。无费用或可计费样本字段，永远不能证明实付。
#[derive(Clone, Debug, Serialize)]
pub struct TrafficObservation {
    pub basis: Basis,
    pub evidence: Evidence,
    pub received_at: i64,
    pub window: Window,
    pub upstream_calls: u64,
    pub upstream_status_samples: u64,
    pub upstream_429: u64,
    pub failed_attempts: u64,
    pub channel_attempts: u64,
    pub conflicting: bool,
    pub stale: bool,
    pub trial_passed: bool,
}

/// 必须在事务内锁定正式会话、权限、登记和全部来源 fence，锁保持至 commit。
/// 禁止永真生产实现、旧 Bearer、客户端 is_admin 和缓存许可；撤权/重绑争用同一锁。
pub trait TrustedHomePorts: Send + Sync {
    type Subject: Sync;
    fn now(&self) -> i64;
    /// 投影完成后、提交前核验同一当前身份；必须显式实现，无默认放行。
    /// 正式端口须复用原Cookie的数据库时钟校验，不续期、不重新解析目标或扩大锁范围。
    fn confirm_current(
        &self,
        tx: &mut PgConnection,
        subject: &Self::Subject,
    ) -> impl Future<Output = Result<(), Error>> + Send;
    fn resolve(
        &self,
        tx: &mut PgConnection,
        subject: &Self::Subject,
        target: &str,
    ) -> impl Future<Output = Result<Registration, Error>> + Send;
    /// 组合入口带确切选择器；默认保持旧端口行为，正式端口再核验持久封窗。
    fn load_target(
        &self,
        tx: &mut PgConnection,
        subject: &Self::Subject,
        target: &str,
        registration: &Registration,
        as_of: i64,
    ) -> impl Future<Output = Result<Snapshot, Error>> + Send {
        let _ = (subject, target, as_of);
        self.load(tx, registration)
    }
    /// 仅从本地可信账本读取有界快照，不能现场访问下游。超限须失败，不能截断伪装完整。
    fn load(
        &self,
        tx: &mut PgConnection,
        registration: &Registration,
    ) -> impl Future<Output = Result<Snapshot, Error>> + Send;
}

#[derive(Clone)]
pub struct HomeReader<P> {
    pool: PgPool,
    ports: Option<P>,
}
impl<P: TrustedHomePorts> HomeReader<P> {
    pub fn new(pool: PgPool, ports: Option<P>) -> Self {
        Self { pool, ports }
    }

    pub async fn detail(&self, subject: &P::Subject, target: &str) -> Result<Detail, Error> {
        let mut home = self.home(subject, &[target.to_owned()]).await?;
        home.items.pop().ok_or(Error::Unavailable)
    }

    /// 浏览器只允许提交登记选择器；不接受实例、来源、币种、时间或可信状态 DTO。
    pub async fn home(&self, subject: &P::Subject, targets: &[String]) -> Result<Home, Error> {
        let ports = self.ports.as_ref().ok_or(Error::Disabled)?;
        if targets.is_empty() || targets.len() > MAX_TARGETS {
            return Err(Error::Limit);
        }
        if targets.iter().any(|s| !identifier(s))
            || targets.iter().collect::<BTreeSet<_>>().len() != targets.len()
        {
            return Err(Error::Invalid);
        }
        tokio::time::timeout(READ_TIMEOUT, async {
            let mut tx = self.pool.begin().await?;
            sqlx::query("SET LOCAL statement_timeout = '4000ms'")
                .execute(&mut *tx)
                .await?;
            // 固定顺序锁定全部目标，避免不同首页选择顺序造成死锁。
            let mut ordered = targets.to_vec();
            ordered.sort();
            let mut registrations = Vec::new();
            for target in &ordered {
                let registration = ports.resolve(&mut tx, subject, target).await?;
                validate_registration(&registration)?;
                registrations.push(registration);
            }
            validate_distinct(&registrations)?;
            let as_of = ports.now();
            let mut items = Vec::new();
            let mut seen_evidence = BTreeSet::new();
            for (target, registration) in ordered.into_iter().zip(registrations) {
                let snapshot = ports
                    .load_target(&mut tx, subject, &target, &registration, as_of)
                    .await?;
                let item = project(target, &registration, snapshot, as_of)?;
                for evidence in &item.evidence {
                    if !seen_evidence.insert(evidence.clone()) {
                        return Err(Error::OverlappingScopes);
                    }
                }
                items.push(item);
            }
            // 包括全部快照、可选观察及核算的耗时；结果尚未交给调用者。
            ports.confirm_current(&mut tx, subject).await?;
            tx.commit().await?;
            Ok(Home { as_of, items })
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }
}

#[derive(Debug, Serialize)]
pub struct Home {
    pub as_of: i64,
    /// 各自的范围独立展示；无跨目标求和、全站毛利、全局完整覆盖或拼接倍率。
    pub items: Vec<Detail>,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
pub enum State {
    Complete,
    Insufficient,
    Stale,
    NoRecords,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
pub enum SuggestionKind {
    ReviewLoss,
    ReviewLowMargin,
    ReviewCoverage,
    ReviewOnlineErrors,
    ReviewObservation,
    TrialIsNotOnlineHealth,
}
#[derive(Debug, Serialize)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    pub reason: &'static str,
    pub evidence: Vec<Evidence>,
    pub window: Window,
    pub requires_human_review: bool,
}
#[derive(Debug, Serialize)]
pub struct TrafficView {
    pub observation: TrafficObservation,
    pub complete: bool,
    pub stable_sample: bool,
    pub suitability: &'static str,
}
#[derive(Debug, Serialize)]
pub struct Detail {
    pub target: String,
    pub basis: Basis,
    pub authorization_revision: u64,
    pub provenance: Provenance,
    pub as_of: i64,
    pub updated_at: i64,
    pub frozen_at: i64,
    pub watermark: i64,
    pub scope_complete: bool,
    pub state: State,
    pub report: Option<Report>,
    /// 包含请求、尝试、覆盖及账单键，按同一许可端口可回查，不是原始响应或 URL。
    pub evidence: Vec<Evidence>,
    pub traffic: Option<TrafficView>,
    pub suggestions: Vec<Suggestion>,
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && !s.contains("://")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
}
fn validate_registration(r: &Registration) -> Result<(), Error> {
    let s = &r.basis.scope;
    if [
        &s.instance_id,
        &s.channel_id,
        &s.group_id,
        &s.model,
        &s.purpose,
        &r.basis.upstream_model,
    ]
    .into_iter()
    .any(|v| !identifier(v))
        || s.binding_generation == 0
        || s.binding_generation > i64::MAX as u64
        || s.window.start < 0
        || s.window.start >= s.window.end
        || r.revision == 0
        || r.max_age_seconds <= 0
        || r.max_age_seconds > 86_400
        || r.namespaces.is_empty()
        || r.namespaces.len() > 8
        || r.billing_rules.is_empty()
        || r.billing_rules.len() > 32
        || r.exchange_rates.len() > 32
        || r.minimum_samples == 0
        || r.minimum_samples > 10_000
        || r.low_margin < Decimal::ZERO
        || r.low_margin > Decimal::ONE
        || r.cache_deviation < Decimal::ZERO
        || r.cache_deviation > Decimal::from(100)
        || r.basis.currency.len() != 3
        || !r.basis.currency.bytes().all(|b| b.is_ascii_uppercase())
        || r.namespaces.iter().any(|n| {
            !identifier(&n.source) || !identifier(&n.instance_id) || n.binding_generation == 0
        })
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// 共享只读入口可在展示登记前复用与详情相同的登记范围校验。
pub fn registration_is_valid(registration: &Registration) -> bool {
    validate_registration(registration).is_ok()
}

fn validate_distinct(rows: &[Registration]) -> Result<(), Error> {
    for (i, a) in rows.iter().enumerate() {
        for b in &rows[..i] {
            let mut left = a.basis.scope.clone();
            left.window = b.basis.scope.window.clone();
            // 即使币种/上游名/来源不同也不能把同一请求范围重复计入首页。
            if left == b.basis.scope
                && a.basis.scope.window.start < b.basis.scope.window.end
                && b.basis.scope.window.start < a.basis.scope.window.end
            {
                return Err(Error::OverlappingScopes);
            }
        }
    }
    Ok(())
}

fn project(
    target: String,
    r: &Registration,
    snapshot: Snapshot,
    as_of: i64,
) -> Result<Detail, Error> {
    if snapshot.registration != *r
        || snapshot.input.currency != r.basis.currency
        || snapshot.input.window != r.basis.scope.window
        || snapshot.input.provenance != r.provenance
    {
        return Err(Error::ScopeMismatch);
    }
    if snapshot.updated_at < 0
        || snapshot.updated_at > as_of
        || snapshot.frozen_at < 0
        || snapshot.frozen_at > snapshot.updated_at
        || snapshot.watermark < 0
        || snapshot.watermark > snapshot.frozen_at
    {
        return Err(Error::Invalid);
    }
    let input = &snapshot.input;
    let count = input
        .requests
        .len()
        .checked_add(input.attempts.len())
        .and_then(|n| n.checked_add(input.bills.len()))
        .and_then(|n| n.checked_add(input.attempt_coverage.len()))
        .ok_or(Error::Limit)?;
    if count > MAX_RECORDS || input.rules.len() > 32 || input.exchange_rates.len() > 32 {
        return Err(Error::Limit);
    }
    check_size(input)?;
    let mut evidence = BTreeSet::new();
    let mut check = |e: &Evidence, scope: &Scope| -> Result<(), Error> {
        if scope != &r.basis.scope
            || !r.namespaces.contains(&Namespace::of(e))
            || !identifier(&e.record_id)
        {
            return Err(Error::ScopeMismatch);
        }
        evidence.insert(e.clone());
        Ok(())
    };
    for v in &input.requests {
        check(&v.evidence, &v.scope)?;
    }
    for v in &input.attempts {
        check(&v.evidence, &v.scope)?;
        check(&v.request, &v.scope)?;
    }
    for v in &input.bills {
        check(&v.evidence, &v.scope)?;
        check(&v.attempt, &v.scope)?;
    }
    for v in &input.attempt_coverage {
        check(&v.evidence, &v.scope)?;
        check(&v.request, &v.scope)?;
        match &v.state {
            crate::CoverageState::Complete { attempt_ids } => {
                for e in attempt_ids {
                    check(e, &v.scope)?;
                }
            }
            crate::CoverageState::Incomplete { known_attempt_ids } => {
                for e in known_attempt_ids {
                    check(e, &v.scope)?;
                }
            }
            crate::CoverageState::NoBillableAttempts => {}
        }
    }
    let stale = snapshot.updated_at > 0
        && as_of
            .checked_sub(snapshot.updated_at)
            .ok_or(Error::Invalid)?
            > r.max_age_seconds;
    let scope_complete =
        snapshot.scope_complete && snapshot.watermark >= r.basis.scope.window.end && !stale;
    let mut report = if input.requests.is_empty() {
        None
    } else {
        Some(reconcile(input).map_err(Error::Calculation)?)
    };
    if !scope_complete && let Some(report) = &mut report {
        for total in [
            &mut report.revenue,
            &mut report.actual_cost,
            &mut report.reconciled_cost,
            &mut report.estimated_cost,
        ] {
            total.total = None;
        }
        report.gross_profit = None;
        report.gross_margin = None;
        report.multiplier.value = None;
        report.multiplier.coverage = None;
        report.multiplier.real_coverage = None;
        report.multiplier.state = crate::MultiplierState::PartialCoverage;
        report.advice.clear();
        for row in &mut report.requests {
            row.gross_profit = None;
            row.gross_margin = None;
        }
    }
    let state = if report.is_none() {
        State::NoRecords
    } else if stale {
        State::Stale
    } else if scope_complete
        && report.as_ref().is_some_and(|p| {
            p.actual_cost.total.is_some()
                && p.reconciled_cost.total.is_some()
                && p.revenue.total.is_some()
        })
    {
        State::Complete
    } else {
        State::Insufficient
    };
    let evidence: Vec<_> = evidence.into_iter().collect();
    let mut suggestions = Vec::new();
    let mut advise = |kind, reason, evidence: Vec<Evidence>| {
        suggestions.push(Suggestion {
            kind,
            reason,
            evidence,
            window: r.basis.scope.window.clone(),
            requires_human_review: true,
        });
    };
    if state != State::Complete {
        advise(
            SuggestionKind::ReviewCoverage,
            "missing_stale_or_unclosed_financial_evidence",
            evidence.clone(),
        );
    }
    if state == State::Complete {
        let report = report.as_ref().ok_or(Error::Invalid)?;
        if report.gross_profit.is_some_and(|v| v < Decimal::ZERO) {
            advise(
                SuggestionKind::ReviewLoss,
                "confirmed_cost_exceeds_final_revenue",
                evidence.clone(),
            );
        } else if report.gross_margin.is_some_and(|v| v < input.low_margin) {
            advise(
                SuggestionKind::ReviewLowMargin,
                "confirmed_margin_below_configured_threshold",
                evidence.clone(),
            );
        }
    }
    let traffic = if let Some(mut t) = snapshot.traffic {
        if t.basis != r.basis
            || t.window != r.basis.scope.window
            || !t.evidence.source.starts_with(TRAFFIC_SOURCE_PREFIX)
            || t.evidence.source.len() <= TRAFFIC_SOURCE_PREFIX.len()
            || t.evidence.instance_id != r.basis.scope.instance_id
            || t.evidence.binding_generation != r.basis.scope.binding_generation
            || r.namespaces.iter().any(|n| n.source == t.evidence.source)
            || !identifier(&t.evidence.record_id)
            || t.received_at < 0
            || t.received_at > as_of
            || t.upstream_429 > t.upstream_status_samples
            || t.upstream_status_samples > t.upstream_calls
            || t.failed_attempts > t.channel_attempts
        {
            return Err(Error::ScopeMismatch);
        }
        t.stale |= as_of - t.received_at > r.max_age_seconds;
        if t.conflicting || t.stale {
            advise(
                SuggestionKind::ReviewObservation,
                "aggregate_observation_stale_or_conflicting",
                vec![t.evidence.clone()],
            );
        } else if t.upstream_429 > 0 || t.failed_attempts > 0 {
            advise(
                SuggestionKind::ReviewOnlineErrors,
                "observed_online_errors_in_incomplete_aggregate",
                vec![t.evidence.clone()],
            );
        }
        if t.trial_passed {
            advise(
                SuggestionKind::TrialIsNotOnlineHealth,
                "trial_success_does_not_prove_live_health",
                vec![t.evidence.clone()],
            );
        }
        Some(TrafficView {
            observation: t,
            complete: false,
            stable_sample: false,
            suitability: "aggregate_only",
        })
    } else {
        None
    };
    Ok(Detail {
        target,
        basis: r.basis.clone(),
        authorization_revision: r.revision,
        provenance: r.provenance.clone(),
        as_of,
        updated_at: snapshot.updated_at,
        frozen_at: snapshot.frozen_at,
        watermark: snapshot.watermark,
        scope_complete,
        state,
        report,
        evidence,
        traffic,
        suggestions,
    })
}

#[cfg(test)]
mod tests;

// 计数写入器提前中止超大快照，避免先分配无限 JSON 缓冲区再检查长度。
fn check_size(input: &Input) -> Result<(), Error> {
    struct Counter(usize);
    impl Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > MAX_BYTES.saturating_sub(self.0) {
                return Err(std::io::Error::other("快照超限"));
            }
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Counter(0), input).map_err(|_| Error::Limit)
}
