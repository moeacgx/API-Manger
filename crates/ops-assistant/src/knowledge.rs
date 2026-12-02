//! 不可变的知识修订；此内存聚合不声称具备数据库事务或持久化。
use crate::{
    Access, Actor, CommandAuthorizer, Error, Id, Target,
    evidence::{Assessment, EvidenceRead},
};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Status {
    Hypothesis,
    ObservedSupport,
    Reviewed,
    Invalidated,
    NeedsCheck,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Lesson {
    TrialDoesNotProveProfit,
    CheckTraffic,
    ReconcileCost,
    ReviewQuality,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Reason {
    AgentSuggestion,
    EvidenceUpdate,
    UserConfirmation,
    EvidenceExpired,
    Rollback,
}

#[derive(Clone, Copy, Debug)]
pub struct Change {
    pub lesson: Lesson,
    pub status: Status,
    pub reason: Reason,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Revision {
    pub number: u64,
    pub change: RevisionChange,
    pub actor: Actor,
    pub evidence: Assessment,
    pub created_at: u64,
    pub rollback_of: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct RevisionChange {
    pub lesson: Lesson,
    pub status: Status,
    pub reason: Reason,
}

#[derive(Debug)]
pub struct Knowledge {
    id: Id,
    target: Target,
    revisions: Vec<Revision>,
}

impl Knowledge {
    pub fn new(id: Id, target: Target) -> Self {
        Self {
            id,
            target,
            revisions: vec![],
        }
    }
    pub fn id(&self) -> &Id {
        &self.id
    }
    pub fn target(&self) -> &Target {
        &self.target
    }
    pub fn revisions(&self) -> &[Revision] {
        &self.revisions
    }
    pub fn append<R: EvidenceRead, A: CommandAuthorizer>(
        &mut self,
        expected: u64,
        change: Change,
        access: &Access<'_, R, A>,
    ) -> Result<&Revision, Error> {
        if self.revisions.len() as u64 != expected {
            return Err(Error::Conflict);
        }
        if matches!(change.status, Status::Reviewed | Status::Invalidated)
            != matches!(
                change.reason,
                Reason::UserConfirmation | Reason::EvidenceExpired
            )
        {
            return Err(Error::Forbidden);
        }
        if change.status == Status::Invalidated && change.reason != Reason::EvidenceExpired {
            return Err(Error::Forbidden);
        }
        if change.status == Status::NeedsCheck && change.reason == Reason::UserConfirmation {
            return Err(Error::Forbidden);
        }
        access.require(
            if change.reason == Reason::UserConfirmation {
                crate::Permission::ConfirmKnowledge
            } else {
                crate::Permission::EditKnowledge
            },
            &self.target,
        )?;
        let snapshot = access.snapshot(&self.target)?;
        let assessment = crate::evidence::assess(&snapshot, access.now, access.policy)?;
        let uncertain = assessment.flags.iter().any(|flag| {
            matches!(
                flag,
                crate::evidence::Flag::Missing
                    | crate::evidence::Flag::Unknown
                    | crate::evidence::Flag::TimeUnknown
                    | crate::evidence::Flag::Stale
                    | crate::evidence::Flag::LowCoverage
                    | crate::evidence::Flag::Contradictory
                    | crate::evidence::Flag::UnverifiedSource
            )
        });
        if change.status == Status::Reviewed
            && (change.reason != Reason::UserConfirmation
                || matches!(access.actor, Actor::Agent(_)))
        {
            return Err(Error::Forbidden);
        }
        if change.status == Status::ObservedSupport && matches!(access.actor, Actor::Agent(_)) {
            return Err(Error::Forbidden);
        }
        if change.status == Status::ObservedSupport
            && (change.reason != Reason::EvidenceUpdate || uncertain)
        {
            return Err(Error::EvidenceInsufficient);
        }
        if change.status == Status::Hypothesis && change.reason != Reason::AgentSuggestion {
            return Err(Error::Forbidden);
        }
        if uncertain && !matches!(change.status, Status::NeedsCheck | Status::Hypothesis) {
            return Err(Error::EvidenceInsufficient);
        }
        if change.status == Status::NeedsCheck
            && !matches!(change.reason, Reason::EvidenceUpdate | Reason::Rollback)
        {
            return Err(Error::Forbidden);
        }
        if matches!(change.status, Status::Invalidated | Status::Reviewed) && uncertain {
            return Err(Error::EvidenceInsufficient);
        }
        let revision = Revision {
            number: expected + 1,
            change: RevisionChange {
                lesson: change.lesson,
                status: change.status,
                reason: change.reason,
            },
            actor: access.actor.clone(),
            evidence: assessment,
            created_at: access.now,
            rollback_of: None,
        };
        self.revisions.push(revision);
        Ok(self.revisions.last().unwrap())
    }
    pub fn rollback<R: EvidenceRead, A: CommandAuthorizer>(
        &mut self,
        expected: u64,
        source: u64,
        access: &Access<'_, R, A>,
    ) -> Result<&Revision, Error> {
        if self.revisions.len() as u64 != expected || source == 0 || source > expected {
            return Err(Error::Conflict);
        }
        if matches!(access.actor, Actor::Agent(_)) {
            return Err(Error::Forbidden);
        }
        access.require(crate::Permission::RollbackKnowledge, &self.target)?;
        access.require(crate::Permission::EditKnowledge, &self.target)?;
        let snapshot = access.snapshot(&self.target)?;
        let assessment = crate::evidence::assess(&snapshot, access.now, access.policy)?;
        let previous = &self.revisions[(source - 1) as usize];
        let status = Status::NeedsCheck;
        let revision = Revision {
            number: expected + 1,
            change: RevisionChange {
                lesson: previous.change.lesson,
                status,
                reason: Reason::Rollback,
            },
            actor: access.actor.clone(),
            evidence: assessment,
            created_at: access.now,
            rollback_of: Some(source),
        };
        self.revisions.push(revision);
        Ok(self.revisions.last().unwrap())
    }
}
