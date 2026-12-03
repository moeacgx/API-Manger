//! 收藏站点内单一用途/模型的当前目录价格；不代表结算成本。
use crate::{Error, domain::QuoteInput};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Serialize;
use sqlx::{PgConnection, Row};

#[derive(Serialize)]
pub struct Price {
    pub site_id: String,
    pub group_id: String,
    pub line_id: String,
    pub quote_id: String,
    pub effective_multiplier: Decimal,
    pub checked_at: DateTime<Utc>,
}
#[derive(Serialize)]
pub struct Minima {
    pub source: &'static str,
    pub selection: &'static str,
    pub category_key: String,
    pub model_key: String,
    pub currency: &'static str,
    pub billing_unit: &'static str,
    pub as_of: DateTime<Utc>,
    pub scanned: usize,
    pub comparable: usize,
    pub excluded: usize,
    pub truncated: bool,
    pub scope_complete: bool,
    pub minimum_comparable: Option<Price>,
}

// 由当前会话派生操作者，不接受调用方自报主体 ID。
pub async fn minima_on(
    conn: &mut PgConnection,
    identity: &api_manger_access::authorization::RequestIdentity,
    category: &str,
    model: &str,
    as_of: DateTime<Utc>,
) -> Result<Minima, Error> {
    let actor = identity.installation(conn, false).await?;
    let rows = sqlx::query("SELECT s.id site_id,g.id group_id,l.id line_id,l.current_quote_id,s.collected,s.review_required,s.authorization_state,g.listed group_listed,l.listed FROM catalog_favorites f JOIN catalog_sites s ON s.id=f.site_id JOIN catalog_groups g ON g.site_id=s.id JOIN catalog_categories c ON c.key=g.category_key JOIN catalog_lines l ON l.group_id=g.id WHERE f.actor_id=$1 AND c.key=$2 AND c.active AND l.model_key=$3 ORDER BY s.id COLLATE \"C\",g.id COLLATE \"C\",l.id COLLATE \"C\" LIMIT 201 FOR SHARE OF f,s,g,c,l")
        .bind(actor.id).bind(category).bind(model).fetch_all(&mut *conn).await?;
    let mut result = Minima {
        source: "catalog_current_quotes",
        selection: "groups_under_saved_sites",
        category_key: category.into(),
        model_key: model.into(),
        currency: "CNY",
        billing_unit: "token_reference",
        as_of,
        scanned: 0,
        comparable: 0,
        excluded: 0,
        truncated: rows.len() > 200,
        scope_complete: rows.len() <= 200,
        minimum_comparable: None,
    };
    for row in rows.into_iter().take(200) {
        result.scanned += 1;
        let quote_id: Option<String> = row.try_get("current_quote_id")?;
        let Some(quote_id) = quote_id else {
            result.excluded += 1;
            continue;
        };
        let q = sqlx::query("SELECT nominal_multiplier,paid_cny,credited_usd,already_effective,currency,billing_unit,checked_at,valid_until,rank_ready,rank_multiplier FROM catalog_quotes WHERE id=$1 AND line_id=$2 FOR SHARE")
            .bind(&quote_id).bind(row.get::<String,_>("line_id")).fetch_optional(&mut *conn).await?;
        let Some(q) = q else {
            result.excluded += 1;
            continue;
        };
        let quote = QuoteInput {
            nominal_multiplier: q.try_get("nominal_multiplier")?,
            paid_cny: q.try_get("paid_cny")?,
            credited_usd: q.try_get("credited_usd")?,
            already_effective: q.try_get("already_effective")?,
            currency: q.try_get("currency")?,
            billing_unit: q.try_get("billing_unit")?,
            checked_at: q.try_get("checked_at")?,
            valid_until: q.try_get("valid_until")?,
        };
        let value = quote
            .evaluate(as_of)
            .effective_multiplier
            .and_then(|v| v.parse::<Decimal>().ok());
        if !row.get::<bool, _>("collected")
            || row.get::<bool, _>("review_required")
            || row.get::<String, _>("authorization_state") != "authorized"
            || !row.get::<bool, _>("group_listed")
            || !row.get::<bool, _>("listed")
            || quote.validate(as_of).is_err()
            || !q.get::<bool, _>("rank_ready")
            || value.is_none()
            || value != q.try_get::<Option<Decimal>, _>("rank_multiplier")?
        {
            result.excluded += 1;
            continue;
        }
        let price = Price {
            site_id: row.try_get("site_id")?,
            group_id: row.try_get("group_id")?,
            line_id: row.try_get("line_id")?,
            quote_id,
            effective_multiplier: value.ok_or(Error::Unavailable)?,
            checked_at: quote.checked_at.ok_or(Error::Unavailable)?,
        };
        result.comparable += 1;
        if result.minimum_comparable.as_ref().is_none_or(|old| {
            (price.effective_multiplier, &price.line_id) < (old.effective_multiplier, &old.line_id)
        }) {
            result.minimum_comparable = Some(price);
        }
    }
    // 只比较有资格的当前报价；已排除的未知资料显式计数，截断时不声称最低价。

    if !result.scope_complete {
        result.minimum_comparable = None;
    }
    Ok(result)
}
