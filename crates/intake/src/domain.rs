//! 纯领域规则，不依赖 HTTP、数据库或外部模型客户端。
use crate::Error;
use api_manger_catalog::domain::{IntakeCandidate, valid_key, valid_name};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MatchMode {
    Any,
    All,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    Availability,
    TextAuthenticity,
    Image,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub key: String,
    pub version: i64,
    pub executor: String,
    pub rounds: u16,
    pub checks: Vec<Check>,
}
impl Plan {
    pub fn validate(&self) -> Result<(), Error> {
        if !valid_key(&self.key)
            || self.version < 1
            || self.executor != "deterministic_simulation"
            || !(1..=20).contains(&self.rounds)
            || self.checks.is_empty()
            || self.checks.len() > 3
            || self
                .checks
                .iter()
                .enumerate()
                .any(|(i, c)| self.checks[..i].contains(c))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub instance_id: String,
    pub group_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleSpec {
    pub name: String,
    #[serde(default)]
    pub enabled: bool,
    pub tag_keys: Vec<String>,
    pub match_mode: MatchMode,
    #[serde(default)]
    pub allow_suggested_tags: bool,
    #[serde(
        default,
        deserialize_with = "bound",
        skip_serializing_if = "Option::is_none"
    )]
    pub min_multiplier: Option<Decimal>,
    #[serde(default, deserialize_with = "bound")]
    pub max_multiplier: Option<Decimal>,
    pub plan: Plan,
    pub target: Target,
}
fn bound<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Decimal>, D::Error> {
    Option::<String>::deserialize(d)?
        .map(|text| {
            let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
            if !(1..=12).contains(&whole.len())
                || fraction.len() > 12
                || text.ends_with('.')
                || !whole
                    .bytes()
                    .chain(fraction.bytes())
                    .all(|b| b.is_ascii_digit())
            {
                return Err(serde::de::Error::custom("invalid decimal bound"));
            }
            Decimal::from_str_exact(&text).map_err(serde::de::Error::custom)
        })
        .transpose()
}

impl RuleSpec {
    // Existing job snapshots require a concrete cap; every representable quote is <= MAX.
    pub fn job_cap(&self) -> Decimal {
        self.max_multiplier.unwrap_or(Decimal::MAX)
    }

