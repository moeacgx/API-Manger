//! 渠道目录最低报价的短期有效、只读投影。
use crate::{Unit, Window};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryQuote {
    pub quote_id: String,
    pub channel_id: String,
    pub group_id: String,
    pub model: String,
    pub purpose: String,
    pub unit: Unit,
    pub currency: String,
    pub billing_amount: Decimal,
    /// 目录已核定的最低折算倍率；财务引擎绝不从站名或标称倍率推导。
    pub effective_multiplier: Decimal,
    pub valid: Window,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuoteComparison {
    pub minimum_effective_multiplier: Option<Decimal>,
    pub compared_quotes: usize,
    pub model: String,
    pub purpose: String,
    pub unit: Unit,
    pub window: Window,
}

pub fn compare_short_lived_quotes(
    quotes: &[DirectoryQuote],
    model: &str,
    purpose: &str,
    unit: Unit,
    currency: &str,
    billing_amount: Decimal,
    at: i64,
) -> Result<QuoteComparison, &'static str> {
    if model.trim().is_empty()
        || purpose.trim().is_empty()
        || currency.len() != 3
        || !currency.bytes().all(|b| b.is_ascii_uppercase())
        || billing_amount <= Decimal::ZERO
    {
        return Err("invalid_quote_comparison_basis");
    }
    let eligible: Vec<_> = quotes
        .iter()
        .filter(|q| {
            q.model == model
                && q.purpose == purpose
                && q.unit == unit
                && q.currency == currency
                && q.billing_amount == billing_amount
                && q.valid.start < q.valid.end
                && q.valid.start <= at
                && at < q.valid.end
                && q.effective_multiplier >= Decimal::ZERO
                && !q.quote_id.is_empty()
                && !q.channel_id.is_empty()
                && !q.group_id.is_empty()
        })
        .collect();
    Ok(QuoteComparison {
        minimum_effective_multiplier: eligible.iter().map(|q| q.effective_multiplier).min(),
        compared_quotes: eligible.len(),
        model: model.into(),
        purpose: purpose.into(),
        unit,
        window: Window {
            start: at,
            end: at.checked_add(1).ok_or("quote_time_overflow")?,
        },
    })
}
