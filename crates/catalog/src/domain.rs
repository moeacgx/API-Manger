//! 无 HTTP、SQLx 和网络依赖的目录规则。
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::Error;

/// 校验可作为管理端外链展示的公开来源 URL，同时保留调用方原始文本。
pub fn validate_source_url(value: &str) -> Result<String, Error> {
    if value.len() > 2048 {
        return Err(Error::Invalid);
    }
    let (scheme, remainder) = value.split_once("://").ok_or(Error::Invalid)?;
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
        return Err(Error::Invalid);
    }
    let authority = remainder
        .split(['/', '?', '#'])
        .next()
        .ok_or(Error::Invalid)?;
    if authority.is_empty()
        || authority.chars().any(char::is_whitespace)
        || authority.contains('\\')
        || authority.contains('@')
    {
        return Err(Error::Invalid);
    }
    let url = url::Url::parse(value).map_err(|_| Error::Invalid)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::Invalid);
    }
    Ok(value.to_owned())
}

pub fn normalize_entry(value: &str) -> Result<String, Error> {
    let mut url = url::Url::parse(value).map_err(|_| Error::Invalid)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || value.len() > 2048
    {
        return Err(Error::Invalid);
    }
    // 路径和子域都是身份；只消除 URL 标准规范化和末尾斜杠。
    let path = url.path().trim_end_matches('/').to_owned();
    url.set_path(&path);
    Ok(url.to_string().trim_end_matches('/').to_owned())
}

pub fn valid_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