    pub fn validate(&self) -> Result<(), Error> {
        self.plan.validate()?;
        if let Some(max) = self.max_multiplier {
            validate_max(max)?;
        }
        if let Some(min) = self.min_multiplier
            && (min < Decimal::ZERO
                || min.scale() > 12
                || self.max_multiplier.is_some_and(|m| m < min))
        {
            return Err(Error::Invalid);
        }
        if !valid_name(&self.name)
            || self.tag_keys.is_empty()
            || self.tag_keys.len() > 32
            || self.tag_keys.iter().any(|k| !valid_key(k))
            || self
                .tag_keys
                .iter()
                .enumerate()
                .any(|(i, k)| self.tag_keys[..i].contains(k))
            || !valid_name(&self.target.instance_id)
            || !valid_name(&self.target.group_id)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
pub fn validate_max(max: Decimal) -> Result<(), Error> {
    if max <= Decimal::ZERO || max.scale() > 12 || max >= Decimal::from(1_000_000_000_000_u64) {
        Err(Error::Invalid)
    } else {
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    pub version: i64,
    pub deleted: bool,
    #[serde(flatten)]
    pub spec: RuleSpec,
}

pub fn matches_tags(
    keys: &[String],
    mode: MatchMode,
    allow_suggested: bool,
    confirmed: &[String],
    suggested: &[String],
) -> bool {
    let matches =
        |key: &String| confirmed.contains(key) || (allow_suggested && suggested.contains(key));
    !keys.is_empty()
        && match mode {
            MatchMode::Any => keys.iter().any(matches),
            MatchMode::All => keys.iter().all(matches),
        }
}
pub fn rule_matches(rule: &Rule, candidate: &IntakeCandidate) -> bool {
    matches_tags(
        &rule.spec.tag_keys,
        rule.spec.match_mode,
        rule.spec.allow_suggested_tags,
        &candidate.confirmed_tags,
        &candidate.suggested_tags,
    )
}

#[derive(Debug, Serialize)]
pub struct PreviewItem {
    pub vendor: Option<String>,
    pub targets: Vec<Target>,
    pub hidden_conflict: bool,
    pub account_id: Option<String>,
    pub upstream_key: Option<String>,
    pub candidate: IntakeCandidate,
    pub matched: bool,
    pub eligible: bool,
    pub reasons: Vec<String>,
    pub conflicts: Vec<String>,
    pub effective_multiplier: Option<String>,
    pub suggested_only: bool,
}

pub fn preview_item(
    rule: &Rule,
    rules: &[Rule],
    candidate: IntakeCandidate,
    now: DateTime<Utc>,
) -> Result<PreviewItem, Error> {
    let eligibility = candidate.eligibility(rule.spec.max_multiplier, now)?;
    let matched = rule_matches(rule, &candidate);
    let confirmed = matches_tags(
        &rule.spec.tag_keys,
        rule.spec.match_mode,
        false,
        &candidate.confirmed_tags,
        &[],
    );
    let mut reasons: Vec<String> = eligibility.reasons.iter().map(|s| (*s).into()).collect();
    if candidate.authorization_state == "account_unauthorized" {
        reasons.push("account_unauthorized".into());
    }
    if !matched {
        reasons.push("tags_not_matched".into());
    }
    if !rule.spec.enabled || rule.deleted {
        reasons.push("rule_disabled".into());
    }
    if matched && !confirmed {
        reasons.push("suggestion_unconfirmed".into());
    }
    if below_floor(rule, &candidate, now) {
        reasons.push("multiplier_below_min".into());
    }
    let conflicts = conflicts_at(rule, rules, &candidate, now);
    if !conflicts.is_empty() {
        reasons.push("target_conflict".into());
    }
    Ok(PreviewItem {
        vendor: None,
        targets: vec![rule.spec.target.clone()],
        hidden_conflict: false,
        account_id: None,
        upstream_key: None,
        candidate,
        matched,
        eligible: reasons.is_empty(),
        reasons,
        conflicts,
        effective_multiplier: eligibility.quote.effective_multiplier,
        suggested_only: matched && !confirmed,
    })
}

/// 写任务前的唯一资格判定；调用方须将返回值作为插入门禁，禁止失败后落库。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmissionFailure {
    pub reasons: Vec<String>,
    pub conflicts: Vec<String>,
}

pub fn admission_at(
    candidate: &IntakeCandidate,
    rule: Option<&Rule>,
    rules: &[Rule],
    max: Decimal,
    now: DateTime<Utc>,
) -> Result<Result<(), AdmissionFailure>, Error> {
    let qualification = candidate.eligibility(Some(max), now)?;
    let mut reasons: Vec<String> = qualification
        .reasons
        .iter()
        .map(|reason| (*reason).into())
        .collect();
    let mut conflict_ids = Vec::new();
    if let Some(rule) = rule {
        if !rule.spec.enabled || rule.deleted {
            reasons.push("rule_disabled".into());
        }
        if !rule_matches(rule, candidate) {
            reasons.push("tags_not_matched".into());
        }
        if below_floor(rule, candidate, now) {
            reasons.push("multiplier_below_min".into());
        }
        conflict_ids = conflicts_at(rule, rules, candidate, now);
        if !conflict_ids.is_empty() {
            reasons.push("target_conflict".into());
        }
    }
    reasons.sort();
    reasons.dedup();
    if reasons.is_empty() {
        Ok(Ok(()))
    } else {
        Ok(Err(AdmissionFailure {
            reasons,
            conflicts: conflict_ids,
        }))
    }
}

fn below_floor(rule: &Rule, candidate: &IntakeCandidate, now: DateTime<Utc>) -> bool {
    rule.spec.min_multiplier.is_some_and(|min| {
        candidate
            .quote
            .evaluate(now)
            .effective_multiplier
            .and_then(|s| s.parse::<Decimal>().ok())
            .is_some_and(|v| v < min)
    })
}

fn conflicts_at(
    rule: &Rule,
    rules: &[Rule],
    candidate: &IntakeCandidate,
    now: DateTime<Utc>,
) -> Vec<String> {
    let Some(price) = candidate
        .quote
        .evaluate(now)
        .effective_multiplier
        .and_then(|v| v.parse::<Decimal>().ok())
    else {
        return vec![];
    };
    let applies = |r: &Rule| {
        r.spec.enabled
            && !r.deleted
            && r.spec.min_multiplier.is_none_or(|min| price >= min)
            && r.spec.max_multiplier.is_none_or(|max| price <= max)
            && matches_tags(
                &r.spec.tag_keys,
                r.spec.match_mode,
                false,
                &candidate.confirmed_tags,
                &[],
            )
    };
    if !applies(rule) {
        return vec![];
    }
    rules
        .iter()
        .filter(|other| {
            other.id != rule.id
                && other.spec.enabled
                && !other.deleted
                && other.spec.target != rule.spec.target
                && applies(other)
        })
        .map(|r| r.id.clone())
        .collect()
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Running,
    PassedPendingConfirmation,
    Failed,
    Blocked,
    NotApplicable,
}
impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::PassedPendingConfirmation => "passed_pending_confirmation",
            Self::Failed => "failed",
            Self::Blocked => "blocked",
            Self::NotApplicable => "not_applicable",
        }
    }
    pub fn terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Evidence {
    pub round: u16,
    pub check: Check,
    pub status: Status,
    pub reason: String,
    pub simulated: bool,
    pub executor: String,
    pub plan_version: i64,
    pub recorded_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub source: String,
    pub rule_id: Option<String>,
    pub rule_version: Option<i64>,
    pub rule_snapshot: Option<Rule>,
    pub candidate: IntakeCandidate,
    pub max_multiplier: Decimal,
    pub effective_multiplier: Option<String>,
    pub plan: Plan,
    pub status: Status,
    pub reasons: Vec<String>,
    pub conflicts: Vec<String>,
    pub completed_rounds: u16,
    pub evidence: Vec<Evidence>,
    pub simulated: bool,
    pub label: String,
    pub created_at: DateTime<Utc>,
}

