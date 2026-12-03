//! 仅内存 dry-run：没有数据库、HTTP 客户端、apply 或系统时钟。
mod contract;
mod projection;
mod strict_json;
pub use contract::ReviewedRule;
use contract::*;
use projection::project;
use rust_decimal::Decimal;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

pub const MAX_BYTES: usize = 1_048_576;
pub const MAX_ROWS: usize = 4_096;
pub const MAX_LIST: usize = 256;
pub const MAX_PROJECTED_LINES: usize = 4096;
pub const SOURCE_REVISION: &str = "d48bb323d70a0d3a25480d10c682bbeb9b6aeb06";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Size,
    Contract,
    Version,
    Url,
    Limit,
    Io,
}
impl Error {
    pub fn code(self) -> &'static str {
        match self {
            Self::Size => "MIG_SIZE",
            Self::Contract => "MIG_CONTRACT",
            Self::Version => "MIG_VERSION",
            Self::Url => "MIG_URL",
            Self::Limit => "MIG_LIMIT",
            Self::Io => "MIG_IO",
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for Error {}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Confirmable,
    Review,
    Skipped,
}
#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Item {
    pub kind: String,
    pub old_keys: Vec<String>,
    pub proposed_key: Option<String>,
    pub status: Status,
    pub reasons: Vec<String>,
    pub evidence: BTreeMap<String, String>,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Plan {
    pub version: u32,
    pub source_code_revision: String,
    pub plan_id: String,
    pub mode: String,
    pub summary: BTreeMap<String, usize>,
    pub items: Vec<Item>,
    pub activation_preconditions: Vec<String>,
    pub rollback_comparison_keys: Vec<String>,
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn key(instance: &str, table: &str, id: u64) -> String {
    format!("{instance}/{table}/{id}")
}
fn item(kind: &str, old: Vec<String>, proposed: Option<String>, reasons: &[&str]) -> Item {
    Item {
        kind: kind.into(),
        old_keys: old,
        proposed_key: proposed,
        status: if reasons.is_empty() {
            Status::Confirmable
        } else {
            Status::Review
        },
        reasons: reasons.iter().map(|r| (*r).into()).collect(),
        evidence: BTreeMap::new(),
    }
}
fn reason(row: &mut Item, value: &str) {
    row.status = Status::Review;
    row.reasons.push(value.into());
}
fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("仅可序列化的有限结构")
}
fn valid_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
fn url(value: &str) -> Result<String, Error> {
    let (_, authority) = value.split_once("://").ok_or(Error::Url)?;
    if authority
        .split_once('/')
        .is_some_and(|(_, path)| !path.is_empty())
        || authority.split('/').next().unwrap_or("").is_empty()
        || value.len() > 2048
        || value.contains(['\\', '%'])
        || value.chars().any(char::is_whitespace)
        || authority.split('/').next().unwrap_or("").contains('@')
    {
        return Err(Error::Url);
    }
    let parsed = url::Url::parse(value).map_err(|_| Error::Url)?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !matches!(parsed.host(), Some(url::Host::Domain(_)))
    {
        return Err(Error::Url);
    }
    // 官网契约只接受 origin，路径中的认证片段及共享 API 入口不成为站点身份。
    if parsed.path() != "/" {
        return Err(Error::Url);
    }
    Ok(parsed.as_str().trim_end_matches('/').to_owned())
}
fn bounded(value: &serde_json::Value, rows: &mut usize, depth: usize) -> Result<(), Error> {
    if depth > 12 {
        return Err(Error::Limit);
    }
    match value {
        serde_json::Value::String(s) if s.len() > 2048 || s.chars().any(char::is_control) => {
            return Err(Error::Limit);
        }
        serde_json::Value::Array(a) => {
            if a.len() > MAX_LIST {
                return Err(Error::Limit);
            }
            *rows += a.len();
            if *rows > MAX_ROWS {
                return Err(Error::Limit);
            }
            for v in a {
                bounded(v, rows, depth + 1)?;
            }
        }
        serde_json::Value::Object(o) => {
            if o.len() > MAX_LIST {
                return Err(Error::Limit);
            }
            for (k, v) in o {
                if k.len() > 128 || k.chars().any(char::is_control) {
                    return Err(Error::Limit);
                }
                bounded(v, rows, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}
/// 读取最多 MAX_BYTES + 1 字节；调用者只能提供已经白名单脱敏的快照。
pub fn dry_run_reader(reader: impl Read) -> Result<Plan, Error> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Io)?;
    dry_run(&bytes)
}
pub fn dry_run(bytes: &[u8]) -> Result<Plan, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::Size);
    }
    // 先从原始字节反序列化，保留 serde 对重复结构字段的拒绝能力。
    let value = strict_json::parse(bytes)?;
    bounded(&value, &mut 0, 0)?;
    let mut snapshot: Snapshot = serde_json::from_value(value).map_err(|_| Error::Contract)?;
    if snapshot.version != 1
        || snapshot
            .sources
            .iter()
            .any(|s| s.code_revision != SOURCE_REVISION)
    {
        return Err(Error::Version);
    }
    if !snapshot.sanitized || snapshot.sources.is_empty() {
        return Err(Error::Contract);
    }
    let mut instances = BTreeSet::new();
    for source in &mut snapshot.sources {
        if !valid_key(&source.instance) || !instances.insert(source.instance.clone()) {
            return Err(Error::Contract);
        }
        for c in &mut source.channels {
            c.official_url = url(&c.official_url)?;
        }
        for t in &mut source.targets {
            t.official_url = url(&t.official_url)?;
        }
        for token in &mut source.tokens {
            token.cached_models.sort();
            token.cached_models.dedup();
            token.selected_models.sort();
            token.selected_models.dedup();
            // 保留重复入组用于显式报告，排序消除输入顺序差异。
            token.group_rate_ids.sort();
        }
    }
    for c in &mut snapshot.review.candidates {
        c.official_url = url(&c.official_url)?;
        if !valid_key(&c.id) || c.version == 0 {
            return Err(Error::Contract);
        }
        c.groups.sort();
        c.groups.dedup();
    }
    if snapshot
        .review
        .tag_mappings
        .iter()
        .any(|t| !valid_key(&t.stable_tag))
        || snapshot
            .review
            .rule_tags
            .iter()
            .flat_map(|r| &r.stable_tags)
            .any(|s| !valid_key(s))
    {
        return Err(Error::Contract);
    }
    for p in &snapshot.review.prices {
        if !valid_key(&p.evidence_ref)
            || p.paid_cny <= Decimal::ZERO
            || p.credited_usd <= Decimal::ZERO
        {
            return Err(Error::Contract);
        }
    }
    let projected_lines: usize = snapshot
        .sources
        .iter()
        .flat_map(|s| &s.tokens)
        .map(|t| t.group_rate_ids.len() * t.selected_models.len())
        .sum();
    if projected_lines > MAX_PROJECTED_LINES {
        return Err(Error::Limit);
    }
    let mut items = Vec::new();
    for source in &snapshot.sources {
        project(source, &snapshot.review, &mut items);
    }
    // 对没有对应对象的人工映射单列，禁止静默忽略。
    for t in &snapshot.review.tag_mappings {
        if !snapshot
            .sources
            .iter()
            .any(|s| s.instance == t.instance && s.tags.iter().any(|x| x.id == t.tag_id))
        {
            items.push(item(
                "review_input",
                vec![key(&t.instance, "Tags", t.tag_id)],
                None,
                &["orphan_tag_mapping"],
            ));
        }
    }
    for p in &snapshot.review.prices {
        if !snapshot.sources.iter().any(|s| {
            s.instance == p.instance && s.group_rates.iter().any(|g| g.id == p.group_rate_id)
        }) {
            items.push(item(
                "review_input",
                vec![key(&p.instance, "GroupRates", p.group_rate_id)],
                None,
                &["orphan_price_review"],
            ));
        }
    }
    for r in &snapshot.review.rule_tags {
        if !snapshot
            .sources
            .iter()
            .any(|s| s.instance == r.instance && unique(&s.rules, r.rule_id, |x| x.id).is_some())
        {
            items.push(item(
                "review_input",
                vec![key(&r.instance, "Sub2GroupRules", r.rule_id)],
                None,
                &["orphan_or_ambiguous_rule_mapping"],
            ));
        }
    }
    for r in &snapshot.review.rules {
        if !snapshot.sources.iter().any(|s| s.instance == r.instance) {
            items.push(item(
                "review_input",
                vec![key(&r.instance, "Sub2GroupRules", r.rule_id)],
                None,
                &["orphan_reviewed_rule_source"],
            ));
        }
    }
    for m in &snapshot.review.target_mappings {
        if !snapshot.sources.iter().any(|s| {
            s.instance == m.instance && unique(&s.targets, m.target_id, |x| x.id).is_some()
        }) {
            items.push(item(
                "review_input",
                vec![key(&m.instance, "Sub2Targets", m.target_id)],
                None,
                &["orphan_or_ambiguous_target_mapping"],
            ));
        }
    }
    for p in &snapshot.review.prices {
        if !snapshot.sources.iter().any(|s| {
            s.instance == p.instance
                && s.tokens.iter().any(|t| {
                    t.group_rate_ids.contains(&p.group_rate_id)
                        && t.selected_models.contains(&p.model)
                })
        }) {
            items.push(item(
                "review_input",
                vec![key(&p.instance, "GroupRates", p.group_rate_id)],
                None,
                &["price_model_not_selected"],
            ));
        }
    }
    for c in &snapshot.review.candidates {
        if snapshot
            .review
            .candidates
            .iter()
            .filter(|other| other.id == c.id)
            .count()
            > 1
        {
            items.push(item(
                "candidate_conflict",
                vec![],
                Some(c.id.clone()),
                &["duplicate_candidate_id"],
            ));
        }
    }
    let drafts: Vec<_> = items
        .iter()
        .enumerate()
        .filter(|(_, i)| i.kind == "rule_draft")
        .map(|(n, i)| (n, i.clone()))
        .collect();
    for (n, a) in &drafts {
        let a_tags: BTreeSet<String> = a
            .evidence
            .get("proposed_stable_tags")
            .and_then(|v| serde_json::from_str(v).ok())
            .unwrap_or_default();
        for (m, b) in &drafts {
            if n >= m {
                continue;
            }
            let b_tags: BTreeSet<String> = b
                .evidence
                .get("proposed_stable_tags")
                .and_then(|v| serde_json::from_str(v).ok())
                .unwrap_or_default();
            let target = |i: &Item| {
                (
                    i.evidence
                        .get("candidate_target")
                        .or_else(|| i.evidence.get("single_target"))
                        .cloned(),
                    i.evidence.get("single_group").cloned(),
                )
            };
            if !a_tags.is_disjoint(&b_tags) && target(a) != target(b) {
                reason(&mut items[*n], "overlapping_tags_target_conflict");
                reason(&mut items[*m], "overlapping_tags_target_conflict");
            }
        }
    }
    for row in &mut items {
        row.old_keys.sort();
        row.old_keys.dedup();
        row.reasons.sort();
        row.reasons.dedup();
    }
    items.sort();
    items.dedup();
    let mut summary = BTreeMap::new();
    for (name, status) in [
        ("confirmable", Status::Confirmable),
        ("review", Status::Review),
        ("skipped", Status::Skipped),
    ] {
        summary.insert(
            name.into(),
            items.iter().filter(|r| r.status == status).count(),
        );
    }
    // 计划标识包含规范化的全部输入，包括没有生成对象的复核上下文。
    let mut canonical = serde_json::to_value(&snapshot).map_err(|_| Error::Contract)?;
    canonicalize(&mut canonical);
    let plan_id = format!("migration_v1_{}", digest(json(&canonical).as_bytes()));
    let rollback_comparison_keys = items
        .iter()
        .flat_map(|i| i.old_keys.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok(Plan {
        version: 1,
        source_code_revision: SOURCE_REVISION.into(),
        plan_id,
        mode: "dry_run_only".into(),
        summary,
        items,
        activation_preconditions: [
            "explicit_isolated_apply_authorization",
            "verified_admin_and_instance_mapping",
            "current_domain_admission_and_binding_gates",
            "site_group_line_rule_target_version_guards",
            "current_ownership_proof",
            "verified_backup_restore_and_cutover",
            "fresh_per_model_quality_and_price_evidence",
        ]
        .map(String::from)
        .into(),
        rollback_comparison_keys,
    })
}
fn canonicalize(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Array(a) => {
            for v in a.iter_mut() {
                canonicalize(v);
            }
            a.sort_by_key(json);
        }
        serde_json::Value::Object(o) => {
            for v in o.values_mut() {
                canonicalize(v);
            }
        }
        _ => {}
    }
}
fn unique<T>(rows: &[T], id: u64, get: impl Fn(&T) -> u64) -> Option<&T> {
    if id == 0 {
        return None;
    }
    let mut found = rows.iter().filter(|r| get(r) == id);
    let row = found.next()?;
    if found.next().is_some() {
        None
    } else {
        Some(row)
    }
}
fn duplicates<T>(rows: &[T], get: impl Fn(&T) -> u64) -> BTreeSet<u64> {
    let mut seen = BTreeSet::new();
    rows.iter()
        .filter_map(|r| {
            let id = get(r);
            (id == 0 || !seen.insert(id)).then_some(id)
        })
        .collect()
}
