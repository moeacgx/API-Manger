use crate::*;
use rust_decimal::Decimal;
use std::collections::{BTreeMap, BTreeSet};

fn add(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    a.checked_add(b).ok_or(Error::Overflow)
}
fn div(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    a.checked_div(b).ok_or(Error::Overflow)
}
fn valid_window(window: &Window) -> bool {
    window.start < window.end
}
fn contains(outer: &Window, inner: &Window) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}
fn currency(value: &str) -> bool {
    value.len() == 3 && value.bytes().all(|c| c.is_ascii_uppercase())
}
fn valid_evidence(e: &Evidence, scope: &Scope, side: Side) -> bool {
    e.side == side
        && !e.source.trim().is_empty()
        && !e.instance_id.trim().is_empty()
        && !e.record_id.trim().is_empty()
        && (side == Side::Upstream
            || (e.instance_id == scope.instance_id
                && e.binding_generation == scope.binding_generation))
}
fn issue(issues: &mut Vec<Issue>, e: &Evidence, reason: &'static str) {
    issues.push(Issue {
        evidence: e.clone(),
        reason,
    });
}

fn unique<'a, T: PartialEq>(
    records: impl Iterator<Item = (&'a Evidence, &'a T)>,
    issues: &mut Vec<Issue>,
) -> BTreeMap<Evidence, Option<&'a T>> {
    let mut result = BTreeMap::new();
    for (key, value) in records {
        match result.entry(key.clone()) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(Some(value));
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                if slot.get().is_some_and(|old| old != value) {
                    slot.insert(None);
                    issue(issues, key, "conflicting_replay");
                }
            }
        }
    }
    result
}

/// 将包含缓存的输入转换为互斥桶；绝不同时计入总输入与缓存读写。
fn quantities(meter: &Meter, unit: &Unit) -> Result<BTreeMap<Component, Decimal>, &'static str> {
    let mut items = BTreeMap::new();
    for item in &meter.items {
        if item.quantity < Decimal::ZERO || item.quantity.fract() != Decimal::ZERO {
            return Err("invalid_quantity");
        }
        if (unit == &Unit::Image) != (item.component == Component::Image)
            || items
                .insert(item.component.clone(), item.quantity)
                .is_some()
        {
            return Err("overlapping_or_incompatible_components");
        }
    }
    if items.is_empty() {
        return Err("missing_meter");
    }
    if meter.input_basis == InputBasis::IncludesCache {
        if unit == &Unit::Image {
            return Err("image_has_token_basis");
        }
        let total = *items
            .get(&Component::InputMiss)
            .ok_or("missing_total_input")?;
        let cached = items
            .get(&Component::CacheRead)
            .copied()
            .unwrap_or_default()
            .checked_add(
                items
                    .get(&Component::CacheWrite)
                    .copied()
                    .unwrap_or_default(),
            )
            .ok_or("quantity_overflow")?;
        let miss = total
            .checked_sub(cached)
            .filter(|n| *n >= Decimal::ZERO)
            .ok_or("cache_exceeds_input")?;
        items.insert(Component::InputMiss, miss);
    }
    Ok(items)
}

