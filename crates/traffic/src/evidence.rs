/// 限制关联标识的长度；不接收名称、用户标识、请求或响应正文。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Id(String);

impl Id {
    pub fn new(value: impl Into<String>) -> Result<Self, Reason> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 128
            || value.trim() != value
            || value.chars().any(char::is_control)
        {
            return Err(Reason::InvalidIdentity);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 模型是上层核验过的精确标识（完整代码或完整哈希），不做名称推断。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModelKey {
    pub instance: Id,
    pub channel_id: u64,
    pub group_code: Id,
    pub requested_model: Id,
    pub upstream_model: Id,
    pub binding_generation: u64,
}

impl ModelKey {
    pub fn validate(&self) -> Result<(), Reason> {
        if self.channel_id == 0 || self.binding_generation == 0 {
            return Err(Reason::InvalidIdentity);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    InvalidIdentity,
    MissingDimension,
    Unattributable,
    SharedScope,
    Unlicensed,
    OldBinding,
    OtherInstance,
    InvalidWindow,
    FutureObservation,
    Stale,
    MissingCoverage,
    DataLoss,
    MissingStatus,
    InsufficientSamples,
    InvalidCounts,
    LegacyBackfill,
    AggregateOnly,
    IsolatedFixture,
    Duplicate,
    OutOfOrder,
    Conflict,
    Overlap,
    ComparableReplacement,
    CapacityExceeded,
    MissingCapacity,
    CapacityMismatch,
    UnknownOwnership,
    ManualOwnership,
    HumanDisabled,
    OldReadback,
    UnsupportedModelOperation,
    InvalidPolicy,
    Overloaded,
    UpstreamLimited,
    SustainedModelFailure,
    StableLowCost,
    UnknownCost,
    HighCost,
    AtLimit,
    NoChange,
    AwaitingIndependentWindow,
    CoolingDown,
    IndependentRetestsRequired,
    ProbeFailed,
    ProbeNotIndependent,
    RestoredByRetests,
    AlreadyPaused,
    ResidualOutsideBinding,
    AwaitingReadback,
    ReceiptMismatch,
}

/// 时间使用调用方提供的单调业务时钟对应的 Unix 秒；库内不读取系统时钟。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub start: u64,
    pub end: u64,
}

impl Window {
    pub fn validate(self, observed_at: u64, now: u64, max_age: u64) -> Result<(), Reason> {
        if self.start >= self.end || self.end > observed_at {
            return Err(Reason::InvalidWindow);
        }
        if observed_at > now {
            return Err(Reason::FutureObservation);
        }
        if now - observed_at > max_age || now - self.end > max_age {
            return Err(Reason::Stale);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    NativeLive,
    LegacyBackfill,
    MixedOrUnknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrafficKind {
    Production,
    ActiveProbe { run: u64 },
    IsolatedFixture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    ExactModel,
    Shared,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Representation {
    /// 完整维度的已封闭窗口快照；可以源自实时采集，但不是实时事件流。
    ExactWindowSnapshot,
    /// 渠道、模型或分组缺少一个精确维度的汇总。
    Aggregate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatsBasis {
    /// 仅统计该不重叠窗口中的事实计数。
    WindowDelta,
    /// 截止窗口右边界的累计快照；同一起点的较新快照替换旧快照。
    CumulativeSnapshot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coverage {
    pub complete: bool,
    pub lost_events: u64,
    pub invalid_samples: u64,
    pub dimension_overflow: u64,
}

/// 分母都是整数。一次渠道尝试可能有多次上游调用，不能互换分母。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub attempts: u64,
    pub attempt_successes: u64,
    pub quality_eligible: u64,
    pub quality_successes: u64,
    pub upstream_calls: u64,
    pub upstream_status_known: u64,
    pub upstream_429: u64,
}

impl Counts {
    pub const MAX: u64 = 1_000_000_000_000;

    pub fn validate(self) -> Result<(), Reason> {
        let values = self.values();
        if values.into_iter().any(|v| v > Self::MAX)
            || self.attempt_successes > self.attempts
            || self.quality_eligible > self.attempts
            || self.quality_successes > self.quality_eligible
            || self.quality_successes > self.attempt_successes
            || self.upstream_status_known > self.upstream_calls
            || self.upstream_429 > self.upstream_status_known
        {
            return Err(Reason::InvalidCounts);
        }
        Ok(())
    }

    fn values(self) -> [u64; 7] {
        [
            self.attempts,
            self.attempt_successes,
            self.quality_eligible,
            self.quality_successes,
            self.upstream_calls,
            self.upstream_status_known,
            self.upstream_429,
        ]
    }

    pub(crate) fn dominates(self, other: Self) -> bool {
        self.values()
            .into_iter()
            .zip(other.values())
            .all(|(a, b)| a >= b)
    }

    pub fn rates(self) -> Result<Rates, Reason> {
        self.validate()?;
        Ok(Rates {
            attempt_success: Ratio::new(self.attempt_successes, self.attempts),
            quality_success: Ratio::new(self.quality_successes, self.quality_eligible),
            upstream_429: Ratio::new(self.upstream_429, self.upstream_status_known),
            status_coverage: Ratio::new(self.upstream_status_known, self.upstream_calls),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ratio {
    pub numerator: u64,
    pub denominator: u64,
    pub basis_points: u16,
}

impl Ratio {
    fn new(numerator: u64, denominator: u64) -> Option<Self> {
        (denominator != 0).then(|| Self {
            numerator,
            denominator,
            basis_points: (u128::from(numerator) * 10_000 / u128::from(denominator)) as u16,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rates {
    pub attempt_success: Option<Ratio>,
    pub quality_success: Option<Ratio>,
    pub upstream_429: Option<Ratio>,
    pub status_coverage: Option<Ratio>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub key: ModelKey,
    pub source: Id,
    pub origin: Origin,
    pub kind: TrafficKind,
    pub scope: Scope,
    pub representation: Representation,
    pub stats_basis: StatsBasis,
    pub window: Window,
    pub server_observed_at: u64,
    pub coverage: Coverage,
    pub counts: Counts,
}

/// 可信许可端口的核验结果；不是鉴权实现，也不是下游请求参数。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permit {
    pub key: ModelKey,
    pub source: Id,
    pub production_allowed: bool,
    pub probes_allowed: bool,
    pub expires_at: u64,
}

impl Evidence {
    pub(crate) fn validate(
        &self,
        permit: &Permit,
        now: u64,
        max_age: u64,
        min_samples: u64,
    ) -> Result<Rates, Reason> {
        self.key.validate()?;
        if self.key.instance != permit.key.instance {
            return Err(Reason::OtherInstance);
        }
        if self.key.binding_generation != permit.key.binding_generation {
            return Err(Reason::OldBinding);
        }
        if self.key != permit.key || self.source != permit.source || now >= permit.expires_at {
            return Err(Reason::Unlicensed);
        }
        match self.kind {
            TrafficKind::Production if !permit.production_allowed => {
                return Err(Reason::Unlicensed);
            }
            TrafficKind::ActiveProbe { .. } if !permit.probes_allowed => {
                return Err(Reason::Unlicensed);
            }
            TrafficKind::IsolatedFixture => return Err(Reason::IsolatedFixture),
            _ => {}
        }
        match self.scope {
            Scope::Shared => return Err(Reason::SharedScope),
            Scope::Unknown => return Err(Reason::Unattributable),
            Scope::ExactModel => {}
        }
        if self.representation != Representation::ExactWindowSnapshot {
            return Err(Reason::AggregateOnly);
        }
        if self.origin != Origin::NativeLive {
            return Err(Reason::LegacyBackfill);
        }
        self.window
            .validate(self.server_observed_at, now, max_age)?;
        self.counts.validate()?;
        if !self.coverage.complete {
            return Err(Reason::MissingCoverage);
        }
        if self.coverage.lost_events > 0
            || self.coverage.invalid_samples > 0
            || self.coverage.dimension_overflow > 0
        {
            return Err(Reason::DataLoss);
        }
        if self.counts.attempts < min_samples
            || self.counts.quality_eligible < min_samples
            || self.counts.upstream_calls < min_samples
        {
            return Err(Reason::InsufficientSamples);
        }
        // 未知状态码绝不计为“无 429”；明确无 HTTP 响应可由适配器计入已知样本。
        if self.counts.upstream_status_known != self.counts.upstream_calls {
            return Err(Reason::MissingStatus);
        }
        self.counts.rates()
    }
}
