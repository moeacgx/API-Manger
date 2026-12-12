use crate::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub max_age: u64,
    pub min_samples: u64,
    pub bad_below_bps: u16,
    pub healthy_at_least_bps: u16,
    pub consecutive_windows: u16,
    pub cooldown_seconds: u64,
    pub recovery_passes: u16,
    pub max_concurrency: u32,
    pub growth_step: u32,
    pub low_cost_micro_usd: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            max_age: 120,
            min_samples: 10,
            bad_below_bps: 8000,
            healthy_at_least_bps: 9900,
            consecutive_windows: 2,
            cooldown_seconds: 60,
            recovery_passes: 3,
            max_concurrency: 32,
            growth_step: 2,
            low_cost_micro_usd: 100,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapacitySample {
    pub key: ModelKey,
    pub source: Id,
    pub window: Window,
    pub server_observed_at: u64,
    pub kind: TrafficKind,
    pub scope: Scope,
    pub complete: bool,
    pub in_flight: u32,
    pub concurrency_limit: u32,
    pub upstream_insufficient: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ownership {
    VerifiedManaged,
    Manual,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelState {
    Enabled,
    ManagedPaused { paused_at: u64 },
    HumanDisabled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Readback {
    pub key: ModelKey,
    pub owner: Ownership,
    pub manager: Id,
    pub version: u64,
    pub observed_at: u64,
    pub state: ModelState,
    /// 必须是精确模型操作；权重设为零不能证明停止调度。
    pub exact_model_operations: bool,
    pub concurrency_limit: Option<u32>,
}

/// 成本是已核验的同口径单位价格；未知时传 None，本库不排序。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnitCost {
    pub micro_usd_per_million_tokens: u64,
}

pub struct Context<'a> {
    pub permit: &'a Permit,
    pub readback: &'a Readback,
    pub expected_manager: &'a Id,
    pub expected_version: u64,
    pub capacity: Option<&'a CapacitySample>,
    pub cost: Option<UnitCost>,
    pub now: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    TightenConcurrency {
        from: u32,
        to: u32,
    },
    /// 上层仅可在已核验的同优先级目标间安排分流，本项不是具体写命令。
    ConsiderSamePriorityDiversion,
    PauseModel,
    ResumeModel,
    IncreaseConcurrency {
        from: u32,
        to: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub sequence: u64,
    pub key: ModelKey,
    pub source: Id,
    pub window: Window,
    pub server_observed_at: u64,
    pub based_on_readback_version: u64,
    pub action: Action,
    pub reason: Reason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assessment {
    pub key: ModelKey,
    pub reason: Reason,
    pub rates: Option<Rates>,
    pub proposal: Option<Proposal>,
}

#[derive(Clone, Debug)]
struct Track {
    last: Option<Evidence>,
    last_probe: Option<Evidence>,
    failure_streak: u16,
    healthy_streak: u16,
    current: Option<Readback>,
    pending: Option<PendingProposal>,
    sequence: u64,
    continue_after: u64,
    recovery_runs: Vec<u64>,
    recovery_ends: Vec<u64>,
    latest_probe_run: u64,
    latest_probe_end: u64,
    recovery_epoch: Option<(u64, u64)>,
}

pub struct Engine {
    max_models: usize,
    policy: Policy,
    tracks: std::collections::BTreeMap<ModelKey, Track>,
}

impl Engine {
    pub fn new(max_models: usize, policy: Policy) -> Result<Self, Reason> {
        if max_models == 0
            || max_models > 100_000
            || policy.max_age == 0
            || policy.min_samples == 0
            || policy.min_samples > Counts::MAX
            || policy.bad_below_bps >= policy.healthy_at_least_bps
            || policy.healthy_at_least_bps > 10_000
            || policy.consecutive_windows < 2
            || policy.recovery_passes < 2
            || policy.recovery_passes > 100
            || policy.cooldown_seconds == 0
            || policy.max_concurrency == 0
            || policy.growth_step == 0
        {
            return Err(Reason::InvalidPolicy);
        }
        Ok(Self {
            max_models,
            policy,
            tracks: std::collections::BTreeMap::new(),
        })
    }

    pub fn evaluate(&mut self, evidence: Evidence, context: Context<'_>) -> Assessment {
        let key = evidence.key.clone();
        let mut result = Assessment {
            key: key.clone(),
            reason: Reason::NoChange,
            rates: None,
            proposal: None,
        };
        let permit = context.permit;
        let rb = context.readback;
        let blocked = if rb.key.instance != key.instance {
            Some(Reason::OtherInstance)
        } else if rb.key.binding_generation != key.binding_generation {
            Some(Reason::OldBinding)
        } else if rb.key != key {
            Some(Reason::Unattributable)
        } else if rb.owner == Ownership::Manual {
            Some(Reason::ManualOwnership)
        } else if rb.owner == Ownership::Unknown || rb.manager != *context.expected_manager {
            Some(Reason::UnknownOwnership)
        } else if rb.version == 0
            || rb.version != context.expected_version
            || rb.observed_at > context.now
            || context.now.saturating_sub(rb.observed_at) > self.policy.max_age
        {
            Some(Reason::OldReadback)
        } else if rb.state == ModelState::HumanDisabled {
            Some(Reason::HumanDisabled)
        } else if !rb.exact_model_operations {
            Some(Reason::UnsupportedModelOperation)
        } else if key != permit.key {
            Some(if key.instance != permit.key.instance {
                Reason::OtherInstance
            } else {
                Reason::Unlicensed
            })
        } else {
            None
        };
        if let Some(reason) = blocked {
            if let Some(track) = self.tracks.get_mut(&key) {
                track.failure_streak = 0;
                track.healthy_streak = 0;
                track.recovery_runs.clear();
                track.recovery_ends.clear();
            }
            result.reason = reason;
            return result;
        }

        let rates = match evidence.validate(
            permit,
            context.now,
            self.policy.max_age,
            self.policy.min_samples,
        ) {
            Ok(rates) => rates,
            Err(reason) => {
                if let Some(track) = self.tracks.get_mut(&key) {
                    // 拒绝样本只打断自身的正式证据流；隔离夹具不参与任何序列。
                    match evidence.kind {
                        TrafficKind::Production => {
                            track.failure_streak = 0;
                            track.healthy_streak = 0;
                        }
                        TrafficKind::ActiveProbe { .. } => {
                            track.recovery_runs.clear();
                            track.recovery_ends.clear();
                        }
                        TrafficKind::IsolatedFixture => {}
                    }
                }
                result.reason = reason;
                return result;
            }
        };

        if let Some(current) = self.tracks.get(&key).and_then(|t| t.current.as_ref())
            && (rb.version < current.version
                || rb.observed_at < current.observed_at
                || (rb.version == current.version && !same_configuration(rb, current)))
        {
            result.reason = Reason::OldReadback;
            return result;
        }

        let is_probe = matches!(evidence.kind, TrafficKind::ActiveProbe { .. });
        if let Some(previous) = self.tracks.get(&key).and_then(|track| {
            if is_probe {
                track.last_probe.as_ref()
            } else {
                track.last.as_ref()
            }
        }) {
            if evidence.source != previous.source || evidence.stats_basis != previous.stats_basis {
                result.reason = Reason::Conflict;
                return result;
            }
            if evidence.window == previous.window {
                let mut same = evidence.clone();
                same.server_observed_at = previous.server_observed_at;
                result.reason = if same == *previous {
                    Reason::Duplicate
                } else if !is_probe
                    && evidence.stats_basis == StatsBasis::CumulativeSnapshot
                    && evidence.server_observed_at > previous.server_observed_at
                    && evidence.counts.dominates(previous.counts)
                {
                    Reason::ComparableReplacement
                } else {
                    Reason::Conflict
                };
                if result.reason == Reason::ComparableReplacement {
                    result.rates = Some(rates);
                    self.tracks.get_mut(&key).expect("已存在的跟踪键").last = Some(evidence);
                }
                return result;
            }
            if evidence.server_observed_at < previous.server_observed_at {
                result.reason = Reason::OutOfOrder;
                return result;
            }
            if evidence.window.start < previous.window.start {
                result.reason = Reason::OutOfOrder;
                return result;
            }
            match evidence.stats_basis {
                StatsBasis::WindowDelta => {
                    if evidence.window.start < previous.window.end {
                        result.reason = Reason::Overlap;
                        return result;
                    }
                }
                StatsBasis::CumulativeSnapshot => {
                    if evidence.window.start != previous.window.start {
                        result.reason = Reason::Conflict;
                        return result;
                    }
                    if evidence.window.end <= previous.window.end {
                        result.reason = Reason::OutOfOrder;
                        return result;
                    }
                    if !evidence.counts.dominates(previous.counts) {
                        result.reason = Reason::Conflict;
                        return result;
                    }
                    result.reason = Reason::ComparableReplacement;
                }
            }
        }
        if !self.tracks.contains_key(&key) && self.tracks.len() >= self.max_models {
            result.reason = Reason::CapacityExceeded;
            return result;
        }

        let sequence = self.tracks.get(&key).map_or(0, |t| t.sequence);
        let Some(next_sequence) = sequence.checked_add(1) else {
            result.reason = Reason::CapacityExceeded;
            return result;
        };
        let record = || Proposal {
            sequence: next_sequence,
            key: key.clone(),
            source: evidence.source.clone(),
            window: evidence.window,
            server_observed_at: evidence.server_observed_at,
            based_on_readback_version: rb.version,
            action: Action::PauseModel,
            reason: Reason::NoChange,
        };
        let track = self.tracks.entry(key.clone()).or_insert(Track {
            last: None,
            last_probe: None,
            failure_streak: 0,
            healthy_streak: 0,
            current: None,
            pending: None,
            sequence: 0,
            continue_after: 0,
            recovery_runs: Vec::new(),
            recovery_ends: Vec::new(),
            latest_probe_run: 0,
            latest_probe_end: 0,
            recovery_epoch: None,
        });

        if track
            .current
            .as_ref()
            .is_some_and(|current| rb.version > current.version)
        {
            track.reset_streaks();
        }
        track.current = Some(rb.clone());
        if let Some(pending) = &track.pending
            && rb.version > pending.proposal.based_on_readback_version
            && rb.manager == pending.manager
            && rb.observed_at >= pending.created_at
            && confirms_action(rb, &pending.proposal)
        {
            track.pending = None;
            track.reset_streaks();
            track.continue_after = context.now;
        }
        if track.pending.is_some() || evidence.window.start < track.continue_after {
            result.rates = Some(rates);
            if is_probe {
                track.last_probe = Some(evidence);
            } else {
                track.last = Some(evidence);
            }
            result.reason = Reason::AwaitingReadback;
            return result;
        }

        // 累计快照包含旧样本，只替换展示证据，绝不增加独立窗口计数。
        if evidence.stats_basis == StatsBasis::CumulativeSnapshot {
            if is_probe {
                result.rates = None;
                result.reason = Reason::ProbeNotIndependent;
            } else {
                result.rates = Some(rates);
                track.last = Some(evidence);
                track.failure_streak = 0;
                track.healthy_streak = 0;
                result.reason = Reason::ComparableReplacement;
            }
            return result;
        }

        if matches!(rb.state, ModelState::ManagedPaused { .. }) {
            let paused_at = match rb.state {
                ModelState::ManagedPaused { paused_at } => paused_at,
                _ => 0,
            };
            let epoch = (rb.version, paused_at);
            if track.recovery_epoch != Some(epoch) {
                track.recovery_runs.clear();
                track.recovery_ends.clear();
                track.recovery_epoch = Some(epoch);
            }
            if context.now < paused_at.saturating_add(self.policy.cooldown_seconds)
                || evidence.window.start < paused_at.saturating_add(self.policy.cooldown_seconds)
            {
                result.reason = Reason::CoolingDown;
                return result;
            }
            if !matches!(evidence.kind, TrafficKind::ActiveProbe { .. }) {
                result.reason = Reason::AwaitingIndependentWindow;
                return result;
            }
            let run = match evidence.kind {
                TrafficKind::ActiveProbe { run } => run,
                _ => 0,
            };
            if run == 0
                || run <= track.latest_probe_run
                || evidence.window.end <= track.latest_probe_end
            {
                result.rates = None;
                result.reason = Reason::ProbeNotIndependent;
                return result;
            }
            track.latest_probe_run = run;
            track.latest_probe_end = evidence.window.end;
            if track
                .last_probe
                .as_ref()
                .is_some_and(|p| evidence.window.start != p.window.end)
            {
                track.recovery_runs.clear();
                track.recovery_ends.clear();
            }
            result.rates = Some(rates);
            track.last_probe = Some(evidence.clone());
            let passed = rates
                .quality_success
                .map(|v| v.basis_points >= self.policy.healthy_at_least_bps)
                .unwrap_or(false)
                && rates
                    .upstream_429
                    .map(|v| v.numerator == 0)
                    .unwrap_or(false);
            if !passed {
                track.recovery_runs.clear();
                track.recovery_ends.clear();
                result.reason = Reason::ProbeFailed;
                return result;
            }
            track.recovery_runs.push(run);
            track.recovery_ends.push(evidence.window.end);
            track
                .recovery_runs
                .truncate(self.policy.recovery_passes as usize);
            track
                .recovery_ends
                .truncate(self.policy.recovery_passes as usize);
            if track.recovery_runs.len() >= self.policy.recovery_passes as usize {
                let mut proposal = record();
                proposal.action = Action::ResumeModel;
                proposal.reason = Reason::RestoredByRetests;
                track.propose(&proposal, rb, context.now);
                result.reason = Reason::RestoredByRetests;
                result.proposal = Some(proposal);
            } else {
                result.reason = Reason::IndependentRetestsRequired;
            }
            return result;
        }

        if matches!(evidence.kind, TrafficKind::ActiveProbe { .. }) {
            result.rates = Some(rates);
            track.last_probe = Some(evidence);
            result.reason = Reason::NoChange;
            return result;
        }
        if track
            .last
            .as_ref()
            .is_some_and(|p| p.window.end != evidence.window.start)
        {
            track.failure_streak = 0;
            track.healthy_streak = 0;
        }
        result.rates = Some(rates);
        track.last = Some(evidence.clone());
        let verified_capacity = context
            .capacity
            .filter(|c| valid_capacity(c, &evidence, context.now, self.policy.max_age));
        if rates.upstream_429.map(|v| v.numerator > 0).unwrap_or(false)
            || verified_capacity
                .is_some_and(|c| c.upstream_insufficient || c.in_flight >= c.concurrency_limit)
        {
            track.failure_streak = 0;
            track.healthy_streak = 0;
            result.reason = if rates.upstream_429.is_some_and(|v| v.numerator > 0) {
                Reason::UpstreamLimited
            } else {
                Reason::Overloaded
            };
            if let Some(capacity) = context.capacity.filter(|c| {
                valid_capacity(c, &evidence, context.now, self.policy.max_age)
                    && rb.concurrency_limit == Some(c.concurrency_limit)
                    && c.concurrency_limit > 1
            }) {
                let to = (capacity.concurrency_limit / 2)
                    .max(capacity.in_flight)
                    .max(1);
                if to < capacity.concurrency_limit {
                    let mut proposal = record();
                    proposal.action = Action::TightenConcurrency {
                        from: capacity.concurrency_limit,
                        to,
                    };
                    proposal.reason = result.reason;
                    track.propose(&proposal, rb, context.now);
                    result.proposal = Some(proposal);
                    return result;
                }
            }
            let mut proposal = record();
            proposal.action = Action::ConsiderSamePriorityDiversion;
            proposal.reason = result.reason;
            result.proposal = Some(proposal);
            return result;
        }
        let healthy = rates
            .quality_success
            .is_some_and(|v| v.basis_points >= self.policy.healthy_at_least_bps);
        let bad = rates
            .quality_success
            .is_some_and(|v| v.basis_points < self.policy.bad_below_bps);
        if bad {
            track.failure_streak = track.failure_streak.saturating_add(1);
            track.healthy_streak = 0;
        } else if healthy {
            track.failure_streak = 0;
            track.healthy_streak = track.healthy_streak.saturating_add(1);
        } else {
            track.failure_streak = 0;
            track.healthy_streak = 0;
        }
        if track.failure_streak >= self.policy.consecutive_windows {
            let mut proposal = record();
            proposal.action = Action::PauseModel;
            proposal.reason = Reason::SustainedModelFailure;
            track.propose(&proposal, rb, context.now);
            result.reason = Reason::SustainedModelFailure;
            result.proposal = Some(proposal);
            return result;
        }

        if healthy
            && track.healthy_streak >= self.policy.consecutive_windows
            && rates.upstream_429.is_some_and(|v| v.numerator == 0)
        {
            match context.cost {
                None => {
                    result.reason = Reason::UnknownCost;
                    return result;
                }
                Some(cost)
                    if cost.micro_usd_per_million_tokens > self.policy.low_cost_micro_usd =>
                {
                    result.reason = Reason::HighCost;
                    return result;
                }
                Some(_) => {}
            }
            if let Some(capacity) = context.capacity.filter(|c| {
                valid_capacity(c, &evidence, context.now, self.policy.max_age)
                    && rb.concurrency_limit == Some(c.concurrency_limit)
                    && c.concurrency_limit > 0
                    && c.in_flight < c.concurrency_limit
            }) {
                if capacity.concurrency_limit >= self.policy.max_concurrency {
                    result.reason = Reason::AtLimit;
                    return result;
                }
                let to = capacity
                    .concurrency_limit
                    .saturating_add(self.policy.growth_step)
                    .min(self.policy.max_concurrency);
                if to > capacity.concurrency_limit {
                    let mut proposal = record();
                    proposal.action = Action::IncreaseConcurrency {
                        from: capacity.concurrency_limit,
                        to,
                    };
                    proposal.reason = Reason::StableLowCost;
                    result.reason = Reason::StableLowCost;
                    track.propose(&proposal, rb, context.now);
                    result.proposal = Some(proposal);
                    return result;
                }
            } else {
                result.reason = if context.capacity.is_some() {
                    Reason::CapacityMismatch
                } else {
                    Reason::MissingCapacity
                };
                return result;
            }
        }
        result.reason = if healthy {
            Reason::NoChange
        } else {
            Reason::AwaitingIndependentWindow
        };
        result
    }
}

fn valid_capacity(capacity: &CapacitySample, evidence: &Evidence, now: u64, max_age: u64) -> bool {
    capacity.key == evidence.key
        && capacity.source == evidence.source
        && capacity.window == evidence.window
        && capacity.server_observed_at == evidence.server_observed_at
        && capacity.scope == Scope::ExactModel
        && capacity.complete
        && capacity.kind == TrafficKind::Production
        && capacity
            .window
            .validate(capacity.server_observed_at, now, max_age)
            .is_ok()
        && capacity.in_flight <= capacity.concurrency_limit
        && capacity.concurrency_limit > 0
}

/// 仅允许可信执行账本实现，不得直接转发客户端提交的布尔值。
pub trait ReceiptVerifier {
    fn verify(&self, proposal: &Proposal, receipt: &ExecutionReceipt) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionOutcome {
    RejectedBeforeApply,
    CancelledBeforeSubmit,
    DefinitelyNotSubmitted,
    SubmissionUnknown,
}

/// 这是可信账本的内部输入契约，没有 HTTP/反序列化入口。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionReceipt {
    pub proposal: Proposal,
    pub manager: Id,
    pub outcome: ExecutionOutcome,
    pub observed_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingProposal {
    pub proposal: Proposal,
    pub manager: Id,
    pub created_at: u64,
    pub unknown: bool,
}

impl Track {
    fn reset_streaks(&mut self) {
        self.failure_streak = 0;
        self.healthy_streak = 0;
        self.recovery_runs.clear();
        self.recovery_ends.clear();
    }

    fn propose(&mut self, proposal: &Proposal, readback: &Readback, now: u64) {
        self.sequence = proposal.sequence;
        self.pending = Some(PendingProposal {
            proposal: proposal.clone(),
            manager: readback.manager.clone(),
            created_at: now,
            unknown: false,
        });
    }
}

fn same_configuration(a: &Readback, b: &Readback) -> bool {
    a.key == b.key
        && a.state == b.state
        && a.concurrency_limit == b.concurrency_limit
        && a.owner == b.owner
        && a.manager == b.manager
        && a.exact_model_operations == b.exact_model_operations
}

fn confirms_action(readback: &Readback, proposal: &Proposal) -> bool {
    match proposal.action {
        Action::PauseModel => matches!(readback.state, ModelState::ManagedPaused { paused_at }
            if paused_at >= proposal.server_observed_at && paused_at <= readback.observed_at),
        Action::ResumeModel => readback.state == ModelState::Enabled,
        Action::IncreaseConcurrency { to, .. } | Action::TightenConcurrency { to, .. } => {
            readback.state == ModelState::Enabled && readback.concurrency_limit == Some(to)
        }
        Action::ConsiderSamePriorityDiversion => false,
    }
}

impl Engine {
    /// 只读状态与本次拒绝样本分开；调用方仍须按时间判断展示新鲜度。
    pub fn accepted_evidence(&self, key: &ModelKey, probe: bool) -> Option<&Evidence> {
        self.tracks.get(key).and_then(|t| {
            if probe {
                t.last_probe.as_ref()
            } else {
                t.last.as_ref()
            }
        })
    }

    pub fn pending(&self, key: &ModelKey) -> Option<&PendingProposal> {
        self.tracks.get(key).and_then(|t| t.pending.as_ref())
    }

    pub fn current_readback(&self, key: &ModelKey) -> Option<&Readback> {
        self.tracks.get(key).and_then(|t| t.current.as_ref())
    }

    /// 必须由当前许可下的可信账本核验端口调用；不提供自动超时解锁。
    pub fn receive_receipt(
        &mut self,
        receipt: &ExecutionReceipt,
        context: Context<'_>,
        verifier: &impl ReceiptVerifier,
    ) -> Result<(), Reason> {
        let key = &receipt.proposal.key;
        let rb = context.readback;
        let permit = context.permit;
        let track = self.tracks.get_mut(key).ok_or(Reason::ReceiptMismatch)?;
        let pending = track.pending.as_mut().ok_or(Reason::ReceiptMismatch)?;
        if receipt.proposal != pending.proposal
            || receipt.manager != pending.manager
            || &receipt.manager != context.expected_manager
            || &rb.key != key
            || &permit.key != key
            || permit.source != receipt.proposal.source
            || context.now >= permit.expires_at
            || (matches!(receipt.proposal.action, Action::ResumeModel) && !permit.probes_allowed)
            || (!matches!(receipt.proposal.action, Action::ResumeModel)
                && !permit.production_allowed)
            || rb.owner != Ownership::VerifiedManaged
            || rb.manager != receipt.manager
            || rb.state == ModelState::HumanDisabled
            || !rb.exact_model_operations
            || rb.version != receipt.proposal.based_on_readback_version
            || rb.version != context.expected_version
            || rb.observed_at > context.now
            || context.now.saturating_sub(rb.observed_at) > self.policy.max_age
            || receipt.observed_at < pending.created_at
            || receipt.observed_at > context.now
            || context.now.saturating_sub(receipt.observed_at) > self.policy.max_age
            || track.current.as_ref().is_none_or(|current| {
                rb.version != current.version
                    || rb.observed_at < current.observed_at
                    || !same_configuration(rb, current)
            })
            || !verifier.verify(&pending.proposal, receipt)
        {
            return Err(Reason::ReceiptMismatch);
        }
        if receipt.outcome == ExecutionOutcome::SubmissionUnknown {
            pending.unknown = true;
            return Ok(());
        }
        // 一旦提交结果不明，迟到的取消/未提交不能覆盖；需新版本回读或人工账本处置。
        if pending.unknown {
            return Err(Reason::AwaitingReadback);
        }
        track.pending = None;
        track.reset_streaks();
        track.continue_after = context.now;
        Ok(())
    }
}