struct Calculator<'a> {
    input: &'a Input,
    issues: Vec<Issue>,
    conversions: Vec<Conversion>,
}
impl Calculator<'_> {
    fn convert(&mut self, money: &Money, e: &Evidence, at: i64) -> Result<Option<Decimal>, Error> {
        let fail = if money.amount < Decimal::ZERO {
            Some("negative_amount_requires_separate_adjustment")
        } else if money.currency.as_deref().is_none_or(|c| !currency(c)) {
            Some("missing_or_invalid_currency")
        } else {
            None
        };
        if let Some(reason) = fail {
            issue(&mut self.issues, e, reason);
            return Ok(None);
        }
        if money.currency.as_deref() == Some(&self.input.currency) {
            return Ok(Some(money.amount));
        }
        let rate = money.fx.as_ref().and_then(|v| {
            self.input.exchange_rates.iter().find(|r| {
                &r.version == v
                    && Some(r.from.as_str()) == money.currency.as_deref()
                    && r.to == self.input.currency
                    && r.valid.start <= at
                    && at < r.valid.end
            })
        });
        let Some(rate) = rate else {
            issue(&mut self.issues, e, "missing_explicit_exchange_rate");
            return Ok(None);
        };
        let converted = money.amount.checked_mul(rate.rate).ok_or(Error::Overflow)?;
        self.conversions.push(Conversion {
            evidence: e.clone(),
            original: money.clone(),
            converted,
            rate: rate.clone(),
        });
        Ok(Some(converted))
    }

    fn priced(
        &mut self,
        meter: &Meter,
        scope: &Scope,
        rates: &[Rate],
        e: &Evidence,
    ) -> Result<Option<BTreeMap<Component, Decimal>>, Error> {
        let items = match quantities(meter, &scope.unit) {
            Ok(items) => items,
            Err(reason) => {
                issue(&mut self.issues, e, reason);
                return Ok(None);
            }
        };
        let mut result = BTreeMap::new();
        for (component, quantity) in items {
            if quantity == Decimal::ZERO {
                result.insert(component, Decimal::ZERO);
                continue;
            }
            let Some(rate) = rates.iter().find(|r| r.component == component) else {
                issue(&mut self.issues, e, "missing_component_rate");
                return Ok(None);
            };
            let Some(price) = self.convert(&rate.price, e, scope.window.start)? else {
                return Ok(None);
            };
            // 先除再乘，避免原始 Token 数扩大中间结果。Decimal 运算不使用浮点。
            let quantity = if scope.unit == Unit::MillionTokens {
                div(quantity, Decimal::from(1_000_000))?
            } else {
                quantity
            };
            result.insert(
                component,
                quantity.checked_mul(price).ok_or(Error::Overflow)?,
            );
        }
        Ok(Some(result))
    }

    fn bill_cost(
        &mut self,
        bill: &Bill,
        attempt: &Attempt,
    ) -> Result<Option<BTreeMap<Component, Decimal>>, Error> {
        if !valid_evidence(&bill.evidence, &bill.scope, Side::Upstream)
            || bill.scope != attempt.scope
            || bill.rule != attempt.rule
        {
            issue(
                &mut self.issues,
                &bill.evidence,
                "bill_attribution_or_rule_mismatch",
            );
            return Ok(None);
        }
        if !bill.complete || matches!(bill.state, BillState::Pending | BillState::Disputed) {
            issue(
                &mut self.issues,
                &bill.evidence,
                "bill_incomplete_pending_or_disputed",
            );
            return Ok(None);
        }
        let items = match quantities(&attempt.meter, &attempt.scope.unit) {
            Ok(items) => items,
            Err(reason) => {
                issue(&mut self.issues, &bill.evidence, reason);
                return Ok(None);
            }
        };
        let mut costs = BTreeMap::new();
        for charge in &bill.charges {
            // 已收费组件必须在该尝试的显式用量桶中；额外费用不得伪装成 Token 费用。
            if !items.contains_key(&charge.component) || costs.contains_key(&charge.component) {
                issue(
                    &mut self.issues,
                    &bill.evidence,
                    "unknown_or_duplicate_bill_component",
                );
                return Ok(None);
            }
            let Some(value) =
                self.convert(&charge.money, &bill.evidence, bill.scope.window.start)?
            else {
                return Ok(None);
            };
            costs.insert(charge.component.clone(), value);
        }
        if items
            .iter()
            .any(|(c, q)| *q > Decimal::ZERO && !costs.contains_key(c))
        {
            issue(&mut self.issues, &bill.evidence, "missing_bill_component");
            return Ok(None);
        }
        Ok(Some(costs))
    }
}

