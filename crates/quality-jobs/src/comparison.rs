//! 渠道对比的纯计算层；数据库负责先完成当前权限和稳定身份核验。
use crate::{Error, domain::Source};
use api_manger_quality::{CheckKind, ModelBinding, Outcome, Reason};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_ROUNDS: usize = 1000;
pub const CONTRACT_VERSION: &str = "channel-comparison-v1";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ComparisonQuery {
    pub plan_version: i64,
    pub model: String,
    pub check_kind: CheckKind,
    pub source: Source,
    pub from: DateTime<Utc>,
    pub until: DateTime<Utc>,
    pub timezone: String,
    pub executor_version: String,
    pub check_version: String,
    pub sample_bank_version: String,
    pub mapping_version: String,
    pub channel_id: Option<String>,
    #[serde(default)]
    pub unknown_channel: bool,
    pub date: Option<NaiveDate>,
    pub after: Option<i64>,
    pub limit: Option<usize>,
}

fn text(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 200 && !value.chars().any(char::is_control)
}

impl ComparisonQuery {
    pub fn validate(&self) -> Result<(), Error> {
        if self.plan_version <= 0
            || self.from >= self.until
            || self.until - self.from > Duration::days(31)
            || !(1970..=9998).contains(&self.from.year())
            || !(1970..=9998).contains(&self.until.year())
            || !matches!(
                self.timezone.as_str(),
                "UTC" | "Asia/Shanghai" | "Asia/Singapore"
            )
            || [
                &self.model,
                &self.executor_version,
                &self.check_version,
                &self.sample_bank_version,
                &self.mapping_version,
            ]
            .iter()
            .any(|v| !text(v))
            || self.channel_id.as_deref().is_some_and(|v| !text(v))
            || (self.channel_id.is_some() && self.unknown_channel)
            || self.after.is_some_and(|v| v < 0)
            || self.limit.is_some_and(|v| !(1..=100).contains(&v))
        {
            return Err(Error::Invalid);
        }
        if self.date.is_some_and(|date| {
            date < self.day(self.from) || date > self.day(self.until - Duration::nanoseconds(1))
        }) {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn day(&self, time: DateTime<Utc>) -> NaiveDate {
        (time + Duration::hours(if self.timezone == "UTC" { 0 } else { 8 })).date_naive()
    }

    fn dates(&self) -> Result<Vec<NaiveDate>, Error> {
        self.validate()?;
        let mut date = self.day(self.from);
        let last = self.day(self.until - Duration::nanoseconds(1));
        let mut dates = Vec::new();
        while date <= last {
            dates.push(date);
            date = date.succ_opt().ok_or(Error::Invalid)?;
        }
        Ok(dates)
    }

    fn selected(&self, channel: &Option<String>, date: NaiveDate) -> bool {
        (self.channel_id.is_some() || self.unknown_channel || self.date.is_some())
            && self
                .channel_id
                .as_ref()
                .is_none_or(|id| channel.as_ref() == Some(id))
            && (!self.unknown_channel || channel.is_none())
            && self.date.is_none_or(|day| day == date)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum MetricState {
    Ready,
    LowSample,
    NoData,
}

fn state(count: usize, minimum: usize) -> MetricState {
    match count {
        0 => MetricState::NoData,
        n if n < minimum => MetricState::LowSample,
        _ => MetricState::Ready,
    }
}

#[derive(Debug, Serialize)]
struct Metrics {
    rounds: usize,
    passed: usize,
    failed: usize,
    completed: usize,
    insufficient_evidence: usize,
    not_configured: usize,
    not_applicable: usize,
    budget_exhausted: usize,
    attempted_samples: Option<usize>,
    timed_success_samples: usize,
    p95_latency_ms: Option<u64>,
    pass_rate: Option<f64>,
    pass_rate_state: MetricState,
    latency_state: MetricState,
    attempts_state: MetricState,
    output_speed: output_speed::Summary,
}

struct RoundMetrics {
    outcome: Outcome,
    attempted: usize,
    latencies: Vec<u64>,
}

#[derive(Default)]
struct Accumulator {
    counts: [usize; 6],
    attempted: usize,
    latencies: Vec<u64>,
    output_speed: output_speed::Accumulator,
}

impl Accumulator {
    fn add(&mut self, round: &RoundMetrics) {
        let slot = match round.outcome {
            Outcome::Passed => 0,
            Outcome::Failed => 1,
            Outcome::InsufficientEvidence => 2,
            Outcome::NotConfigured => 3,
            Outcome::NotApplicable => 4,
            Outcome::BudgetExhausted => 5,
        };
        self.counts[slot] += 1;
        self.attempted += round.attempted;
        self.latencies.extend_from_slice(&round.latencies);
    }

    fn metrics(&self) -> Metrics {
        let [
            passed,
            failed,
            insufficient_evidence,
            not_configured,
            not_applicable,
            budget_exhausted,
        ] = self.counts;
        let rounds = self.counts.iter().sum::<usize>();
        let completed = passed + failed;
        let mut latencies = self.latencies.clone();
        latencies.sort_unstable();
        let p95 =
            (!latencies.is_empty()).then(|| latencies[(95 * latencies.len()).div_ceil(100) - 1]);
        Metrics {
            rounds,
            passed,
            failed,
            completed,
            insufficient_evidence,
            not_configured,
            not_applicable,
            budget_exhausted,
            attempted_samples: (rounds > 0).then_some(self.attempted),
            timed_success_samples: latencies.len(),
            p95_latency_ms: p95,
            pass_rate: (completed > 0).then(|| passed as f64 / completed as f64),
            pass_rate_state: state(completed, 10),
            latency_state: state(latencies.len(), 20),
            attempts_state: state(rounds, 1),
            output_speed: self.output_speed.summary(),
        }
    }
}

/// 只能由完成鉴权和登记关联验证的存储层构造；不接受浏览器提交证据。
pub(crate) struct Record {
    pub id: i64,
    pub job_id: String,
    pub round: i32,
    pub recorded_at: DateTime<Utc>,
    pub binding: ModelBinding,
    pub source: Source,
    pub channel_id: Option<String>,
    pub channel_name: Option<String>,
    pub group_id: Option<String>,
    pub group_name: Option<String>,
    pub evidence: Value,
    pub speed_checks: Vec<Vec<SampleSpeed>>,
}

#[derive(Default, Serialize)]
struct Excluded {
    invalid_identity: usize,
    other_model: usize,
    other_source: usize,
    other_version: usize,
    missing_check: usize,
    invalid_evidence: usize,
}

#[derive(Default)]
struct Channel {
    name: Option<String>,
    summary: Accumulator,
    daily: BTreeMap<NaiveDate, Accumulator>,
}

/// 只从逐样本重算；缺失、重复、超限都不能借统计字段补成完整证据。
fn round_metrics(check: &Value) -> Option<RoundMetrics> {
    let outcome: Outcome = serde_json::from_value(check.get("outcome")?.clone()).ok()?;
    let _: Reason = serde_json::from_value(check.get("reason")?.clone()).ok()?;
    let samples = check.get("samples")?.as_array()?;
    if samples.len() > 32 {
        return None;
    }
    let mut ids = BTreeSet::new();
    let mut attempted = 0;
    let mut latencies = Vec::new();
    for sample in samples {
        let id = sample.get("sample_id")?.as_str()?;
        if !text(id) || !ids.insert(id) {
            return None;
        }
        let sent = sample.get("request_attempted")?.as_bool()?;
        attempted += usize::from(sent);
        let sample_outcome: Outcome =
            serde_json::from_value(sample.get("outcome")?.clone()).ok()?;
        // 无计时的成功样本不填零；请求失败的遗留 latency 字段也不参加 P95。
        if sent
            && sample_outcome == Outcome::Passed
            && sample["http_status"]
                .as_u64()
                .is_some_and(|status| (200..300).contains(&status))
            && let (Some(start), Some(end), Some(latency)) = (
                sample["request_started_at_ms"].as_u64(),
                sample["request_ended_at_ms"].as_u64(),
                sample["latency_ms"].as_u64(),
            )
            && end >= start
        {
            latencies.push(latency);
        }
    }
    if check["statistics"]["attempted"].as_u64() != Some(attempted as u64) {
        return None;
    }
    Some(RoundMetrics {
        outcome,
        attempted,
        latencies,
    })
}

pub(crate) fn build(
    key: &str,
    query: &ComparisonQuery,
    records: Vec<Option<Record>>,
    observed_at: DateTime<Utc>,
) -> Result<Value, Error> {
    let dates = query.dates()?;
    if records.len() > MAX_ROUNDS {
        return Err(Error::Invalid);
    }
    let candidate_rounds = records.len();
    let mut excluded = Excluded::default();
    let mut included_rounds = 0;
    let mut channels: BTreeMap<Option<String>, Channel> = BTreeMap::new();
    type GroupKey = (Option<String>, Option<String>);
    type GroupSummary = (Option<String>, Accumulator);
    let mut groups: BTreeMap<GroupKey, GroupSummary> = BTreeMap::new();
    let mut evidence = Vec::new();
    for record in records {
        let Some(record) = record else {
            excluded.invalid_identity += 1;
            continue;
        };
        if record.binding.expected_model != query.model {
            excluded.other_model += 1;
            continue;
        }
        if record.source != query.source {
            excluded.other_source += 1;
            continue;
        }
        // 先登记渠道，使缺测或被排除的版本仍明确显示为无数据。
        let channel = channels.entry(record.channel_id.clone()).or_default();
        channel.name.clone_from(&record.channel_name);
        if !record.evidence.is_object() {
            excluded.invalid_evidence += 1;
            continue;
        }
        if record.binding.mapping_version != query.mapping_version
            || record.evidence["executor_version"] != query.executor_version
        {
            excluded.other_version += 1;
            continue;
        }
        let Some(checks) = record.evidence["checks"]
            .as_array()
            .filter(|v| v.len() <= 7)
        else {
            excluded.invalid_evidence += 1;
            continue;
        };
        let kind = json!(query.check_kind);
        let selected: Vec<_> = checks
            .iter()
            .enumerate()
            .filter(|(_, check)| check["kind"] == kind)
            .collect();
        if selected.is_empty() {
            excluded.missing_check += 1;
            continue;
        }
        if selected.len() != 1 {
            excluded.invalid_evidence += 1;
            continue;
        }
        let (check_index, check) = selected[0];
        if check["check_version"] != query.check_version
            || check["sample_bank_version"] != query.sample_bank_version
        {
            excluded.other_version += 1;
            continue;
        }
        let Some(metrics) = round_metrics(check) else {
            excluded.invalid_evidence += 1;
            continue;
        };
        let date = query.day(record.recorded_at);
        let speeds = record
            .speed_checks
            .get(check_index)
            .map_or(&[][..], Vec::as_slice);
        included_rounds += 1;
        channel.summary.add(&metrics);
        channel.summary.output_speed.add(speeds);
        let daily = channel.daily.entry(date).or_default();
        daily.add(&metrics);
        daily.output_speed.add(speeds);
        if query.selected(&record.channel_id, date) {
            let group = groups
                .entry((record.channel_id.clone(), record.group_id.clone()))
                .or_default();
            group.0.clone_from(&record.group_name);
            group.1.add(&metrics);
            group.1.output_speed.add(speeds);
            let mut single = Accumulator::default();
            single.add(&metrics);
            single.output_speed.add(speeds);
            evidence.push(json!({
                "id":record.id,"job_id":record.job_id,"line_id":record.binding.line_id,
                "round":record.round,"channel_id":record.channel_id,"group_id":record.group_id,
                "recorded_at":record.recorded_at,"date":date,"binding":record.binding,
                "outcome":check["outcome"],"reason":check["reason"],"summary":single.metrics(),
                "evidence":record.evidence
            }));
        }
    }
    if channels.len() > 32 || groups.len() > 32 {
        return Err(Error::Invalid);
    }
    let mut rate = Vec::new();
    let mut latency = Vec::new();
    let mut volume = Vec::new();
    let items: Vec<Value> = channels.into_iter().map(|(id, channel)| {
        let summary = channel.summary.metrics();
        if let Some(id) = &id {
            if summary.pass_rate_state == MetricState::Ready {
                rate.push((id.clone(), summary.pass_rate.unwrap_or_default()));
            }
            if summary.latency_state == MetricState::Ready {
                latency.push((id.clone(), summary.p95_latency_ms.unwrap_or_default()));
            }
            if let Some(attempts) = summary.attempted_samples { volume.push((id.clone(), attempts)); }
        }
        let daily: Vec<Value> = dates.iter().map(|date| json!({"date":date,
            "summary":channel.daily.get(date).map(Accumulator::metrics).unwrap_or_else(|| Accumulator::default().metrics())})).collect();
        json!({"channel_id":id,"channel_name":channel.name,"summary":summary,"daily":daily})
    }).collect();
    rate.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    latency.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    volume.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    evidence.sort_by_key(|row| row["id"].as_i64().unwrap_or_default());
    let total = evidence.len();
    let limit = query.limit.unwrap_or(50);
    let mut page: Vec<_> = evidence
        .into_iter()
        .filter(|row| row["id"].as_i64().unwrap_or_default() > query.after.unwrap_or(0))
        .take(limit + 1)
        .collect();
    let has_more = page.len() > limit;
    page.truncate(limit);
    let next_after = if has_more {
        page.last()
            .map(|row| row["id"].clone())
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let groups: Vec<_> = groups.into_iter().map(|((channel, group), (name, summary))|
        json!({"channel_id":channel,"group_id":group,"group_name":name,"summary":summary.metrics()})).collect();
    Ok(json!({
        "contract_version":CONTRACT_VERSION,
        "scope":{"plan_key":key,"plan_version":query.plan_version,"model":query.model,
            "check_kind":query.check_kind,"source":query.source,"from":query.from,"until":query.until,
            "timezone":query.timezone,"time_basis":"recorded_at","executor_version":query.executor_version,
            "check_version":query.check_version,"sample_bank_version":query.sample_bank_version,"mapping_version":query.mapping_version},
        "coverage":{"complete":true,"candidate_rounds":candidate_rounds,"included_rounds":included_rounds,
            "excluded":excluded,"maximum_rounds":MAX_ROUNDS,"observed_at":observed_at},
        "thresholds":{"completed_rounds":10,"timed_success_samples":20},
        "channels":items,"ranking":{"pass_rate":rate.into_iter().map(|v|v.0).collect::<Vec<_>>(),
            "p95_latency_ms":latency.into_iter().map(|v|v.0).collect::<Vec<_>>(),
            "attempted_samples":volume.into_iter().map(|v|v.0).collect::<Vec<_>>()},
        "selection":{"channel_id":query.channel_id,"unknown_channel":query.unknown_channel,"date":query.date},
        "groups":groups,"evidence":{"returned":page.len(),"items":page,"total":total,"limit":limit,"has_more":has_more,"next_after":next_after}
    }))
}

mod output_speed;
pub(crate) use output_speed::{SampleSpeed, read_speed_checks};

#[cfg(test)]
mod tests;
