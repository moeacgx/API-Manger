//! 只有服务端可信读取适配器能够提供证据；外部模型输出不具有证据写权。
use crate::{Error, Id, Target};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Source {
    ModelTrial,
    NewApiMaoTraffic,
    ReconciledCost,
    Estimate,
    ManualRecord,
    Simulation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Window {
    pub start: u64,
    pub end: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EvidenceRef {
    pub id: Id,
    pub version: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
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