fn sum(values: impl IntoIterator<Item = Decimal>) -> Result<Decimal, Error> {
    values.into_iter().try_fold(Decimal::ZERO, add)
}
fn complete_sum(values: &[Option<Decimal>]) -> Result<Option<Decimal>, Error> {
    if values.is_empty() || values.iter().any(Option::is_none) {
        return Ok(None);
    }
    Ok(Some(sum(values.iter().flatten().copied())?))
}
fn total(values: &[Option<Decimal>]) -> Result<Total, Error> {
    Ok(Total {
        known_amount: sum(values.iter().flatten().copied())?,
        known_records: values.iter().flatten().count(),
        expected_records: values.len(),
        total: complete_sum(values)?,
    })
}
fn merge(
    target: &mut BTreeMap<Component, Decimal>,
    source: BTreeMap<Component, Decimal>,
) -> Result<(), Error> {
    for (component, amount) in source {
        let previous = target.entry(component).or_default();
        *previous = add(*previous, amount)?;
    }
    Ok(())
}
fn profit(
    revenue: Option<Decimal>,
    cost: Option<Decimal>,
) -> Result<(Option<Decimal>, Option<Decimal>), Error> {
    let Some((revenue, cost)) = revenue.zip(cost) else {
        return Ok((None, None));
    };
    let profit = revenue.checked_sub(cost).ok_or(Error::Overflow)?;
    Ok((
        Some(profit),
        if revenue > Decimal::ZERO {
            Some(div(profit, revenue)?)
        } else {
            None
        },
    ))
}

fn validate(input: &Input) -> Result<(), Error> {
    if !currency(&input.currency)
        || !valid_window(&input.window)
        || input.minimum_samples == 0
        || input.low_margin < Decimal::ZERO
        || input.low_margin > Decimal::ONE
        || input.cache_deviation < Decimal::ZERO
    {
        return Err(Error::Invalid("report_policy"));
    }
    let mut keys = BTreeSet::new();
    for rule in &input.rules {
        if rule.version.id.is_empty()
            || rule.version.revision == 0
            || !valid_window(&rule.valid)
            || !keys.insert(rule.version.clone())
        {
            return Err(Error::Invalid("rule_version"));
        }
        for rates in [&rule.estimated, &rule.reference] {
            let mut components = BTreeSet::new();
            if rates.iter().any(|r| !components.insert(&r.component)) {
                return Err(Error::Invalid("duplicate_rate_component"));
            }
        }
    }
    keys.clear();
    for rate in &input.exchange_rates {
        if !keys.insert(rate.version.clone())
            || rate.version.id.is_empty()
            || rate.version.revision == 0
            || !currency(&rate.from)
            || !currency(&rate.to)
            || rate.from == rate.to
            || rate.rate <= Decimal::ZERO
            || rate.source.trim().is_empty()
            || !valid_date(&rate.date)
            || !valid_window(&rate.valid)
        {
            return Err(Error::Invalid("exchange_rate"));
        }
    }
    Ok(())
}

fn valid_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes
            .iter()
            .enumerate()
            .any(|(i, b)| i != 4 && i != 7 && !b.is_ascii_digit())
    {
        return false;
    }
    let year = value[..4].parse::<u32>().unwrap_or_default();
    let month = value[5..7].parse::<u32>().unwrap_or_default();
    let day = value[8..].parse::<u32>().unwrap_or_default();
    let max = match month {
        4 | 6 | 9 | 11 => 30,
        2 => {
            if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) {
                29
            } else {
                28
            }
        }
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    year > 0 && day > 0 && day <= max
}

/// 整份替代修订先取最新，再校验。最新版本待核对时不得回退旧版美化结果。
fn latest_bills<'a>(
    input: &'a Input,
    issues: &mut Vec<Issue>,
) -> BTreeMap<Evidence, Vec<&'a Bill>> {
    type Settlement = (String, String, u64, String);
    let mut settlements: BTreeMap<Settlement, Vec<&Bill>> = BTreeMap::new();
    for bill in &input.bills {
        if bill.settlement_id.trim().is_empty() || bill.revision == 0 {
            issue(issues, &bill.evidence, "invalid_settlement");
            continue;
        }
        settlements
            .entry((
                bill.evidence.source.clone(),
                bill.evidence.instance_id.clone(),
                bill.evidence.binding_generation,
                bill.settlement_id.clone(),
            ))
            .or_default()
            .push(bill);
    }
    let mut result: BTreeMap<Evidence, Vec<&Bill>> = BTreeMap::new();
    for bills in settlements.values() {
        let revision = bills.iter().map(|b| b.revision).max().unwrap_or_default();
        let current: Vec<_> = bills
            .iter()
            .copied()
            .filter(|b| b.revision == revision)
            .collect();
        let first = current[0];
        // 修订若改变归属或同版本内容冲突，所有涉及的尝试都隔离。
        let conflict =
            current.iter().any(|b| *b != first) || bills.iter().any(|b| b.attempt != first.attempt);
        for bill in bills {
            if bill.revision < revision {
                issue(issues, &bill.evidence, "superseded_revision");
            }
            if conflict {
                issue(issues, &bill.evidence, "conflicting_settlement");
            }
        }
        if conflict {
            for bill in bills {
                result.entry(bill.attempt.clone()).or_default();
            }
        } else {
            result.entry(first.attempt.clone()).or_default().push(first);
        }
    }
    result
}

