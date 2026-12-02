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
    paused_at: Option<u64>,
    resume_proposed: bool,
    recovery_runs: Vec<u64>,
    recovery_ends: Vec<u64>,
    latest_probe_run: u64,
    latest_probe_end: u64,
    proposal_version: u64,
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
                    track.failure_streak = 0;
                    track.healthy_streak = 0;
                    track.recovery_runs.clear();
                    track.recovery_ends.clear();
                }
                result.reason = reason;
                return result;
            }
        };
        result.rates = Some(rates);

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

        let record = || Proposal {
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
            paused_at: None,
            resume_proposed: false,
            recovery_runs: Vec::new(),
            recovery_ends: Vec::new(),
            latest_probe_run: 0,
            latest_probe_end: 0,
            proposal_version: 0,
            recovery_epoch: None,
        });

        // 累计快照包含旧样本，只替换展示证据，绝不增加独立窗口计数。
        if evidence.stats_basis == StatsBasis::CumulativeSnapshot {
            if is_probe {
                result.reason = Reason::ProbeNotIndependent;
            } else {
                track.last = Some(evidence);
                track.failure_streak = 0;
                track.healthy_streak = 0;
                result.reason = Reason::ComparableReplacement;
            }
            return result;
        }

        if matches!(rb.state, ModelState::ManagedPaused { .. }) {
            if track.proposal_version > 0
                && !track.resume_proposed
                && rb.version <= track.proposal_version
            {
                result.reason = Reason::OldReadback;
                return result;
            }
            if track.resume_proposed {
                result.reason = Reason::AwaitingReadback;
                return result;
            }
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
            track.paused_at = Some(paused_at);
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
                track.resume_proposed = true;
                track.proposal_version = rb.version;
                result.reason = Reason::RestoredByRetests;
                result.proposal = Some(proposal);
            } else {
                result.reason = Reason::IndependentRetestsRequired;
            }
            return result;
        }

        if track.paused_at.is_some() {
            if track.resume_proposed
                && rb.version > track.proposal_version
                && rb.observed_at >= track.latest_probe_end
            {
                track.paused_at = None;
                track.resume_proposed = false;
                track.recovery_runs.clear();
                track.recovery_ends.clear();
                track.failure_streak = 0;
                track.healthy_streak = 0;
            } else {
                result.reason = Reason::AwaitingReadback;
                return result;
            }
        }

        if matches!(evidence.kind, TrafficKind::ActiveProbe { .. }) {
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
            track.paused_at = Some(context.now);
            track.proposal_version = rb.version;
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
