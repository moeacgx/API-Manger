//! 不可变的知识修订；此内存聚合不声称具备数据库事务或持久化。
use crate::{
    Access, Actor, CommandAuthorizer, Error, Id, Target,
    evidence::{Assessment, EvidenceRead},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Hypothesis,
    ObservedSupport,
    Reviewed,
    Invalidated,
    NeedsCheck,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lesson {
    TrialDoesNotProveProfit,
    CheckTraffic,
    ReconcileCost,
    ReviewQuality,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub number: u64,
    pub change: RevisionChange,
    pub actor: Actor,
    pub evidence: Assessment,
    pub created_at: u64,
    pub rollback_of: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    offset: u64,
}

impl Knowledge {
    pub fn new(id: Id, target: Target) -> Self {
        Self {
            id,
            target,
            revisions: vec![],
            offset: 0,
        }
    }
    pub(crate) fn restore(id: Id, target: Target, revisions: Vec<Revision>, head: u64) -> Self {
        let offset = head - revisions.len() as u64;
        Self {
            id,
            target,
            revisions,
            offset,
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
        if (self.offset + self.revisions.len() as u64) != expected {
            return Err(Error::Conflict);
        }
        if change.reason == Reason::Rollback {
            return Err(Error::Forbidden);
        }
        if matches!(access.actor, Actor::Agent(_)) && change.status != Status::Hypothesis {
            return Err(Error::Forbidden);
        }
        if (change.reason == Reason::AgentSuggestion) != matches!(access.actor, Actor::Agent(_)) {
            return Err(Error::Forbidden);
        }
        let permission = match change.status {
            Status::Hypothesis => crate::Permission::SuggestKnowledge,
            Status::ObservedSupport => crate::Permission::EditKnowledge,
            Status::Reviewed => crate::Permission::ConfirmKnowledge,
            Status::Invalidated => crate::Permission::InvalidateKnowledge,
            Status::NeedsCheck => crate::Permission::ConfirmKnowledge,
        };
        access.require(permission, &self.target)?;
        let snapshot = access.snapshot(&self.target)?;
        let assessment = crate::evidence::assess(&snapshot, access.now, access.policy)?;
        let qualified: Vec<_> = assessment
            .evidence
            .iter()
            .filter(|item| {
                crate::evidence::qualifies_for_lesson(
                    item,
                    &assessment.evidence,
                    change.lesson,
                    access.now,
                    access.policy,
                )
            })
            .collect();
        match change.status {
            Status::Hypothesis if change.reason == Reason::AgentSuggestion => {}
            Status::Hypothesis => return Err(Error::Forbidden),
            Status::ObservedSupport
                if change.reason == Reason::EvidenceUpdate && !qualified.is_empty() => {}
            Status::ObservedSupport => return Err(Error::EvidenceInsufficient),
            Status::Reviewed
                if change.reason == Reason::UserConfirmation && !qualified.is_empty() => {}
            Status::Reviewed => return Err(Error::EvidenceInsufficient),
            Status::NeedsCheck if change.reason == Reason::EvidenceUpdate => {}
            Status::NeedsCheck => return Err(Error::Forbidden),
            Status::Invalidated if change.reason == Reason::EvidenceExpired => {
                let supported = self
                    .revisions
                    .last()
                    .filter(|r| {
                        matches!(r.change.status, Status::ObservedSupport | Status::Reviewed)
                    })
                    .ok_or(Error::Conflict)?;
                if change.lesson != supported.change.lesson {
                    return Err(Error::Conflict);
                }
                let old: Vec<_> = supported
                    .evidence
                    .evidence
                    .iter()
                    .filter(|item| {
                        crate::evidence::qualifies_for_lesson(
                            item,
                            &supported.evidence.evidence,
                            supported.change.lesson,
                            supported.created_at,
                            access.policy,
                        )
                    })
                    .collect();
                if old.is_empty() {
                    return Err(Error::Conflict);
                }
                if old.iter().all(|prior| {
                    assessment.evidence.iter().any(|current| {
                        current.reference == prior.reference
                            && crate::evidence::qualifies_for_lesson(
                                current,
                                &assessment.evidence,
                                supported.change.lesson,
                                access.now,
                                access.policy,
                            )
                    })
                }) {
                    return Err(Error::EvidenceInsufficient);
                }
            }
            Status::Invalidated => return Err(Error::Forbidden),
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
        if (self.offset + self.revisions.len() as u64) != expected
            || source == 0
            || source > expected
        {
            return Err(Error::Conflict);
        }
        if matches!(access.actor, Actor::Agent(_)) {
            return Err(Error::Forbidden);
        }
        access.require(crate::Permission::RollbackKnowledge, &self.target)?;
        access.require(crate::Permission::EditKnowledge, &self.target)?;
        let snapshot = access.snapshot(&self.target)?;
        let assessment = crate::evidence::assess(&snapshot, access.now, access.policy)?;
        let previous = self
            .revisions
            .iter()
            .find(|r| r.number == source)
            .ok_or(Error::NotFound)?;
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