pub fn reconcile(input: &Input) -> Result<Report, Error> {
    validate(input)?;
    let mut calc = Calculator {
        input,
        issues: vec![],
        conversions: vec![],
    };
    let requests = unique(
        input.requests.iter().map(|r| (&r.evidence, r)),
        &mut calc.issues,
    );
    let attempts = unique(
        input.attempts.iter().map(|r| (&r.evidence, r)),
        &mut calc.issues,
    );
    // 稳定请求键索引避免对每个请求扫描整个尝试表。
    let mut attempts_by_request: BTreeMap<Evidence, BTreeSet<Evidence>> = BTreeMap::new();
    for attempt in &input.attempts {
        attempts_by_request
            .entry(attempt.request.clone())
            .or_default()
            .insert(attempt.evidence.clone());
    }
    let coverage_records = unique(
        input.attempt_coverage.iter().map(|r| (&r.evidence, r)),
        &mut calc.issues,
    );
    let mut coverage_by_request: BTreeMap<Evidence, BTreeSet<Evidence>> = BTreeMap::new();
    for coverage in &input.attempt_coverage {
        coverage_by_request
            .entry(coverage.request.clone())
            .or_default()
            .insert(coverage.evidence.clone());
    }
    let bills = latest_bills(input, &mut calc.issues);
    let mut results = Vec::new();
    let mut actual_values = Vec::new();
    let mut estimated_values = Vec::new();
    let mut reconciled_values = Vec::new();
    let mut linked_attempts = BTreeSet::new();
    let mut accepted_bills = BTreeSet::new();
    let mut advice = Vec::new();
    for (key, request) in &requests {
        let Some(request) = request else {
            actual_values.push(None);
            estimated_values.push(None);
            reconciled_values.push(None);
            continue;
        };
        if !request.authorized
            || !valid_evidence(key, &request.scope, Side::Downstream)
            || !valid_window(&request.scope.window)
            || !contains(&input.window, &request.scope.window)
            || request.scope.binding_generation == 0
            || [
                &request.scope.instance_id,
                &request.scope.channel_id,
                &request.scope.group_id,
                &request.scope.model,
                &request.scope.purpose,
            ]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            issue(
                &mut calc.issues,
                key,
                "unauthorized_or_invalid_request_scope",
            );
            actual_values.push(None);
            estimated_values.push(None);
            reconciled_values.push(None);
            continue;
        }
        let rule = input.rules.iter().find(|r| {
            r.version == request.rule
                && r.model == request.scope.model
                && r.purpose == request.scope.purpose
                && r.unit == request.scope.unit
                && contains(&r.valid, &request.scope.window)
        });
        if rule.is_none() {
            issue(&mut calc.issues, key, "unknown_or_ineffective_rule");
        }
        let revenue = match &request.final_revenue {
            Some(money) => calc.convert(money, key, request.scope.window.start)?,
            None => {
                issue(&mut calc.issues, key, "missing_final_revenue");
                None
            }
        };
        let reference_cost = match rule {
            Some(rule) => calc
                .priced(&request.meter, &request.scope, &rule.reference, key)?
                .map(|v| sum(v.values().copied()))
                .transpose()?,
            None => None,
        };
        let mut actual = Vec::new();
        let mut estimated = Vec::new();
        let mut reconciled = Vec::new();
        let mut actual_components = BTreeMap::new();
        let mut estimated_components = BTreeMap::new();
        let mut bill_evidence = Vec::new();
        let observed_keys = attempts_by_request.get(key).cloned().unwrap_or_default();
        let selected_coverage = coverage_by_request.get(key);
        let mut expected_keys = BTreeSet::new();
        let mut expected_attempts = None;
        let mut coverage_status = CoverageStatus::Unknown;
        let mut coverage_valid = false;
        if let Some(coverage_keys) = selected_coverage {
            if coverage_keys.len() != 1 {
                coverage_status = CoverageStatus::Conflict;
                issue(&mut calc.issues, key, "multiple_attempt_coverage_records");
            } else if let Some(Some(attestation)) =
                coverage_records.get(coverage_keys.first().expect("one coverage key"))
            {
                if !attestation.authorized
                    || attestation.request != *key
                    || attestation.scope != request.scope
                    || !valid_evidence(&attestation.evidence, &request.scope, Side::Downstream)
                {
                    coverage_status = CoverageStatus::Conflict;
                    issue(
                        &mut calc.issues,
                        &attestation.evidence,
                        "unauthorized_or_mismatched_attempt_coverage",
                    );
                } else {
                    let (listed, terminal_status, is_complete) = match &attestation.state {
                        CoverageState::Complete { attempt_ids } => {
                            expected_attempts = Some(attempt_ids.len());
                            (attempt_ids.as_slice(), CoverageStatus::Complete, true)
                        }
                        CoverageState::NoBillableAttempts => {
                            expected_attempts = Some(0);
                            (&[][..], CoverageStatus::NoBillableAttempts, true)
                        }
                        CoverageState::Incomplete { known_attempt_ids } => (
                            known_attempt_ids.as_slice(),
                            CoverageStatus::Incomplete,
                            false,
                        ),
                    };
                    let mut valid_ids = true;
                    for attempt_id in listed {
                        if !valid_evidence(attempt_id, &request.scope, Side::Downstream)
                            || !expected_keys.insert(attempt_id.clone())
                        {
                            valid_ids = false;
                        }
                    }
                    let terminal_matches = match &attestation.state {
                        CoverageState::Complete { .. } => {
                            !expected_keys.is_empty() && expected_keys == observed_keys
                        }
                        CoverageState::NoBillableAttempts => observed_keys.is_empty(),
                        CoverageState::Incomplete { .. } => expected_keys == observed_keys,
                    };
                    if !valid_ids {
                        coverage_status = CoverageStatus::Conflict;
                        issue(
                            &mut calc.issues,
                            &attestation.evidence,
                            "invalid_attempt_coverage_keys",
                        );
                    } else if is_complete && !terminal_matches {
                        coverage_status = CoverageStatus::Incomplete;
                        issue(
                            &mut calc.issues,
                            &attestation.evidence,
                            "attempt_coverage_mismatch",
                        );
                    } else if !is_complete && !terminal_matches {
                        coverage_status = CoverageStatus::Conflict;
                        issue(
                            &mut calc.issues,
                            &attestation.evidence,
                            "attempt_coverage_mismatch",
                        );
                    } else {
                        coverage_status = terminal_status;
                        coverage_valid = is_complete && terminal_matches;
                        if !coverage_valid {
                            issue(
                                &mut calc.issues,
                                &attestation.evidence,
                                "attempt_coverage_incomplete",
                            );
                        }
                    }
                }
            } else {
                coverage_status = CoverageStatus::Conflict;
                issue(&mut calc.issues, key, "conflicting_attempt_coverage_replay");
            }
        } else {
            issue(&mut calc.issues, key, "missing_attempt_coverage");
        }
        let coverage_ratio = match coverage_status {
            CoverageStatus::Complete | CoverageStatus::NoBillableAttempts => Some(Decimal::ONE),
            CoverageStatus::Incomplete
                if expected_attempts.is_some_and(|count| count > 0)
                    && expected_keys.len() == expected_attempts.unwrap_or_default() =>
            {
                let matched = expected_keys.intersection(&observed_keys).count();
                Some(div(
                    Decimal::from(matched as u64),
                    Decimal::from(expected_attempts.unwrap_or_default() as u64),
                )?)
            }
            _ => None,
        };

        for attempt_key in &observed_keys {
            let attempt = attempts.get(attempt_key).copied().flatten();
            let Some(attempt) = attempt else {
                linked_attempts.insert(attempt_key.clone());
                actual.push(None);
                estimated.push(None);
                reconciled.push(None);
                continue;
            };
            linked_attempts.insert(attempt_key.clone());
            if attempt.scope != request.scope
                || attempt.rule != request.rule
                || rule.is_none()
                || !valid_evidence(attempt_key, &attempt.scope, Side::Downstream)
                || attempt_key == key
            {
                issue(
                    &mut calc.issues,
                    attempt_key,
                    "attempt_attribution_or_rule_mismatch",
                );
                actual.push(None);
                estimated.push(None);
                reconciled.push(None);
                continue;
            }
            let estimated_map = calc.priced(
                &attempt.meter,
                &attempt.scope,
                &rule.unwrap().estimated,
                attempt_key,
            )?;
            estimated.push(
                estimated_map
                    .as_ref()
                    .map(|v| sum(v.values().copied()))
                    .transpose()?,
            );
            if let Some(values) = estimated_map {
                merge(&mut estimated_components, values)?;
            }
            let selected = bills.get(attempt_key);
            let bill = selected.filter(|v| v.len() == 1).map(|v| v[0]);
            let Some(bill) = bill else {
                issue(
                    &mut calc.issues,
                    attempt_key,
                    if selected.is_some() {
                        "conflicting_or_multiple_settlements"
                    } else {
                        "missing_final_bill"
                    },
                );
                actual.push(None);
                reconciled.push(None);
                continue;
            };
            accepted_bills.insert(attempt_key.clone());
            let costs = calc.bill_cost(bill, attempt)?;
            let amount = costs
                .as_ref()
                .map(|v| sum(v.values().copied()))
                .transpose()?;
            actual.push(amount);
            reconciled.push(if bill.state == BillState::Reconciled {
                amount
            } else {
                None
            });
            if let Some(costs) = costs {
                merge(&mut actual_components, costs)?;
                bill_evidence.push(bill.evidence.clone());
            }
            if bill.state == BillState::Paid {
                issue(&mut calc.issues, &bill.evidence, "paid_not_reconciled");
            }
        }
        if coverage_valid && coverage_status == CoverageStatus::NoBillableAttempts {
            actual.push(Some(Decimal::ZERO));
            estimated.push(Some(Decimal::ZERO));
            reconciled.push(Some(Decimal::ZERO));
        }
        if !coverage_valid {
            actual.push(None);
            estimated.push(None);
            reconciled.push(None);
        }
        if actual.is_empty() {
            issue(&mut calc.issues, key, "missing_attempt_coverage");
            actual.push(None);
            estimated.push(None);
            reconciled.push(None);
        }
        let actual_cost = complete_sum(&actual)?;
        let estimated_cost = complete_sum(&estimated)?;
        let reconciled_cost = complete_sum(&reconciled)?;
        let actual_known_cost = sum(actual.iter().flatten().copied())?;
        let reconciled_known_cost = sum(reconciled.iter().flatten().copied())?;
        actual_values.extend(actual);
        estimated_values.extend(estimated);
        reconciled_values.extend(reconciled);
        let (gross_profit, gross_margin) = profit(revenue, actual_cost)?;
        let mut evidence = vec![key.clone()];
        evidence.extend(bill_evidence.clone());
        if gross_margin.is_some_and(|v| v < input.low_margin) {
            advice.push(Advice {
                kind: AdviceKind::LowMargin,
                evidence: evidence.clone(),
                windows: vec![request.scope.window.clone()],
            });
        }
        let cache_actual = sum([Component::CacheRead, Component::CacheWrite]
            .iter()
            .filter_map(|c| actual_components.get(c))
            .copied())?;
        let cache_estimated = sum([Component::CacheRead, Component::CacheWrite]
            .iter()
            .filter_map(|c| estimated_components.get(c))
            .copied())?;
        let cache_limit = cache_estimated
            .checked_mul(add(Decimal::ONE, input.cache_deviation)?)
            .ok_or(Error::Overflow)?;
        if actual_cost.is_some() && estimated_cost.is_some() && cache_actual > cache_limit {
            advice.push(Advice {
                kind: AdviceKind::CacheCostDeviation,
                evidence,
                windows: vec![request.scope.window.clone()],
            });
        }
        results.push(RequestResult {
            evidence: key.clone(),
            scope: request.scope.clone(),
            rule: request.rule.clone(),
            attempts: observed_keys.len(),
            expected_attempts,
            coverage: coverage_status,
            coverage_ratio,
            actual_known_cost,
            reconciled_known_cost,
            revenue,
            actual_cost,
            estimated_cost,
            reconciled_cost,
            reference_cost,
            actual_components,
            estimated_components,
            bill_evidence,
            gross_profit,
            gross_margin,
            basis: ResultBasis {
                report_currency: input.currency.clone(),
                benchmark_version: request.rule.clone(),
                group_id: request.scope.group_id.clone(),
                model: request.scope.model.clone(),
                purpose: request.scope.purpose.clone(),
                unit: request.scope.unit.clone(),
                provenance: input.provenance.clone(),
                eligible_group_requests: 0,
            },
        });
    }
    let mut group_populations: BTreeMap<(Version, String, String, String, Unit), usize> =
        BTreeMap::new();
    for row in &results {
        *group_populations
            .entry((
                row.basis.benchmark_version.clone(),
                row.basis.group_id.clone(),
                row.basis.model.clone(),
                row.basis.purpose.clone(),
                row.basis.unit.clone(),
            ))
            .or_default() += 1;
    }
    for row in &mut results {
        row.basis.eligible_group_requests = group_populations[&(
            row.basis.benchmark_version.clone(),
            row.basis.group_id.clone(),
            row.basis.model.clone(),
            row.basis.purpose.clone(),
            row.basis.unit.clone(),
        )];
    }
    for key in attempts
        .keys()
        .filter(|key| !linked_attempts.contains(*key))
    {
        issue(&mut calc.issues, key, "unattributed_attempt");
        actual_values.push(None);
        estimated_values.push(None);
        reconciled_values.push(None);
    }
    for (key, values) in &bills {
        if !accepted_bills.contains(key) {
            for bill in values {
                issue(&mut calc.issues, &bill.evidence, "unattributed_bill");
            }
            // 未知归因无法补全任何请求，也不能声称全局成本完整。
            if !attempts.contains_key(key) {
                actual_values.push(None);
                reconciled_values.push(None);
            }
        }
    }
    let mut revenues: Vec<_> = results.iter().map(|r| r.revenue).collect();
    revenues.extend(std::iter::repeat_n(None, requests.len() - results.len()));
    let revenue = total(&revenues)?;
    let actual_cost = total(&actual_values)?;
    let estimated_cost = total(&estimated_values)?;
    let reconciled_cost = total(&reconciled_values)?;
    let (gross_profit, gross_margin) = profit(revenue.total, actual_cost.total)?;
    let multiplier = weighted_multiplier(&results, input.minimum_samples, input.window.clone())?;
    Ok(Report {
        provenance: input.provenance.clone(),
        currency: input.currency.clone(),
        window: input.window.clone(),
        request_count: requests.len(),
        attempt_count: attempts.len(),
        revenue,
        actual_cost,
        estimated_cost,
        reconciled_cost,
        gross_profit,
        gross_margin,
        multiplier,
        requests: results,
        issues: calc.issues,
        conversions: calc.conversions,
        advice,
    })
}

