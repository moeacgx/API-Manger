//! 只有服务端可信读取适配器能够提供证据；外部模型输出不具有证据写权。
use crate::{Error, Id, Target};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    ModelTrial,
    /// 已登记目录试测；不具有下游渠道、入库或路由证明。
    CatalogTrial,
    NewApiMaoTraffic,
    ReconciledCost,
    Estimate,
    ManualRecord,
    Simulation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Summary {
    Available,
    Unavailable,
    Profitable,
    LossMaking,
    CostReconciled,
    CostEstimated,
    HumanObservation,
    Unknown,
}

impl Summary {
    fn contradicts(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Available, Self::Unavailable)
                | (Self::Unavailable, Self::Available)
                | (Self::Profitable, Self::LossMaking)
                | (Self::LossMaking, Self::Profitable)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub start: u64,
    pub end: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EvidenceRef {
    pub id: Id,
    pub version: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    pub reference: EvidenceRef,
    pub source: Source,
    pub resource: Id,
    pub scope: Target,
    pub window: Option<Window>,
    pub observed_at: Option<u64>,
    pub coverage: Option<u64>,
    pub summary: Summary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub target: Target,
    pub business_version: u64,
    pub evidence: Vec<Evidence>,
}

/// 必须按稳定 ID 确认整个实例/渠道/组/模型关系存在，并在同一读取快照中返回版本。
pub trait EvidenceRead {
    fn read(&self, target: &Target) -> Result<Snapshot, Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Flag {
    Missing,
    Unknown,
    TimeUnknown,
    Stale,
    LowCoverage,
    Contradictory,
    DifferentBasis,
    Simulated,
    UnverifiedSource,
}

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub max_age_seconds: u64,
    pub min_coverage: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            max_age_seconds: 3600,
            min_coverage: 20,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assessment {
    pub evidence: Vec<Evidence>,
    pub flags: Vec<Flag>,
}

pub fn assess(snapshot: &Snapshot, now: u64, policy: Policy) -> Result<Assessment, Error> {
    if snapshot.business_version == 0
        || snapshot.evidence.len() > 32
        || policy.min_coverage == 0
        || policy.max_age_seconds == 0
    {
        return Err(Error::Invalid);
    }
    let mut flags = Vec::new();
    let mut add = |flag| {
        if !flags.contains(&flag) {
            flags.push(flag);
        }
    };
    if snapshot.evidence.is_empty() {
        add(Flag::Missing);
    }
    for (index, item) in snapshot.evidence.iter().enumerate() {
        if item.scope != snapshot.target {
            return Err(Error::Forbidden);
        }
        if item.reference.version == 0
            || snapshot.evidence[..index]
                .iter()
                .any(|e| e.reference.id == item.reference.id)
        {
            return Err(Error::Invalid);
        }
        if item.summary == Summary::Unknown {
            add(Flag::Unknown);
        }
        match (item.window, item.observed_at) {
            (Some(window), Some(observed)) => {
                if window.start > window.end || window.end > observed || observed > now {
                    return Err(Error::Invalid);
                }
                if now - window.end > policy.max_age_seconds
                    || now - observed > policy.max_age_seconds
                {
                    add(Flag::Stale);
                }
            }
            _ => add(Flag::TimeUnknown),
        }
        if item
            .coverage
            .is_none_or(|count| count < policy.min_coverage)
        {
            add(Flag::LowCoverage);
        }
        match item.source {
            Source::Simulation => add(Flag::Simulated),
            Source::Estimate | Source::ManualRecord => add(Flag::UnverifiedSource),
            _ => {}
        }
        for other in &snapshot.evidence[..index] {
            // 不跨来源、资源或时间窗口合并口径，也不把模拟结果作为真实矛盾。
            let same_basis = item.source == other.source
                && item.resource == other.resource
                && item.window == other.window;
            if same_basis
                && item.source != Source::Simulation
                && item.summary.contradicts(other.summary)
            {
                add(Flag::Contradictory);
            }
            if !same_basis {
                add(Flag::DifferentBasis);
            }
        }
    }
    Ok(Assessment {
        evidence: snapshot.evidence.clone(),
        flags,
    })
}

/// 只返回新鲜、覆盖充分且不冲突的证据；其他来源仍保留用于解释。
pub(crate) fn qualifies_for_lesson(
    item: &Evidence,
    all: &[Evidence],
    lesson: crate::knowledge::Lesson,
    now: u64,
    policy: Policy,
) -> bool {
    let expected = match lesson {
        crate::knowledge::Lesson::TrialDoesNotProveProfit
        | crate::knowledge::Lesson::ReviewQuality => Source::ModelTrial,
        crate::knowledge::Lesson::CheckTraffic => Source::NewApiMaoTraffic,
        crate::knowledge::Lesson::ReconcileCost => Source::ReconciledCost,
        crate::knowledge::Lesson::Unknown => return false,
    };
    (item.source == expected
        || (expected == Source::ModelTrial && item.source == Source::CatalogTrial))
        && qualifies(item, all, now, policy)
}

pub(crate) fn qualifies_for_action(
    item: &Evidence,
    all: &[Evidence],
    action: crate::preview::Action,
    now: u64,
    policy: Policy,
) -> bool {
    let expected = match action {
        crate::preview::Action::ReviewRouting => Source::NewApiMaoTraffic,
        crate::preview::Action::ReviewIntake => Source::ModelTrial,
        crate::preview::Action::ReviewCleanup => Source::ReconciledCost,
    };
    item.source == expected && qualifies(item, all, now, policy)
}

fn qualifies(item: &Evidence, all: &[Evidence], now: u64, policy: Policy) -> bool {
    if matches!(item.source, Source::Estimate | Source::ManualRecord)
        || item.summary == Summary::Unknown
        || item
            .coverage
            .is_none_or(|count| count < policy.min_coverage)
    {
        return false;
    }
    let Some(Window { start, end }) = item.window else {
        return false;
    };
    let Some(observed) = item.observed_at else {
        return false;
    };
    if start > end
        || end > observed
        || observed > now
        || now - end > policy.max_age_seconds
        || now - observed > policy.max_age_seconds
    {
        return false;
    }
    if !matches!(
        (item.source, item.summary),
        (
            Source::ModelTrial | Source::CatalogTrial,
            Summary::Available | Summary::Unavailable
        ) | (
            Source::NewApiMaoTraffic,
            Summary::Available | Summary::Unavailable
        ) | (
            Source::ReconciledCost,
            Summary::CostReconciled | Summary::Profitable | Summary::LossMaking
        )
    ) {
        return false;
    }
    !all.iter().any(|other| {
        other.reference.id != item.reference.id
            && other.source == item.source
            && other.resource == item.resource
            && other.window == item.window
            && item.summary.contradicts(other.summary)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            instance: Id::new("instance-a").unwrap(),
            channel: Id::new("channel-a").unwrap(),
            group: Id::new("group-a").unwrap(),
            model: Id::new("model-a").unwrap(),
        }
    }

    #[test]
    fn weak_unknown_and_simulated_evidence_remains_visible() {
        let snapshot = Snapshot {
            target: target(),
            business_version: 1,
            evidence: vec![Evidence {
                reference: EvidenceRef {
                    id: Id::new("test").unwrap(),
                    version: 1,
                },
                source: Source::Simulation,
                resource: Id::new("resource-a").unwrap(),
                scope: target(),
                window: None,
                observed_at: None,
                coverage: Some(1),
                summary: Summary::Unknown,
            }],
        };
        let result = assess(&snapshot, 1000, Policy::default()).unwrap();
        assert!(result.flags.contains(&Flag::Simulated));
        assert!(result.flags.contains(&Flag::Unknown));
        assert!(result.flags.contains(&Flag::TimeUnknown));
        assert!(result.flags.contains(&Flag::LowCoverage));
    }
}

#[cfg(test)]
mod catalog_scope_tests {
    use super::*;
    #[test]
    fn catalog_trial_supports_only_quality_knowledge_and_never_business_preview() {
        let target = Target {
            instance: Id::new("1").unwrap(),
            channel: Id::new("catalog-trial:registered").unwrap(),
            group: Id::new("catalog-group:registered").unwrap(),
            model: Id::new("catalog-model:registered").unwrap(),
        };
        let mut item = Evidence {
            reference: EvidenceRef {
                id: Id::new("quality-round:1").unwrap(),
                version: 1,
            },
            source: Source::CatalogTrial,
            resource: target.channel.clone(),
            scope: target,
            window: Some(Window { start: 1, end: 2 }),
            observed_at: Some(2),
            coverage: Some(20),
            summary: Summary::Available,
        };
        let policy = Policy::default();
        assert!(qualifies_for_lesson(
            &item,
            &[item.clone()],
            crate::knowledge::Lesson::ReviewQuality,
            2,
            policy
        ));
        for action in [
            crate::preview::Action::ReviewRouting,
            crate::preview::Action::ReviewIntake,
            crate::preview::Action::ReviewCleanup,
        ] {
            assert!(!qualifies_for_action(
                &item,
                &[item.clone()],
                action,
                2,
                policy
            ));
        }
        assert!(!qualifies_for_lesson(
            &item,
            &[item.clone()],
            crate::knowledge::Lesson::CheckTraffic,
            2,
            policy
        ));
        assert!(!qualifies_for_lesson(
            &item,
            &[item.clone()],
            crate::knowledge::Lesson::ReviewQuality,
            3603,
            policy
        ));
        item.coverage = Some(19);
        assert!(!qualifies_for_lesson(
            &item,
            &[item.clone()],
            crate::knowledge::Lesson::ReviewQuality,
            2,
            policy
        ));
        item.coverage = Some(100);
        item.source = Source::Simulation;
        assert!(!qualifies_for_lesson(
            &item,
            &[item.clone()],
            crate::knowledge::Lesson::ReviewQuality,
            2,
            policy
        ));
    }
}
