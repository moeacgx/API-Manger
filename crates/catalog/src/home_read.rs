//! 收藏站点内单一用途/模型的当前目录价格；不代表结算成本。
use crate::{Error, domain::QuoteInput};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Serialize;
use sqlx::{PgConnection, Row};
use std::collections::BTreeMap;

#[derive(Clone, Serialize)]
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
    pub group_quotes: GroupQuotes,
}

#[derive(Clone, Serialize)]
pub struct GroupQuote {
    pub site_id: String,
    pub site_name: String,
    pub group_id: String,
    pub group_name: String,
    pub model_name: String,
    pub minimum_comparable: Option<Price>,
}

#[derive(Default, Serialize)]
pub struct GroupQuotes {
    pub items: Vec<GroupQuote>,
    pub truncated: bool,
}

#[derive(Default)]
struct GroupQuotesBuilder(BTreeMap<(String, String), GroupQuote>);

impl GroupQuotesBuilder {
    fn record(&mut self, group: GroupQuote) {
        let key = (group.site_id.clone(), group.group_id.clone());
        match self.0.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(group);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if let Some(price) = group.minimum_comparable {
                    select_minimum(&mut entry.get_mut().minimum_comparable, price);
                }
            }
        }
    }

    fn finish(self, scope_complete: bool) -> GroupQuotes {
        // 先完整扫描再裁剪；线路扫描截断时，名称和局部最低价均不返回。
        if !scope_complete {
            return GroupQuotes {
                items: vec![],
                truncated: true,
            };
        }
        GroupQuotes {
            truncated: self.0.len() > 24,
            items: self.0.into_values().take(24).collect(),
        }
    }
}

