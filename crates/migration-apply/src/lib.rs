//! 白名单旧元数据的有界预演；数据库执行仅在隔离特性下编译。
use api_manger_catalog::migration::Draft;
use api_manger_migration_plan::{Item, Status};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(feature = "isolated-fixture")]
mod contract;
#[cfg(feature = "isolated-fixture")]
mod postgres;
#[cfg(feature = "isolated-fixture")]
pub use postgres::*;

pub const MAX_APPROVED_ITEMS: usize = 100;
pub const MAX_STEP: usize = 20;
pub const MAX_BATCH_BYTES: usize = 256 * 1024;
/// 本候选保留 39 份既有迁移，追加 232 站点 API 连接，共 40 份。
pub const SCHEMA_VERSION: i64 = 202612070232;
#[cfg(feature = "isolated-fixture")]
const SCHEMA_MIGRATION_COUNT: usize = 40;
pub const LEDGER_MIGRATION_VERSION: i64 = 202612070121;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Input,
    Plan,
    Approval,
    Limit,
    Conflict,
    Forbidden,
    Database,
    Disabled,
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Database
    }
}
impl From<api_manger_access::Error> for Error {
    fn from(_: api_manger_access::Error) -> Self {
        Self::Forbidden
    }
}
impl From<api_manger_catalog::Error> for Error {
    fn from(e: api_manger_catalog::Error) -> Self {
        match e {
            api_manger_catalog::Error::Conflict => Self::Conflict,
            api_manger_catalog::Error::Forbidden | api_manger_catalog::Error::Unauthenticated => {
                Self::Forbidden
            }
            _ => Self::Database,
        }
    }
}
impl From<api_manger_intake::Error> for Error {
    fn from(error: api_manger_intake::Error) -> Self {
        use api_manger_intake::Error as E;
        match error {
            E::Forbidden | E::Unauthenticated => Self::Forbidden,
            E::Conflict => Self::Conflict,
            E::Invalid => Self::Input,
            _ => Self::Database,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuleDraft {
    pub id: String,
    pub reviewed: api_manger_migration_plan::ReviewedRule,
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn explicitly_mapped_group_tags_become_approvable_metadata_drafts() {
        let mut value: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../migration-plan/fixtures/synthetic-v1.json"
        ))
        .unwrap();
        value["review"]["group_tags"] = json!([
            {
                "instance": "legacy_a",
                "group_rate_id": 10,
                "category_key": "coding",
                "stable_tags": ["codex"]
            },
            {
                "instance": "legacy_a",
                "group_rate_id": 11,
                "category_key": "coding",
                "stable_tags": ["codex"]
            }
        ]);
        let plan = prepare(&serde_json::to_vec(&value).unwrap(), "legacy_a").unwrap();
        let item = plan
            .items
            .iter()
            .find(|item| item.evidence["kind"] == "group_tag_review")
            .unwrap();
        assert!(
            item.draft.is_some(),
            "{:?}",
            plan.items
                .iter()
                .filter_map(|item| item.draft.as_ref())
                .collect::<Vec<_>>()
        );
        assert_eq!(item.draft.as_ref().map(|draft| draft.order()), Some(3));
        assert_eq!(
            item.draft
                .as_ref()
                .and_then(|draft| serde_json::to_value(draft).ok())
                .unwrap()["kind"],
            "group_tags"
        );
    }
}

pub(crate) fn hash(value: &impl Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).expect("有限规范结构"))
    )
}
/// 单项键包含模型身份，防止同一令牌下不同模型被错误合并。
pub fn item_key(item: &Item) -> String {
    format!(
        "{}:{}",
        item.kind,
        hash(&(
            &item.kind,
            &item.old_keys,
            &item.proposed_key,
            item.evidence.get("model")
        ))
    )
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlannedItem {
    pub key: String,
    pub old_keys: Vec<String>,
    pub draft: Option<Draft>,
    #[serde(default)]
    pub rule: Option<RuleDraft>,
    pub reason: Option<String>,
    pub evidence: serde_json::Value,
    pub(crate) expected: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Plan {
    pub plan_id: String,
    pub scope: String,
    pub items: Vec<PlannedItem>,
}

/// 白名单验证和规范化发生在唯一的已核计划库内；不接受外部序列化计划。
pub fn prepare(input: &[u8], scope: &str) -> Result<Plan, Error> {
    if input.len() > MAX_BATCH_BYTES {
        return Err(Error::Limit);
    }
    let original = api_manger_migration_plan::dry_run(input).map_err(|_| Error::Plan)?;
    let value: serde_json::Value = serde_json::from_slice(input).map_err(|_| Error::Input)?;
    // 当前批次严格只允许一个已授权来源；scope 从受控配置绑定，不能由导出自报权限。
    let sources = value["sources"].as_array().ok_or(Error::Input)?;
    if sources.len() != 1 || sources[0]["instance"].as_str() != Some(scope) {
        return Err(Error::Approval);
    }
    let rows = &original.items;
    let mut actions = BTreeMap::<String, Draft>::new();
    let mut urls = BTreeMap::<String, usize>::new();
    for row in rows.iter().filter(|r| r.kind == "channel") {
        if let Some(url) = row.evidence.get("official_url") {
            *urls.entry(url.clone()).or_default() += 1;
        }
    }
    for row in rows
        .iter()
        .filter(|r| r.kind == "channel" && r.status == Status::Confirmable)
    {
        let evidence = &row.evidence;
        let entry = evidence.get("official_url").ok_or(Error::Plan)?.clone();
        // 同名异址明确待审；多账户不合并，也不创建伪运行账户。
        if urls.get(&entry) != Some(&1) || evidence.contains_key("same_name_distinct_site") {
            continue;
        }
        let id = format!("legacy_site_{}", hash(&(scope, &entry)));
        let draft = Draft::Site {
            id,
            name: evidence.get("name").ok_or(Error::Plan)?.clone(),
            entry,
            source: format!("legacy_{scope}"),
            old_key: row.old_keys[0].clone(),
        };
        actions.insert(row.old_keys[0].clone(), draft);
    }
    for row in rows
        .iter()
        .filter(|r| r.kind == "group" && r.status == Status::Confirmable)
    {
        let channel = format!(
            "{scope}/Channels/{}",
            row.evidence.get("channel_id").ok_or(Error::Plan)?
        );
        let Some(parent) = actions.get(&channel).map(|d| d.id().to_owned()) else {
            continue;
        };
        let names: Vec<String> =
            serde_json::from_str(row.evidence.get("names").ok_or(Error::Plan)?)
                .map_err(|_| Error::Plan)?;
        if names.len() != 1 {
            continue;
        }
        let key = row.proposed_key.clone().ok_or(Error::Plan)?;
        let draft = Draft::Group {
            id: format!("legacy_group_{}", hash(&(scope, &key))),
            parent,
            key,
            name: names[0].clone(),
        };
        for old in &row.old_keys {
            actions.insert(old.clone(), draft.clone());
        }
    }
    let mut items = Vec::new();
    for row in rows {
        let draft = match row.kind.as_str() {
            "channel" | "group" => row
                .old_keys
                .first()
                .and_then(|old| actions.get(old))
                .cloned(),
            "model" => {
                let token = row.old_keys.iter().find(|k| k.contains("/Tokens/"));
                let group = row
                    .old_keys
                    .iter()
                    .find_map(|k| actions.get(k).filter(|d| matches!(d, Draft::Group { .. })));
                let token_safe = token.is_some_and(|old| {
                    rows.iter().any(|r| {
                        r.kind == "token_evidence"
                            && r.old_keys.contains(old)
                            && r.reasons.iter().all(|v| {
                                matches!(
                                    v.as_str(),
                                    "credential_permission_unknown"
                                        | "not_authorization_or_quality"
                                )
                            })
                    })
                });
                if token_safe {
                    group.and_then(|parent| {
                        row.evidence.get("model").map(|key| Draft::Line {
                            id: format!("legacy_line_{}", hash(&(parent.id(), key))),
                            parent: parent.id().into(),
                            key: key.clone(),
                        })
                    })
                } else {
                    None
                }
            }
            "group_tag_review" => {
                let group_key = row.proposed_key.as_deref().ok_or(Error::Plan)?;
                let category = row
                    .evidence
                    .get("proposed_category_key")
                    .map(String::as_str);
                let tags = row
                    .evidence
                    .get("proposed_stable_tags")
                    .map(String::as_str)
                    .and_then(|v| serde_json::from_str::<Vec<String>>(v).ok());
                match (category, tags) {
                    (Some(category_key), Some(tag_keys)) => {
                        let id = format!("legacy_group_{}", hash(&(scope, group_key)));
                        Some(Draft::GroupTags {
                            id: id.clone(),
                            parent: id,
                            source: format!("legacy_{scope}"),
                            group_key: group_key.to_owned(),
                            category_key: category_key.to_owned(),
                            tag_keys,
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let rule = row
            .evidence
            .get("reviewed")
            .map(|value| {
                let reviewed = serde_json::from_str(value).map_err(|_| Error::Plan)?;
                Ok::<_, Error>(RuleDraft {
                    id: format!("legacy_rule_{}", hash(&(scope, &row.old_keys))),
                    reviewed,
                })
            })
            .transpose()?;
        let reason = (draft.is_none() && rule.is_none()).then(|| {
            match row.kind.as_str() {
                "reviewed_rule" => row
                    .reasons
                    .iter()
                    .find(|reason| reason.as_str() != "administrator_confirmation_required")
                    .map(String::as_str)
                    .unwrap_or("rule_review_required"),
                "rule_draft" => "disabled_rule_awaits_scope_mapping",
                "object_tag" | "group_tag_review" => "tag_scope_or_category_awaits_review",
                "channel" | "group" | "model" => "identity_or_manual_review_required",
                "model_price" => "quote_unverified",
                _ => "evidence_only_awaits_combination",
            }
            .into()
        });
        items.push(PlannedItem {
            key: item_key(row),
            old_keys: row.old_keys.clone(),
            draft,
            rule,
            reason,
            evidence: serde_json::to_value(row).map_err(|_| Error::Plan)?,
            expected: None,
        });
    }
    // 多个旧对象指向同一线路时保留证据，不能由排序决定谁覆盖谁。
    let mut counts = BTreeMap::new();
    for item in &items {
        if let Some(d) = &item.draft
            && !matches!(d, Draft::GroupTags { .. })
        {
            *counts.entry(d.id().to_owned()).or_insert(0) += 1;
        }
    }
    for item in &mut items {
        if item
            .draft
            .as_ref()
            .is_some_and(|d| !matches!(d, Draft::GroupTags { .. }) && counts[d.id()] > 1)
        {
            item.draft = None;
            item.reason = Some("multiple_sources_target_conflict".into());
        }
    }
    items.sort_by_key(|r| (r.draft.as_ref().map_or(3, Draft::order), r.key.clone()));
    let unique: BTreeSet<_> = items.iter().map(|r| &r.key).collect();
    if unique.len() != items.len() {
        return Err(Error::Conflict);
    }
    Ok(Plan {
        plan_id: original.plan_id,
        scope: scope.into(),
        items,
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub operation_key: String,
    pub preview_id: String,
    pub approved_item_keys: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Receipt {
    pub key: String,
    pub outcome: String,
    pub reason: Option<String>,
    pub object_ref: Option<String>,
    pub before_version: Option<i64>,
    pub after_version: Option<i64>,
    pub old_keys: Vec<String>,
    pub(crate) written: Option<serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_fixture_builds_three_conservative_objects_and_keeps_credentials_as_evidence() {
        let input = include_bytes!("../fixtures/isolated.json");
        let plan = prepare(input, "legacy_fixture").unwrap();
        assert_eq!(plan.items.iter().filter(|i| i.draft.is_some()).count(), 3);
        assert_eq!(plan.items.iter().filter(|i| i.draft.is_none()).count(), 5);
        let repeated = prepare(input, "legacy_fixture").unwrap();
        assert_eq!(hash(&plan), hash(&repeated));
        let mut manual: serde_json::Value = serde_json::from_slice(input).unwrap();
        manual["sources"][0]["tokens"][0]["is_manual"] = serde_json::json!(true);
        let manual = prepare(&serde_json::to_vec(&manual).unwrap(), "legacy_fixture").unwrap();
        assert!(
            manual
                .items
                .iter()
                .all(|i| !matches!(i.draft, Some(Draft::Line { .. })))
        );
    }
    #[test]
    fn whitelist_and_source_scope_are_not_caller_authority() {
        let input = include_bytes!("../../migration-plan/fixtures/synthetic-v1.json");
        let mut value: serde_json::Value = serde_json::from_slice(input).unwrap();
        let scope = value["sources"][0]["instance"].as_str().unwrap().to_owned();
        assert!(prepare(input, "wrong_scope").is_err());
        value["credentials"] = serde_json::json!("not_allowed");
        assert!(prepare(&serde_json::to_vec(&value).unwrap(), &scope).is_err());
    }
    #[test]
    fn model_keys_include_model_identity() {
        let mut row = Item {
            kind: "model".into(),
            old_keys: vec!["scope/Tokens/1".into()],
            proposed_key: None,
            status: Status::Review,
            reasons: vec![],
            evidence: BTreeMap::new(),
        };
        row.evidence.insert("model".into(), "a".into());
        let first = item_key(&row);
        row.evidence.insert("model".into(), "b".into());
        assert_ne!(first, item_key(&row));
    }
}