pub fn revalidate(
    job: &Job,
    candidate: &IntakeCandidate,
    rules: &[Rule],
    now: DateTime<Utc>,
) -> Result<(Vec<String>, Vec<String>), Error> {
    let qualification = candidate.eligibility(Some(job.max_multiplier), now)?;
    let mut reasons: Vec<String> = qualification.reasons.iter().map(|v| (*v).into()).collect();
    let mut conflict_ids = Vec::new();
    if candidate.quote_id != job.candidate.quote_id {
        reasons.push("quote_changed".into());
    }
    if candidate.site_version != job.candidate.site_version {
        reasons.push("site_or_authorization_changed".into());
    }
    if candidate.line_version != job.candidate.line_version {
        reasons.push("line_changed".into());
    }
    if let Some(snapshot) = &job.rule_snapshot {
        match rules.iter().find(|r| r.id == snapshot.id) {
            None => reasons.push("rule_deleted".into()),
            Some(current) => {
                if current.version != snapshot.version {
                    reasons.push("rule_version_changed".into());
                }
                if current.spec.plan != job.plan {
                    reasons.push("plan_changed".into());
                }
                if !current.spec.enabled || current.deleted {
                    reasons.push("rule_disabled".into());
                }
                if !rule_matches(current, candidate) {
                    reasons.push("tags_not_matched".into());
                }
                if below_floor(current, candidate, now) {
                    reasons.push("multiplier_below_min".into());
                }
                conflict_ids = conflicts_at(current, rules, candidate, now);
                if !conflict_ids.is_empty() {
                    reasons.push("target_conflict".into());
                }
            }
        }
        if candidate.group_version != job.candidate.group_version
            || candidate.confirmed_tags != job.candidate.confirmed_tags
            || (snapshot.spec.allow_suggested_tags
                && (candidate.suggested_tags != job.candidate.suggested_tags
                    || candidate.suggestion_evidence_ids != job.candidate.suggestion_evidence_ids))
        {
            reasons.push("tags_or_group_changed".into());
        }
    }
    reasons.sort();
    reasons.dedup();
    Ok((reasons, conflict_ids))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_all_and_suggestions_need_explicit_policy() {
        let tags = vec!["codex_plus".to_owned(), "codex_quality".to_owned()];
        let confirmed = vec!["codex_plus".to_owned()];
        let suggested = vec!["codex_quality".to_owned()];
        assert!(matches_tags(
            &tags,
            MatchMode::Any,
            false,
            &confirmed,
            &suggested
        ));
        assert!(!matches_tags(
            &tags,
            MatchMode::All,
            false,
            &confirmed,
            &suggested
        ));
        assert!(matches_tags(
            &tags,
            MatchMode::All,
            true,
            &confirmed,
            &suggested
        ));
        assert!(!matches_tags(&tags, MatchMode::Any, true, &[], &[]));
    }

    #[test]
    fn admission_uses_fixed_instant_and_expires_at_the_boundary() {
        let mut candidate = IntakeCandidate {
            line_id: "line".into(),
            site_id: "site".into(),
            site_name: "站点".into(),
            group_id: "group".into(),
            group_name: "分组".into(),
            model_key: "simulation/pass".into(),
            collected: true,
            review_required: false,
            authorization_state: "authorized".into(),
            group_listed: true,
            listed: true,
            site_version: 1,
            group_version: 1,
            line_version: 1,
            quote_id: Some("quote".into()),
            quote: api_manger_catalog::domain::QuoteInput::default(),
            confirmed_tags: vec!["codex_plus".into()],
            suggested_tags: vec![],
            suggestion_evidence_ids: vec![],
        };
        let instant = DateTime::parse_from_rfc3339("2026-12-03T00:00:00Z")
            .unwrap()
            .to_utc();
        candidate.quote.nominal_multiplier = Some(Decimal::new(2, 1));
        candidate.quote.already_effective = true;
        candidate.quote.currency = Some("CNY".into());
        candidate.quote.billing_unit = Some("token_reference".into());
        candidate.quote.checked_at = Some(instant - chrono::Duration::seconds(1));
        candidate.quote.valid_until = Some(instant);
        let result = admission_at(&candidate, None, &[], Decimal::new(25, 2), instant).unwrap();
        assert_eq!(result.unwrap_err().reasons, vec!["quote_stale"]);
        candidate.quote.valid_until = Some(instant + chrono::Duration::nanoseconds(1));
        assert!(
            admission_at(&candidate, None, &[], Decimal::new(25, 2), instant)
                .unwrap()
                .is_ok()
        );
    }
}
