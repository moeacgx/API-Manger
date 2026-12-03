//! 白名单对象的离线映射和人工复核项。
use super::*;

pub(super) fn project(s: &Source, review: &Review, out: &mut Vec<Item>) {
    let instance = &s.instance;
    let old = |table, id| key(instance, table, id);
    let mut bad = BTreeSet::new();
    macro_rules! check_ids {
        ($field:ident, $table:literal) => {
            for id in duplicates(&s.$field, |r| r.id) {
                let k = old($table, id);
                bad.insert(k.clone());
                out.push(item(
                    "identity_conflict",
                    vec![k],
                    None,
                    &["duplicate_or_invalid_old_id"],
                ));
            }
        };
    }
    check_ids!(channels, "Channels");
    check_ids!(group_rates, "GroupRates");
    check_ids!(tokens, "Tokens");
    check_ids!(model_prices, "ModelPrices");
    check_ids!(tags, "Tags");
    check_ids!(targets, "Sub2Targets");
    check_ids!(rules, "Sub2GroupRules");
    check_ids!(sub2_bindings, "Sub2TokenBindings");
    check_ids!(gateway_bindings, "GatewayTokenRuleBindings");
    let mut group_keys = BTreeMap::new();
    for c in &s.channels {
        let k = old("Channels", c.id);
        if bad.contains(&k) {
            continue;
        }
        let site = format!("site_{}", digest(c.official_url.as_bytes()));
        let mut row = item(
            "channel",
            vec![k.clone()],
            Some(format!("account_{instance}_{}", c.id)),
            &[],
        );
        row.evidence.insert("site_key".into(), site);
        row.evidence
            .insert("official_url".into(), c.official_url.clone());
        row.evidence.insert("name".into(), c.name.clone());
        row.evidence
            .insert("account_label".into(), json(&c.account_label));
        row.evidence
            .insert("parent_channel_id".into(), json(&c.parent_channel_id));
        if c.parent_channel_id
            .is_some_and(|id| id == c.id || unique(&s.channels, id, |x| x.id).is_none())
        {
            reason(&mut row, "parent_missing_ambiguous_or_cycle");
        }
        let mut visited = BTreeSet::new();
        let mut cursor = Some(c.id);
        while let Some(id) = cursor {
            if !visited.insert(id) {
                reason(&mut row, "parent_missing_ambiguous_or_cycle");
                break;
            }
            cursor = unique(&s.channels, id, |x| x.id).and_then(|x| x.parent_channel_id);
        }
        if s.channels
            .iter()
            .any(|x| x.id != c.id && x.official_url == c.official_url)
        {
            reason(&mut row, "shared_url_runtime_identity_unmerged");
        }
        if s.channels
            .iter()
            .any(|x| x.id != c.id && x.name == c.name && x.official_url != c.official_url)
        {
            row.evidence
                .insert("same_name_distinct_site".into(), "true".into());
        }
        if c.balance_scale.is_some() {
            row.evidence.insert(
                "balance_scale_ignored".into(),
                "not_verified_recharge_ratio".into(),
            );
        }
        out.push(row);
    }
    // 仅在同一旧实例、同一账户和相同稳定上游 ID/Code 内合组；名称永不独自合并。
    let mut grouped: BTreeMap<String, Vec<&GroupRate>> = BTreeMap::new();
    for g in &s.group_rates {
        let k = old("GroupRates", g.id);
        if bad.contains(&k) {
            continue;
        }
        let identity = match (&g.upstream_id, &g.code) {
            (Some(upstream), _) if !upstream.trim().is_empty() => {
                format!("{instance}/{}/upstream/{upstream}", g.channel_id)
            }
            (_, Some(code)) if !code.trim().is_empty() => {
                format!("{instance}/{}/code/{code}", g.channel_id)
            }
            _ => k.clone(),
        };
        let proposed = format!("group_{}", digest(identity.as_bytes()));
        group_keys.insert(g.id, proposed.clone());
        grouped.entry(proposed).or_default().push(g);
    }
    for (proposed, groups) in grouped {
        let g = groups[0];
        let mut row = item(
            "group",
            groups.iter().map(|g| old("GroupRates", g.id)).collect(),
            Some(proposed),
            &[],
        );
        if unique(&s.channels, g.channel_id, |c| c.id).is_none() {
            reason(&mut row, "channel_missing_or_ambiguous");
        }
        if g.upstream_id.as_ref().is_none_or(|v| v.trim().is_empty())
            && g.code.as_ref().is_none_or(|v| v.trim().is_empty())
        {
            reason(&mut row, "group_identity_unproven");
        }
        let rates: BTreeSet<_> = groups
            .iter()
            .map(|g| g.rate.map(|v| v.normalize().to_string()))
            .collect();
        let codes: BTreeSet<_> = groups.iter().map(|g| &g.code).collect();
        if rates.len() > 1 || codes.len() > 1 {
            reason(&mut row, "group_evidence_conflict");
        }
        row.evidence.insert("nominal_rates".into(), json(&rates));
        row.evidence
            .insert("channel_id".into(), g.channel_id.to_string());
        row.evidence
            .insert("upstream_id".into(), json(&g.upstream_id));
        row.evidence.insert("codes".into(), json(&codes));
        row.evidence.insert(
            "names".into(),
            json(&groups.iter().map(|g| &g.name).collect::<BTreeSet<_>>()),
        );
        row.evidence
            .insert("recharge_ratio".into(), "unverified".into());
        out.push(row);
    }
    for t in &s.tokens {
        let k = old("Tokens", t.id);
        if bad.contains(&k) {
            continue;
        }
        let mut row = item(
            "token_evidence",
            vec![k.clone()],
            None,
            &[
                "credential_permission_unknown",
                "not_authorization_or_quality",
            ],
        );
        row.evidence
            .insert("cached_models_scan_only".into(), json(&t.cached_models));
        row.evidence
            .insert("selected_models".into(), json(&t.selected_models));
        row.evidence.insert(
            "model_mapping_evidence_only".into(),
            json(&t.model_mappings),
        );
        if unique(&s.channels, t.channel_id, |c| c.id).is_none() {
            reason(&mut row, "channel_missing_or_ambiguous");
        }
        if t.is_manual {
            reason(&mut row, "manual_object");
        }
        let ids: BTreeSet<_> = t.group_rate_ids.iter().copied().collect();
        if ids.len() != t.group_rate_ids.len() {
            reason(&mut row, "duplicate_membership");
        }
        if ids.len() != 1 {
            reason(&mut row, "multi_group_model_ambiguity");
        }
        row.evidence.insert(
            "proposed_groups".into(),
            json(
                &ids.iter()
                    .filter_map(|id| group_keys.get(id))
                    .collect::<BTreeSet<_>>(),
            ),
        );
        for id in ids {
            let Some(g) =
                unique(&s.group_rates, id, |g| g.id).filter(|g| g.channel_id == t.channel_id)
            else {
                reason(&mut row, "group_missing_or_cross_account");
                continue;
            };
            for model in &t.selected_models {
                let mut line = item(
                    "model",
                    vec![k.clone(), old("GroupRates", id)],
                    None,
                    &["authorization_and_quality_pending"],
                );
                line.evidence.insert("model".into(), model.clone());
                let evidence: Vec<_> = review
                    .prices
                    .iter()
                    .filter(|p| {
                        p.instance == *instance && p.group_rate_id == id && p.model == *model
                    })
                    .collect();
                if evidence.len() == 1
                    && evidence[0].verified
                    && evidence[0].currency == "CNY"
                    && evidence[0].unit == "token_reference"
                    && !s.group_rates.iter().any(|other| {
                        group_keys.get(&other.id) == group_keys.get(&g.id)
                            && (other.rate != g.rate || other.code != g.code)
                    })
                    && unique(&s.channels, t.channel_id, |c| c.id).is_some()
                    && t.group_rate_ids
                        .iter()
                        .copied()
                        .collect::<BTreeSet<_>>()
                        .len()
                        == 1
                {
                    let p = evidence[0];
                    if let Some(price) = g
                        .rate
                        .and_then(|r| r.checked_mul(p.paid_cny))
                        .and_then(|r| r.checked_div(p.credited_usd))
                        .filter(|r| *r > Decimal::ZERO)
                    {
                        line.evidence.insert(
                            "effective_multiplier_preview".into(),
                            price.normalize().to_string(),
                        );
                        line.evidence
                            .insert("price_evidence_ref".into(), p.evidence_ref.clone());
                        line.evidence
                            .insert("unit".into(), "CNY/token_reference".into());
                    } else {
                        reason(&mut line, "price_missing_or_invalid");
                    }
                } else {
                    reason(&mut line, "price_review_missing_ambiguous_or_incomparable");
                }
                out.push(line);
            }
        }
        out.push(row);
    }
    for p in &s.model_prices {
        if bad.contains(&old("ModelPrices", p.id)) {
            continue;
        }
        let mut row = item(
            "model_price",
            vec![old("ModelPrices", p.id)],
            None,
            &["legacy_price_units_unverified"],
        );
        row.evidence
            .insert("nominal_price_evidence".into(), json(p));
        out.push(row);
    }
    project_tags(s, review, &group_keys, out);
    project_rules(s, review, &bad, out);
    for (kind, why) in [
        (
            "credentials",
            "credentials_permission_unknown_reconnect_required",
        ),
        ("captcha", "old_captcha_state_not_migratable"),
        (
            "statistics",
            "old_tests_errors_balances_not_current_quality_or_statistics",
        ),
    ] {
        let mut row = item(
            kind,
            vec![format!("{instance}/excluded/{kind}")],
            None,
            &[why],
        );
        row.status = Status::Skipped;
        out.push(row);
    }
    out.push(item(
        "administration",
        vec![format!("{instance}/administration")],
        None,
        &[
            "administrator_mapping_unknown",
            "instance_mapping_requires_confirmation",
        ],
    ));
}
fn project_tags(
    s: &Source,
    review: &Review,
    group_keys: &BTreeMap<u64, String>,
    out: &mut Vec<Item>,
) {
    let mut token_labels: BTreeMap<u64, BTreeSet<String>> = BTreeMap::new();
    for (table, edges) in [
        ("ChannelTags", &s.channel_tags),
        ("TokenTags", &s.token_tags),
    ] {
        for edge in edges {
            let mut row = item(
                "object_tag",
                vec![format!(
                    "{}/{table}/{}/{}",
                    s.instance, edge.object_id, edge.tag_id
                )],
                None,
                &[],
            );
            let mappings: Vec<_> = review
                .tag_mappings
                .iter()
                .filter(|m| m.instance == s.instance && m.tag_id == edge.tag_id)
                .collect();
            let object_exists = if table == "ChannelTags" {
                unique(&s.channels, edge.object_id, |c| c.id).is_some()
            } else {
                unique(&s.tokens, edge.object_id, |t| t.id).is_some()
            };
            if !object_exists {
                reason(&mut row, "object_missing_or_ambiguous");
            }
            if unique(&s.tags, edge.tag_id, |t| t.id).is_none() || mappings.len() != 1 {
                reason(&mut row, "unknown_or_ambiguous_tag");
            }
            if edges
                .iter()
                .filter(|x| x.object_id == edge.object_id && x.tag_id == edge.tag_id)
                .count()
                > 1
            {
                reason(&mut row, "duplicate_tag_membership");
            }
            if row.status == Status::Confirmable {
                let stable = &mappings[0].stable_tag;
                row.evidence.insert("stable_tag".into(), stable.clone());
                row.evidence.insert(
                    "scope".into(),
                    if table == "ChannelTags" {
                        "channel_only"
                    } else {
                        "token_only"
                    }
                    .into(),
                );
                if table == "TokenTags" {
                    token_labels
                        .entry(edge.object_id)
                        .or_default()
                        .insert(stable.clone());
                }
            }
            out.push(row);
        }
    }
    // 对象级标签留在对象；即使单 Token 也不能假定它覆盖整个分组的全部模型。
    let mut seen_groups = BTreeSet::new();
    for g in &s.group_rates {
        let Some(group_key) = group_keys.get(&g.id) else {
            continue;
        };
        if !seen_groups.insert(group_key) {
            continue;
        }
        let tokens: Vec<_> = s
            .tokens
            .iter()
            .filter(|t| {
                t.group_rate_ids
                    .iter()
                    .any(|id| group_keys.get(id) == Some(group_key))
            })
            .collect();
        let group_rates: Vec<_> = s
            .group_rates
            .iter()
            .filter(|other| group_keys.get(&other.id) == Some(group_key))
            .collect();
        let selections: Vec<_> = group_rates
            .iter()
            .flat_map(|rate| {
                review.group_tags.iter().filter(move |selection| {
                    selection.instance == s.instance && selection.group_rate_id == rate.id
                })
            })
            .collect();
        if tokens.is_empty() && selections.is_empty() {
            continue;
        }
        let sets: BTreeSet<_> = tokens
            .iter()
            .map(|t| token_labels.get(&t.id).cloned().unwrap_or_default())
            .collect();
        if sets.iter().all(BTreeSet::is_empty) && selections.is_empty() {
            continue;
        }
        let mut row = item(
            "group_tag_review",
            group_rates
                .iter()
                .map(|other| key(&s.instance, "GroupRates", other.id))
                .collect(),
            Some(group_key.clone()),
            &[],
        );
        if selections.is_empty() {
            reason(&mut row, "object_labels_do_not_authorize_group");
        } else if selections.len() != group_rates.len()
            || selections.iter().any(|selection| {
                selection.category_key.is_empty()
                    || !valid_key(&selection.category_key)
                    || selection.stable_tags.is_empty()
                    || selection.stable_tags.len() > 32
                    || selection.stable_tags.iter().collect::<BTreeSet<_>>().len()
                        != selection.stable_tags.len()
                    || selection.stable_tags.iter().any(|tag| {
                        !valid_key(tag)
                            || review
                                .tag_mappings
                                .iter()
                                .filter(|mapping| {
                                    mapping.instance == s.instance
                                        && mapping.stable_tag == *tag
                                        && unique(&s.tags, mapping.tag_id, |source| source.id)
                                            .is_some()
                                })
                                .count()
                                != 1
                    })
            })
        {
            reason(&mut row, "group_tag_mapping_unknown_or_ambiguous");
        } else if selections.windows(2).any(|pair| {
            pair[0].category_key != pair[1].category_key
                || pair[0].stable_tags.iter().collect::<BTreeSet<_>>()
                    != pair[1].stable_tags.iter().collect::<BTreeSet<_>>()
        }) {
            reason(&mut row, "group_tag_mapping_conflict");
        } else {
            let selection = selections[0];
            row.evidence.insert(
                "proposed_category_key".into(),
                selection.category_key.clone(),
            );
            row.evidence.insert(
                "proposed_stable_tags".into(),
                json(&selection.stable_tags.iter().collect::<BTreeSet<_>>()),
            );
            reason(&mut row, "administrator_confirmation_required");
        }
        if sets.len() > 1 && selections.is_empty() {
            reason(&mut row, "object_tag_disagreement");
        }
        row.evidence.insert("token_tag_sets".into(), json(&sets));
        out.push(row);
    }
}
fn project_rules(s: &Source, review: &Review, bad: &BTreeSet<String>, out: &mut Vec<Item>) {
    for choice in review
        .rules
        .iter()
        .filter(|choice| choice.instance == s.instance)
    {
        let old = key(&s.instance, "Sub2GroupRules", choice.rule_id);
        let mut row = item(
            "reviewed_rule",
            vec![old],
            Some(format!(
                "reviewed_{}",
                digest(json(&(s.instance.as_str(), choice.rule_id)).as_bytes())
            )),
            &["administrator_confirmation_required"],
        );
        let source = unique(&s.rules, choice.rule_id, |rule| rule.id);
        let destinations: Vec<_> = s
            .destinations
            .iter()
            .filter(|d| d.rule_id == choice.rule_id)
            .collect();
        if source.is_none()
            || review
                .rules
                .iter()
                .filter(|other| other.instance == s.instance && other.rule_id == choice.rule_id)
                .count()
                != 1
        {
            reason(&mut row, "rule_selection_unknown_or_ambiguous");
        } else if destinations.len() != 1
            || destinations[0].target_id != choice.target_id
            || destinations[0].group != choice.group
            || unique(&s.targets, choice.target_id, |target| target.id).is_none()
        {
            reason(&mut row, "destination_unknown_or_ambiguous");
        } else if source.is_some_and(|rule| matches!(rule.match_kind, MatchKind::Other))
            || choice.semantics != "replace_with_confirmed_tags"
        {
            reason(&mut row, "unsupported_reviewed_semantics");
        } else if choice.spec.validate().is_err()
            || choice.spec.enabled
            || choice.spec.allow_suggested_tags
            || choice.registration_version < 1
        {
            reason(&mut row, "invalid_reviewed_rule_spec");
        } else {
            row.evidence.insert("reviewed".into(), json(choice));
        }
        out.push(row);
    }
    for t in &s.targets {
        let k = key(&s.instance, "Sub2Targets", t.id);
        if bad.contains(&k) {
            continue;
        }
        let mut row = item("target", vec![k], None, &["current_ownership_unproven"]);
        row.evidence
            .insert("official_url".into(), t.official_url.clone());
        row.evidence.insert("name".into(), t.name.clone());
        let mappings: Vec<_> = review
            .target_mappings
            .iter()
            .filter(|m| m.instance == s.instance && m.target_id == t.id)
            .collect();
        if mappings.len() != 1 {
            reason(&mut row, "target_mapping_unknown_or_ambiguous");
        } else {
            let candidates: Vec<_> = review
                .candidates
                .iter()
                .filter(|c| c.id == mappings[0].candidate_id)
                .collect();
            if candidates.len() != 1 {
                reason(&mut row, "candidate_missing_or_ambiguous");
            } else {
                let c = candidates[0];
                row.proposed_key = Some(c.id.clone());
                row.evidence
                    .insert("expected_candidate_version".into(), c.version.to_string());
                if c.official_url != t.official_url {
                    reason(&mut row, "candidate_url_conflict");
                }
                if c.manual {
                    reason(&mut row, "candidate_manual_conflict");
                }
                if c.manually_disabled {
                    reason(&mut row, "candidate_manually_disabled_conflict");
                }
            }
        }
        out.push(row);
    }
    for rule in &s.rules {
        let k = key(&s.instance, "Sub2GroupRules", rule.id);
        if bad.contains(&k) {
            continue;
        }
        let destinations: BTreeSet<_> = s
            .destinations
            .iter()
            .filter(|d| d.rule_id == rule.id)
            .map(|d| (d.target_id, &d.group))
            .collect();
        let tags: Vec<_> = review
            .rule_tags
            .iter()
            .filter(|r| r.instance == s.instance && r.rule_id == rule.id)
            .collect();
        if destinations.is_empty() {
            out.push(item(
                "rule_draft",
                vec![k.clone()],
                None,
                &["destination_missing", "disabled_draft_only"],
            ));
        }
        for (target_id, group) in &destinations {
            let mut row = item(
                "rule_draft",
                vec![k.clone()],
                Some(format!(
                    "draft_{}",
                    digest(json(&(s.instance.as_str(), rule.id, target_id, group)).as_bytes())
                )),
                &[
                    "disabled_draft_only",
                    "rule_semantics_require_confirmation",
                    "current_ownership_unproven",
                    "stable_target_instance_group_mapping_required",
                    "disabled_rule_transaction_adapter_unavailable",
                ],
            );
            row.evidence.insert("enabled".into(), "false".into());
            row.evidence
                .insert("legacy_enabled".into(), rule.enabled.to_string());
            row.evidence
                .insert("legacy_match_kind".into(), json(&rule.match_kind));
            row.evidence.insert(
                "single_target".into(),
                key(&s.instance, "Sub2Targets", *target_id),
            );
            row.evidence.insert("single_group".into(), (*group).clone());
            if destinations.len() > 1 {
                reason(
                    &mut row,
                    "multiple_destinations_split_requires_confirmation",
                );
            }
            if unique(&s.targets, *target_id, |t| t.id).is_none() {
                reason(&mut row, "target_missing_or_ambiguous");
            }
            if tags.len() == 1 && !tags[0].stable_tags.is_empty() {
                row.evidence.insert(
                    "proposed_stable_tags".into(),
                    json(&tags[0].stable_tags.iter().collect::<BTreeSet<_>>()),
                );
            } else {
                reason(&mut row, "stable_tag_selection_pending");
            }
            let maps: Vec<_> = review
                .target_mappings
                .iter()
                .filter(|m| m.instance == s.instance && m.target_id == *target_id)
                .collect();
            if maps.len() == 1 {
                let candidates: Vec<_> = review
                    .candidates
                    .iter()
                    .filter(|c| c.id == maps[0].candidate_id)
                    .collect();
                if candidates.len() == 1 {
                    let c = candidates[0];
                    row.evidence.insert("candidate_target".into(), c.id.clone());
                    row.evidence
                        .insert("expected_candidate_version".into(), c.version.to_string());
                    if !c.groups.contains(group) {
                        reason(&mut row, "candidate_group_conflict");
                    }
                    if c.manual || c.manually_disabled {
                        reason(&mut row, "candidate_protected_conflict");
                    }
                    if unique(&s.targets, *target_id, |t| t.id)
                        .is_none_or(|t| t.official_url != c.official_url)
                    {
                        reason(&mut row, "candidate_url_conflict");
                    }
                } else {
                    reason(&mut row, "candidate_missing_or_ambiguous");
                }
            } else {
                reason(&mut row, "target_mapping_unknown_or_ambiguous");
            }
            out.push(row);
        }
    }
    let mut seen = BTreeSet::new();
    for d in &s.destinations {
        let mut row = item(
            "destination_evidence",
            vec![format!(
                "{}/Sub2RuleDestinations/{}/{}/{}",
                s.instance, d.rule_id, d.target_id, d.group
            )],
            None,
            &["association_only"],
        );
        if !seen.insert((d.rule_id, d.target_id, &d.group)) {
            reason(&mut row, "duplicate_destination");
        }
        if unique(&s.rules, d.rule_id, |r| r.id).is_none() {
            reason(&mut row, "rule_missing_or_ambiguous");
        }
        if unique(&s.targets, d.target_id, |t| t.id).is_none() {
            reason(&mut row, "target_missing_or_ambiguous");
        }
        out.push(row);
    }
    let mut binding_keys = BTreeSet::new();
    for b in &s.sub2_bindings {
        let k = key(&s.instance, "Sub2TokenBindings", b.id);
        if bad.contains(&k) {
            continue;
        }
        let mut row = item(
            "binding_evidence",
            vec![k],
            None,
            &[
                "current_ownership_unproven",
                "never_restore_schedule_or_cleanup",
                "managed_receipt_model_unavailable",
            ],
        );
        let mapping_key = (
            b.token_id,
            b.target_id,
            b.rule_id,
            b.group.as_str(),
            digest(b.remote_id.as_bytes()),
        );
        if !binding_keys.insert(mapping_key) {
            reason(&mut row, "duplicate_binding_mapping");
        }
        row.evidence.insert(
            "legacy_association".into(),
            serde_json::json!({
                "token_id": b.token_id,
                "target_id": b.target_id,
                "rule_id": b.rule_id,
                "group": b.group,
                "remote_identity_sha256": digest(b.remote_id.as_bytes()),
                "schedulable": b.schedulable,
                "manual": b.manual,
                "manually_disabled": b.manually_disabled
            })
            .to_string(),
        );
        if b.manual {
            reason(&mut row, "manual_binding");
        }
        if b.manually_disabled {
            reason(&mut row, "manually_disabled_binding");
        }
        if unique(&s.tokens, b.token_id, |t| t.id).is_none() {
            reason(&mut row, "token_missing_or_ambiguous");
        }
        if unique(&s.targets, b.target_id, |t| t.id).is_none() {
            reason(&mut row, "target_missing_or_ambiguous");
        } else {
            let mappings: Vec<_> = review
                .target_mappings
                .iter()
                .filter(|mapping| {
                    mapping.instance == s.instance && mapping.target_id == b.target_id
                })
                .collect();
            if mappings.len() != 1
                || mappings.first().is_some_and(|mapping| {
                    review
                        .candidates
                        .iter()
                        .filter(|candidate| candidate.id == mapping.candidate_id)
                        .count()
                        != 1
                        || !review
                            .candidates
                            .iter()
                            .find(|candidate| candidate.id == mapping.candidate_id)
                            .is_some_and(|candidate| candidate.groups.contains(&b.group))
                })
            {
                reason(&mut row, "target_group_mapping_unknown_or_conflicting");
            }
        }
        if unique(&s.tokens, b.token_id, |t| t.id).is_some_and(|token| {
            token.group_rate_ids.is_empty() || token.selected_models.is_empty()
        }) {
            reason(&mut row, "token_group_or_model_mapping_unproven");
        }
        if b.rule_id
            .is_some_and(|id| unique(&s.rules, id, |r| r.id).is_none())
        {
            reason(&mut row, "rule_missing_or_ambiguous");
        }
        out.push(row);
    }
    for b in &s.gateway_bindings {
        let k = key(&s.instance, "GatewayTokenRuleBindings", b.id);
        if bad.contains(&k) {
            continue;
        }
        let mut row = item(
            "gateway_association",
            vec![k],
            None,
            &[
                "credential_reference_excluded",
                "current_ownership_unproven",
            ],
        );
        row.evidence.insert("rule_id".into(), b.rule_id.to_string());
        if unique(&s.rules, b.rule_id, |r| r.id).is_none() {
            reason(&mut row, "rule_missing_or_ambiguous");
        }
        out.push(row);
    }
}