/// 调用方先按同模型、用途、计费单位和组筛选；函数再次拒绝混合口径。
pub fn weighted_multiplier(
    rows: &[RequestResult],
    minimum_samples: usize,
    window: Window,
) -> Result<Multiplier, Error> {
    if minimum_samples == 0 || !valid_window(&window) || rows.is_empty() {
        return Err(Error::Invalid("multiplier_policy"));
    }
    let basis = &rows[0].basis;
    if rows.iter().any(|r| {
        r.basis != *basis
            || r.scope.group_id != basis.group_id
            || r.scope.model != basis.model
            || r.scope.purpose != basis.purpose
            || r.scope.unit != basis.unit
            || r.rule != basis.benchmark_version
            || !contains(&window, &r.scope.window)
    }) {
        return Err(Error::Invalid("mixed_multiplier_basis"));
    }
    if rows.len() > basis.eligible_group_requests {
        return Err(Error::Invalid("multiplier_population_overflow"));
    }
    let mut numerator = Decimal::ZERO;
    let mut denominator = Decimal::ZERO;
    let mut included_requests = 0;
    let mut seen = BTreeSet::new();
    for row in rows {
        if !seen.insert(&row.evidence) {
            return Err(Error::Invalid("duplicate_multiplier_request"));
        }
        if matches!(
            row.coverage,
            CoverageStatus::Complete | CoverageStatus::NoBillableAttempts
        ) && row.coverage_ratio == Some(Decimal::ONE)
            && let Some((actual, reference)) = row
                .reconciled_cost
                .zip(row.reference_cost)
                .filter(|(a, r)| *a >= Decimal::ZERO && *r > Decimal::ZERO)
        {
            numerator = add(numerator, actual)?;
            denominator = add(denominator, reference)?;
            included_requests += 1;
        }
    }
    let eligible_requests = basis.eligible_group_requests;
    let coverage = Some(div(
        Decimal::from(included_requests as u64),
        Decimal::from(eligible_requests as u64),
    )?);
    let fully_reconciled = rows
        .iter()
        .filter(|r| {
            matches!(
                r.coverage,
                CoverageStatus::Complete | CoverageStatus::NoBillableAttempts
            ) && r.coverage_ratio == Some(Decimal::ONE)
                && r.reconciled_cost.is_some()
        })
        .count();
    let state = if rows.len() < eligible_requests || fully_reconciled < eligible_requests {
        MultiplierState::PartialCoverage
    } else if included_requests == 0 {
        MultiplierState::NoComparableSamples
    } else if included_requests < minimum_samples {
        MultiplierState::InsufficientSamples
    } else {
        MultiplierState::Complete
    };
    let value = if state == MultiplierState::Complete && denominator > Decimal::ZERO {
        Some(div(numerator, denominator)?)
    } else {
        None
    };
    Ok(Multiplier {
        numerator,
        denominator,
        included_requests,
        eligible_requests,
        minimum_samples,
        value,
        state,
        coverage,
        currency: basis.report_currency.clone(),
        benchmark_version: basis.benchmark_version.clone(),
        group_id: basis.group_id.clone(),
        model: basis.model.clone(),
        purpose: basis.purpose.clone(),
        unit: basis.unit.clone(),
        provenance: basis.provenance.clone(),
        window,
        real_coverage: if basis.provenance == Provenance::Observed {
            coverage
        } else {
            None
        },
    })
}