pub fn valid_name(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= 200
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteInput {
    pub nominal_multiplier: Option<Decimal>,
    pub paid_cny: Option<Decimal>,
    pub credited_usd: Option<Decimal>,
    #[serde(default)]
    pub already_effective: bool,
    pub currency: Option<String>,
    pub billing_unit: Option<String>,
    pub checked_at: Option<DateTime<Utc>>,
    pub valid_until: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Quote {
    pub state: &'static str,
    pub reason: Option<&'static str>,
    pub nominal_multiplier: Option<String>,
    pub effective_multiplier: Option<String>,
    pub currency: Option<String>,
    pub billing_unit: Option<String>,
    pub checked_at: Option<DateTime<Utc>>,
}

impl QuoteInput {
    pub fn validate(&self, now: DateTime<Utc>) -> Result<(), Error> {
        for value in [self.nominal_multiplier, self.paid_cny, self.credited_usd]
            .into_iter()
            .flatten()
        {
            if value <= Decimal::ZERO
                || value.scale() > 12
                || value >= Decimal::from(1_000_000_000_000_u64)
            {
                return Err(Error::Invalid);
            }
        }
        if self.checked_at.is_some_and(|date| date > now)
            || matches!((self.checked_at, self.valid_until), (Some(a), Some(b)) if b <= a)
            || (self.already_effective && (self.paid_cny.is_some() || self.credited_usd.is_some()))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    pub fn evaluate(&self, now: DateTime<Utc>) -> Quote {
        let mut quote = Quote {
            state: "unverified",
            reason: Some("quote_unverified"),
            nominal_multiplier: self.nominal_multiplier.map(|n| n.normalize().to_string()),
            effective_multiplier: None,
            currency: self.currency.clone(),
            billing_unit: self.billing_unit.clone(),
            checked_at: self.checked_at,
        };
        if self.checked_at.is_none_or(|checked_at| checked_at > now) {
            quote.checked_at = None;
            return quote;
        }
        if self.valid_until.is_none_or(|date| date <= now) {
            quote.state = "stale";
            quote.reason = Some("quote_stale");
            return quote;
        }
        // 首期只定义人民币实付／美元额度、同模型 Token 基准的比较口径。
        if self.currency.as_deref() != Some("CNY")
            || self.billing_unit.as_deref() != Some("token_reference")
        {
            quote.state = "incomparable";
            quote.reason = Some("quote_incomparable");
            return quote;
        }
        let effective = if self.already_effective {
            self.nominal_multiplier
        } else {
            self.nominal_multiplier
                .zip(self.paid_cny)
                .zip(self.credited_usd)
                .and_then(|((nominal, paid), credited)| {
                    nominal.checked_mul(paid)?.checked_div(credited)
                })
        };
        if let Some(value) = effective.filter(|n| *n > Decimal::ZERO) {
            quote.state = "comparable";
            quote.reason = None;
            quote.effective_multiplier = Some(value.normalize().to_string());
        }
        quote
    }
}

#[derive(Debug, Serialize)]
pub struct Eligibility {
    pub eligible: bool,
    pub reasons: Vec<&'static str>,
    pub quote: Quote,
}

/// 目录拥有的入库只读投影；规则模块不得自行查询或写入目录表。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IntakeCandidate {
    pub line_id: String,
    pub site_id: String,
    pub site_name: String,
    pub group_id: String,
    pub group_name: String,
    pub model_key: String,
    pub collected: bool,
    #[serde(default = "require_review")]
    pub review_required: bool,
    pub authorization_state: String,
    pub group_listed: bool,
    pub listed: bool,
    pub site_version: i64,
    pub group_version: i64,
    pub line_version: i64,
    pub quote_id: Option<String>,
    pub quote: QuoteInput,
    pub confirmed_tags: Vec<String>,
    pub suggested_tags: Vec<String>,
    #[serde(default)]
    pub suggestion_evidence_ids: Vec<String>,
}

fn require_review() -> bool {
    true
}

impl IntakeCandidate {
    pub fn eligibility(
        &self,
        max: Option<Decimal>,
        now: DateTime<Utc>,
    ) -> Result<Eligibility, Error> {
        if max.is_some_and(|n| n <= Decimal::ZERO || n.scale() > 12) {
            return Err(Error::Invalid);
        }
        let quote = self.quote.evaluate(now);
        let mut reasons = Vec::new();
        if !self.collected {
            reasons.push("site_uncollected");
        }
        if self.authorization_state != "authorized" {
            reasons.push("site_unauthorized");
        }
        if self.review_required {
            reasons.push("site_review_required");
        }
        if !self.group_listed {
            reasons.push("group_unlisted");
        }
        if !self.listed {
            reasons.push("line_unlisted");
        }
        if quote.state != "comparable" {
            reasons.push(quote.reason.unwrap_or("quote_unverified"));
        } else if max.is_some_and(|limit| {
            quote
                .effective_multiplier
                .as_ref()
                .and_then(|v| v.parse::<Decimal>().ok())
                .is_none_or(|v| v > limit)
        }) {
            reasons.push("multiplier_exceeded");
        }
        Ok(Eligibility {
            eligible: reasons.is_empty(),
            reasons,
            quote,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_source_url_requires_safe_absolute_http_url_and_preserves_valid_text() {
        let valid = "https://source.example/path?q=1&view=full#price";
        assert_eq!(validate_source_url(valid).unwrap(), valid);
        for invalid in [
            "javascript:alert(1)",
            "data:text/html,<script>",
            "//source.example/path",
            "https://user@source.example/path",
            "https://user:password@source.example/path",
            "https://@source.example/path",
            "https:///missing-host",
            "not a url",
        ] {
            assert_eq!(
                validate_source_url(invalid),
                Err(Error::Invalid),
                "{invalid}"
            );
        }
        let prefix = "https://a.test/";
        let max_length = format!("{prefix}{}", "x".repeat(2048 - prefix.len()));
        assert_eq!(max_length.len(), 2048);
        assert_eq!(validate_source_url(&max_length).unwrap(), max_length);
        assert_eq!(
            validate_source_url(&format!("{max_length}x")),
            Err(Error::Invalid)
        );
    }
    #[test]
    fn identity_preserves_paths_and_subdomains() {
        assert_eq!(
            normalize_entry("https://EXAMPLE.test:443/a/").unwrap(),
            "https://example.test/a"
        );
        assert_ne!(
            normalize_entry("https://example.test/a").unwrap(),
            normalize_entry("https://example.test/b").unwrap()
        );
        assert_ne!(
            normalize_entry("https://a.example.test").unwrap(),
            normalize_entry("https://b.example.test").unwrap()
        );
        assert!(normalize_entry("https://example.test?token=private").is_err());
    }
    #[test]
    fn exact_decimal_and_no_double_conversion() {
        let now = Utc::now();
        let mut input = QuoteInput {
            nominal_multiplier: Some(Decimal::from(2)),
            paid_cny: Some(Decimal::ONE),
            credited_usd: Some(Decimal::TEN),
            currency: Some("CNY".into()),
            billing_unit: Some("token_reference".into()),
            checked_at: Some(now),
            valid_until: Some(now + chrono::Duration::days(1)),
            ..Default::default()
        };
        assert_eq!(
            input.evaluate(now).effective_multiplier.as_deref(),
            Some("0.2")
        );
        input.already_effective = true;
        assert_eq!(input.validate(now), Err(Error::Invalid));
        input.credited_usd = None;
        input.paid_cny = None;
        assert_eq!(
            input.evaluate(now).effective_multiplier.as_deref(),
            Some("2")
        );
        input.valid_until = Some(now);
        assert_eq!(input.evaluate(now).state, "stale");
    }
}
