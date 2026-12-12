use crate::Error;
use api_manger_quality::{
    CANDY_BANK_VERSION, CachePolicy, CheckKind, CheckSpec, ModelBinding, QualityPlan,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const RULE_VERSION: &str = "quality-candidate-v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckSelection {
    pub kind: CheckKind,
    pub required: bool,
    pub samples: u32,
    pub minimum_samples: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub line_id: String,
    pub group_id: String,
    pub checks: Vec<CheckSelection>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub requests: i64,
    pub tokens: i64,
    pub cost_micros_cny: i64,
}
impl Budget {
    pub fn fits(self, used: Self, tokens: i64, cost: i64) -> bool {
        tokens > 0
            && cost > 0
            && used
                .requests
                .checked_add(1)
                .is_some_and(|v| v <= self.requests)
            && used
                .tokens
                .checked_add(tokens)
                .is_some_and(|v| v <= self.tokens)
            && used
                .cost_micros_cny
                .checked_add(cost)
                .is_some_and(|v| v <= self.cost_micros_cny)
    }
    fn valid(self) -> bool {
        (1..=1_000_000).contains(&self.requests)
            && (1..=1_000_000_000_000).contains(&self.tokens)
            && (1..=1_000_000_000_000).contains(&self.cost_micros_cny)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanSpec {
    pub name: String,
    pub enabled: bool,
    pub selections: Vec<Selection>,
    pub rounds: u32,
    pub interval_seconds: u32,
    pub minimum_observation_seconds: u32,
    pub sample_observation_ms: u64,
    pub periodic_seconds: Option<u32>,
    pub maximum_concurrency: u32,
    pub round_requests: u32,
    pub round_timeout_seconds: u32,
    pub request_timeout_seconds: u32,
    pub line_budget: Budget,
    pub plan_budget: Budget,
    pub cache_policy: Option<CachePolicy>,
}
impl PlanSpec {
    pub fn validate(&self) -> Result<(), Error> {
        if self.name.trim().is_empty()
            || self.name.len() > 200
            || self.name.chars().any(char::is_control)
            || self.selections.is_empty()
            || self.selections.len() > 32
            || !(1..=20).contains(&self.rounds)
            || !(1..=86400).contains(&self.interval_seconds)
            || self.minimum_observation_seconds > 604800
            || self
                .periodic_seconds
                .is_some_and(|v| !(60..=604800).contains(&v))
            || !(1..=8).contains(&self.maximum_concurrency)
            || !(1..=128).contains(&self.round_requests)
            || !(1..=55).contains(&self.round_timeout_seconds)
            || !(1..=10).contains(&self.request_timeout_seconds)
            || self.sample_observation_ms > u64::from(self.round_timeout_seconds) * 1000
            || !self.line_budget.valid()
            || !self.plan_budget.valid()
            || self
                .cache_policy
                .as_ref()
                .is_some_and(|p| p.minimum_hits == 0 || p.maximum_latency_ms == 0)
        {
            return Err(Error::Invalid);
        }
        for (i, selection) in self.selections.iter().enumerate() {
            if !text(&selection.line_id)
                || !text(&selection.group_id)
                || self.selections[..i]
                    .iter()
                    .any(|s| s.line_id == selection.line_id)
                || selection.checks.is_empty()
                || selection.checks.len() > 7
                || !selection.checks.iter().any(|c| c.required)
            {
                return Err(Error::Invalid);
            }
            for (j, c) in selection.checks.iter().enumerate() {
                if !(1..=32).contains(&c.samples)
                    || c.minimum_samples == 0
                    || c.minimum_samples > c.samples
                    || selection.checks[..j].iter().any(|p| p.kind == c.kind)
                {
                    return Err(Error::Invalid);
                }
            }
        }
        Ok(())
    }
    pub fn executor_plan(
        &self,
        key: &str,
        version: i64,
        line: &str,
        round: u32,
    ) -> Result<QualityPlan, Error> {
        let selected = self
            .selections
            .iter()
            .find(|s| s.line_id == line)
            .ok_or(Error::Invalid)?;
        Ok(QualityPlan {
            key: key.into(),
            version: version.to_string(),
            round,
            minimum_observation_ms: self.sample_observation_ms,
            checks: selected
                .checks
                .iter()
                .map(|c| CheckSpec {
                    kind: c.kind,
                    version: "1".into(),
                    sample_bank_version: match c.kind {
                        CheckKind::Candy => CANDY_BANK_VERSION,
                        CheckKind::HtmlDrawing => api_manger_quality::HTML_DRAWING_BANK_VERSION,
                        CheckKind::ImageGeneration => {
                            api_manger_quality::IMAGE_GENERATION_BANK_VERSION
                        }
                        _ => "fixed-v1",
                    }
                    .into(),
                    required: c.required,
                    configured: matches!(
                        c.kind,
                        CheckKind::Availability
                            | CheckKind::Candy
                            | CheckKind::CacheStability
                            | CheckKind::HtmlDrawing
                            | CheckKind::ImageGeneration
                    ),
                    samples: c.samples,
                    minimum_samples: c.minimum_samples,
                })
                .collect(),
            cache_policy: self.cache_policy.clone(),
        })
    }
}
pub fn text(v: &str) -> bool {
    !v.is_empty() && v.len() <= 128 && !v.chars().any(char::is_control)
}

/// 受信登记服务创建的版本，不实现浏览器输入 DTO。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TargetSnapshot {
    pub binding: ModelBinding,
    pub site_id: String,
    pub site_version: i64,
    pub line_version: i64,
    pub classification_version: i64,
    pub authorization_version: i64,
    pub quote_id: String,
    pub registration_version: i64,
    pub instance_id: Option<i64>,
    pub upstream_target_id: Option<i64>,
    pub credential_id: Option<i64>,
    pub credential_version: Option<i64>,
    pub source: Source,
    pub authorized: bool,
    pub periodic_allowed: bool,
    pub validator_configured: bool,
    pub credential_ready: bool,
    pub request_token_ceiling: i64,
    pub request_cost_micros_cny: i64,
    pub billing_version: String,
    pub expires_at: DateTime<Utc>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    AuthorizedTrial,
    ProtocolFixture,
    Simulation,
}
impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AuthorizedTrial => "authorized_trial",
            Self::ProtocolFixture => "protocol_fixture",
            Self::Simulation => "simulation",
        }
    }
}
impl TargetSnapshot {
    pub fn blocked(&self, periodic: bool, now: DateTime<Utc>) -> Option<&'static str> {
        if self.expires_at <= now {
            Some("authorization_expired")
        } else if !self.authorized {
            Some("authorization_denied")
        } else if periodic && !self.periodic_allowed {
            Some("periodic_forbidden")
        } else if self.source == Source::Simulation {
            Some("simulation_not_formal")
        } else if !self.validator_configured {
            Some("not_configured")
        } else if !self.credential_ready
            || (self.source == Source::AuthorizedTrial
                && (self.instance_id.is_none()
                    || self.upstream_target_id.is_none()
                    || self.credential_id.is_none()
                    || self.credential_version.is_none_or(|v| v <= 0)))
        {
            Some("credential_unavailable")
        } else if self.request_token_ceiling < 4096
            || self.request_cost_micros_cny <= 0
            || !text(&self.billing_version)
        {
            Some("billing_not_configured")
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavePlan {
    pub expected_version: i64,
    pub spec: PlanSpec,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enqueue {
    pub expected_version: i64,
    pub operation_key: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cancel {
    pub expected_fence: i64,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    pub after: Option<i64>,
    pub limit: Option<i64>,
    pub from: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub source: Option<Source>,
    pub site_id: Option<String>,
}
impl History {
    pub fn validate(&self) -> Result<(), Error> {
        if self.after.is_some_and(|v| v < 0)
            || self.limit.is_some_and(|v| !(1..=100).contains(&v))
            || self.site_id.as_ref().is_some_and(|v| !text(v))
            || matches!((self.from,self.until),(Some(a),Some(b)) if a>=b || (b-a).num_days()>366)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_decodes_exact_optional_site_and_existing_filters() {
        let query: History = serde_json::from_value(serde_json::json!({
            "site_id":"site-exact", "after":7, "limit":1,
            "from":"2026-12-01T00:00:00Z", "until":"2026-12-02T00:00:00Z",
            "source":"protocol_fixture"
        }))
        .unwrap();
        query.validate().unwrap();
        assert_eq!(query.site_id.as_deref(), Some("site-exact"));
        assert_eq!(query.after, Some(7));
        assert_eq!(query.source, Some(Source::ProtocolFixture));
        History::default().validate().unwrap();
        for site in [
            std::iter::repeat_n('a', 129).collect::<String>(),
            "site\nother".into(),
        ] {
            assert!(
                History {
                    site_id: Some(site),
                    ..History::default()
                }
                .validate()
                .is_err()
            );
        }
        for invalid in [
            serde_json::json!({"site_id":1}),
            serde_json::json!({"site":"forged"}),
        ] {
            assert!(serde_json::from_value::<History>(invalid).is_err());
        }
    }
    #[test]
    fn conservative_budgets_reject_zero_unknown_and_overflow() {
        let cap = Budget {
            requests: 2,
            tokens: 8192,
            cost_micros_cny: 20,
        };
        let used = Budget {
            requests: 1,
            tokens: 4096,
            cost_micros_cny: 10,
        };
        assert!(cap.fits(used, 4096, 10));
        assert!(!cap.fits(used, 4097, 10));
        assert!(!cap.fits(used, 4096, 0));
        assert!(!cap.fits(
            Budget {
                tokens: i64::MAX,
                ..used
            },
            1,
            1
        ));
    }
    #[test]
    fn client_cannot_supply_source_scope_or_historical_evidence() {
        for extra in [
            "source",
            "instance_id",
            "evidence",
            "url",
            "key",
            "executor",
        ] {
            let input =
                serde_json::json!({"expected_version":1,"operation_key":"op",extra:"forged"});
            assert!(serde_json::from_value::<Enqueue>(input).is_err());
        }
    }
}