/// 只生成建议；至少两个相邻、不重叠窗口，同币种同线路且每窗成本完整。
pub fn persistent_loss(
    reports: &[Report],
    minimum_windows: usize,
) -> Result<Option<Advice>, Error> {
    if minimum_windows < 2 {
        return Err(Error::Invalid("loss_window_count"));
    }
    if reports.len() < minimum_windows {
        return Ok(None);
    }
    let reports = &reports[reports.len() - minimum_windows..];
    let Some(first) = reports[0].requests.first() else {
        return Ok(None);
    };
    for (i, report) in reports.iter().enumerate() {
        if report.currency != reports[0].currency
            || report.provenance != reports[0].provenance
            || (i > 0 && reports[i - 1].window.end != report.window.start)
            || report.requests.is_empty()
            || report.requests.iter().any(|r| {
                let mut a = r.scope.clone();
                let mut b = first.scope.clone();
                a.window = window_dummy();
                b.window = window_dummy();
                a != b
            })
        {
            return Err(Error::Invalid("mixed_loss_scope_or_windows"));
        }
        if report.gross_profit.is_none_or(|v| v >= Decimal::ZERO) {
            return Ok(None);
        }
    }
    Ok(Some(Advice {
        kind: AdviceKind::PersistentLoss,
        evidence: reports
            .iter()
            .flat_map(|r| {
                r.requests.iter().flat_map(|r| {
                    std::iter::once(r.evidence.clone()).chain(r.bill_evidence.clone())
                })
            })
            .collect(),
        windows: reports.iter().map(|r| r.window.clone()).collect(),
    }))
}
fn window_dummy() -> Window {
    Window { start: 0, end: 1 }
}