fn select_minimum(minimum: &mut Option<Price>, price: Price) {
    if minimum.as_ref().is_none_or(|old| {
        (price.effective_multiplier, &price.line_id) < (old.effective_multiplier, &old.line_id)
    }) {
        *minimum = Some(price);
    }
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
    let rows = sqlx::query(&format!("WITH viewer AS (SELECT $1::bigint actor_id), {}
        SELECT s.id site_id,s.name site_name,g.id group_id,g.name group_name,l.model_name,l.id line_id,l.current_quote_id,d.collected,s.review_required,s.authorization_state,g.listed group_listed,l.listed FROM catalog_favorites f JOIN catalog_sites s ON s.id=f.site_id JOIN directory_sites d ON d.id=s.id JOIN catalog_groups g ON g.site_id=s.id JOIN catalog_categories c ON c.key=g.category_key JOIN catalog_lines l ON l.group_id=g.id WHERE f.actor_id=$1 AND c.key=$2 AND c.active AND l.model_key=$3 ORDER BY s.id COLLATE \"C\",g.id COLLATE \"C\",l.id COLLATE \"C\" LIMIT 201 FOR SHARE OF f,s,g,c,l", crate::postgres::SITE_COLLECTION))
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
        group_quotes: GroupQuotes::default(),
    };
    let mut groups = GroupQuotesBuilder::default();
    for row in rows.into_iter().take(200) {
        result.scanned += 1;
        // 名称只在与原报价相同的目录资格内可见；无报价的安全组仍保留 null。
        if !row.get::<bool, _>("collected")
            || row.get::<bool, _>("review_required")
            || row.get::<String, _>("authorization_state") != "authorized"
            || !row.get::<bool, _>("group_listed")
            || !row.get::<bool, _>("listed")
        {
            result.excluded += 1;
            continue;
        }
        let mut group = GroupQuote {
            site_id: row.try_get("site_id")?,
            site_name: row.try_get("site_name")?,
            group_id: row.try_get("group_id")?,
            group_name: row.try_get("group_name")?,
            model_name: row.try_get("model_name")?,
            minimum_comparable: None,
        };
        groups.record(group.clone());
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
        if quote.validate(as_of).is_err()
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
        group.minimum_comparable = Some(price.clone());
        groups.record(group);
        select_minimum(&mut result.minimum_comparable, price);
    }
    // 只比较有资格的当前报价；已排除的未知资料显式计数，截断时不声称最低价。

    if !result.scope_complete {
        result.minimum_comparable = None;
    }
    result.group_quotes = groups.finish(result.scope_complete);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(site: &str, group: &str, line: &str, value: Option<&str>) -> GroupQuote {
        GroupQuote {
            site_id: site.into(),
            site_name: "同名站点".into(),
            group_id: group.into(),
            group_name: "同名分组".into(),
            model_name: "展示模型".into(),
            minimum_comparable: value.map(|value| Price {
                site_id: site.into(),
                group_id: group.into(),
                line_id: line.into(),
                quote_id: format!("quote-{line}"),
                effective_multiplier: value.parse().unwrap(),
                checked_at: DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
            }),
        }
    }

    #[test]
    fn groups_keep_independent_minima_and_sort_by_stable_identity_not_names() {
        let mut groups = GroupQuotesBuilder::default();
        groups.record(group("site-b", "group-a", "line-b", Some("0.1")));
        groups.record(group("site-a", "group-b", "line-c", Some("0.4")));
        groups.record(group("site-a", "group-a", "line-a", Some("0.2")));
        let result = groups.finish(true);
        assert!(!result.truncated);
        let items = serde_json::to_value(result.items).unwrap();
        assert_eq!(items.as_array().unwrap().len(), 3);
        for (index, site, group, price) in [
            (0, "site-a", "group-a", "0.2"),
            (1, "site-a", "group-b", "0.4"),
            (2, "site-b", "group-a", "0.1"),
        ] {
            assert_eq!(items[index]["site_id"], site);
            assert_eq!(items[index]["group_id"], group);
            assert_eq!(items[index]["minimum_comparable"]["site_id"], site);
            assert_eq!(items[index]["minimum_comparable"]["group_id"], group);
            assert_eq!(
                items[index]["minimum_comparable"]["effective_multiplier"],
                price
            );
        }
    }

    #[test]
    fn same_group_uses_exact_decimals_then_line_id_even_after_missing_quotes() {
        // 数据库存有同组同模型唯一约束；在实际聚合器上直接验证并列输入的稳定兜底。
        let records = [
            ("line-z", Some("10")),
            ("line-y", Some("2")),
            ("line-c", Some("0.200000000001")),
            ("line-b", Some("0.2")),
            ("line-a", Some("0.20")),
            ("line-0", None),
        ];
        for reverse in [false, true] {
            let mut groups = GroupQuotesBuilder::default();
            let mut inputs = records.to_vec();
            if reverse {
                inputs.reverse();
            }
            for (line, price) in inputs {
                groups.record(group("site", "group", line, price));
            }
            let result = groups.finish(true);
            assert_eq!(result.items.len(), 1);
            let price = result.items[0].minimum_comparable.as_ref().unwrap();
            assert_eq!(price.line_id, "line-a");
            assert_eq!(price.effective_multiplier, Decimal::new(2, 1));
        }
    }

    #[test]
    fn group_prices_do_not_compare_as_text_or_round_into_a_tie() {
        for (higher, lower) in [
            ("10", "2"),
            ("0.200000000001", "0.2"),
            ("999999999999.000000000001", "999999999999"),
        ] {
            let mut groups = GroupQuotesBuilder::default();
            groups.record(group("site", "group", "line-a", Some(higher)));
            groups.record(group("site", "group", "line-z", Some(lower)));
            let result = groups.finish(true);
            assert_eq!(
                result.items[0].minimum_comparable.as_ref().unwrap().line_id,
                "line-z"
            );
        }
    }

    #[test]
    fn visible_group_without_a_quote_stays_null_next_to_a_comparable_group() {
        let mut groups = GroupQuotesBuilder::default();
        groups.record(group("site", "empty", "line-a", None));
        groups.record(group("site", "priced", "line-b", Some("0.2")));
        let items = serde_json::to_value(groups.finish(true).items).unwrap();
        assert_eq!(items.as_array().unwrap().len(), 2);
        assert_eq!(items[0]["group_id"], "empty");
        assert!(items[0]["minimum_comparable"].is_null());
        assert_eq!(
            items[1]["minimum_comparable"]["effective_multiplier"],
            "0.2"
        );
    }

    #[test]
    fn group_cap_is_applied_after_complete_scan_and_late_price_improvements() {
        for count in [24, 25] {
            let mut groups = GroupQuotesBuilder::default();
            // 逆序输入避免误把前 24 个遇到的分组当作稳定结果。
            for index in (0..count).rev() {
                groups.record(group(
                    "site",
                    &format!("group-{index:02}"),
                    "line-z",
                    Some("2"),
                ));
            }
            groups.record(group("site", "group-00", "line-a", Some("0.1")));
            let result = groups.finish(true);
            assert_eq!(result.truncated, count == 25);
            assert_eq!(result.items.len(), 24);
            assert_eq!(result.items[0].group_id, "group-00");
            assert_eq!(result.items[23].group_id, "group-23");
            assert_eq!(
                result.items[0]
                    .minimum_comparable
                    .as_ref()
                    .unwrap()
                    .effective_multiplier,
                Decimal::new(1, 1)
            );
        }
    }

    #[test]
    fn incomplete_line_scan_discards_every_group_even_when_fewer_than_24() {
        let mut groups = GroupQuotesBuilder::default();
        groups.record(group("site", "priced", "line", Some("0.1")));
        groups.record(group("site", "empty", "line", None));
        let result = serde_json::to_value(groups.finish(false)).unwrap();
        assert_eq!(result, serde_json::json!({"items": [], "truncated": true}));
    }

    #[test]
    fn empty_scope_serializes_an_empty_complete_group_projection() {
        let value = serde_json::to_value(Minima {
            source: "catalog_current_quotes",
            selection: "groups_under_saved_sites",
            category_key: "codex".into(),
            model_key: "fixture-model".into(),
            currency: "CNY",
            billing_unit: "token_reference",
            as_of: Utc::now(),
            scanned: 0,
            comparable: 0,
            excluded: 0,
            truncated: false,
            scope_complete: true,
            minimum_comparable: None,
            group_quotes: GroupQuotesBuilder::default().finish(true),
        })
        .unwrap();
        assert_eq!(
            value["group_quotes"],
            serde_json::json!({"items": [], "truncated": false})
        );
    }
}
