//! 可替换提供者只能消费结构化脱敏输入并提出预定义动作，不拥有工具和业务写端口。
use crate::{
    Access, Actor, AssistantRole, CommandAuthorizer, Error, Permission, Target,
    evidence::{Assessment, EvidenceRead, EvidenceRef, Flag},
};
use serde::{Deserialize, Serialize};
use std::{future::Future, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    ReviewRouting,
    ReviewIntake,
    ReviewCleanup,
}

impl Action {
    pub fn permission(self) -> Permission {
        match self {
            Self::ReviewRouting => Permission::PreviewRouting,
            Self::ReviewIntake => Permission::PreviewIntake,
            Self::ReviewCleanup => Permission::PreviewCleanup,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Budget {
    pub timeout: Duration,
    pub max_tokens: u32,
    pub max_output_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderInput {
    pub target: Target,
    pub business_version: u64,
    pub assessment: Assessment,
    pub max_tokens: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ProviderFailure {
    Failed,
    TimedOut,
    Disabled,
    InvalidOutput,
    BudgetExceeded,
}

pub trait Provider {
    fn propose(
        &self,
        input: ProviderInput,
    ) -> impl Future<Output = Result<Vec<u8>, ProviderFailure>> + Send;
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderOutput {
    pub action: Action,
    pub evidence_indices: Vec<usize>,
    pub used_tokens: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Preview {
    target: Target,
    business_version: u64,
    evidence: Vec<EvidenceRef>,
    assessment: Assessment,
    action: Action,
    expires_at: u64,
    required_permission: Permission,
}

impl Preview {
    pub fn target(&self) -> &Target {
        &self.target
    }
    pub fn business_version(&self) -> u64 {
        self.business_version
    }
    pub fn assessment(&self) -> &Assessment {
        &self.assessment
    }
    pub fn action(&self) -> Action {
        self.action
    }
    pub fn evidence(&self) -> &[EvidenceRef] {
        &self.evidence
    }
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }
    pub fn required_permission(&self) -> Permission {
        self.required_permission
    }
    pub fn revalidate<R: EvidenceRead, A: CommandAuthorizer>(
        &self,
        access: &Access<'_, R, A>,
    ) -> Result<(), Error> {
        if access.now >= self.expires_at {
            return Err(Error::Expired);
        }
        access.require(Permission::ExplainOperations, &self.target)?;
        access.require(self.required_permission, &self.target)?;
        let snapshot = access.reader.read(&self.target)?;
        if snapshot.target != self.target {
            return Err(Error::Forbidden);
        }
        if snapshot.business_version != self.business_version {
            return Err(Error::Conflict);
        }
        let assessment = crate::evidence::assess(&snapshot, access.now, access.policy)?;
        if assessment
            .evidence
            .iter()
            .map(|e| &e.reference)
            .ne(self.evidence.iter())
        {
            return Err(Error::Conflict);
        }
        if assessment.flags.iter().any(|flag| {
            matches!(
                flag,
                Flag::Missing
                    | Flag::Unknown
                    | Flag::TimeUnknown
                    | Flag::Stale
                    | Flag::LowCoverage
                    | Flag::Contradictory
            )
        }) {
            return Err(Error::EvidenceInsufficient);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Outcome {
    Preview(Preview),
    ManualTakeover(ProviderFailure),
}

pub struct PreviewRequest {
    pub target: Target,
    pub expected_business_version: u64,
    pub ttl_seconds: u64,
    pub enabled: bool,
    pub budget: Budget,
}

pub async fn preview<R: EvidenceRead, A: CommandAuthorizer>(
    access: &Access<'_, R, A>,
    request: PreviewRequest,
    provider: &impl Provider,
) -> Result<Outcome, Error> {
    if !request.enabled {
        return Ok(Outcome::ManualTakeover(ProviderFailure::Disabled));
    }
    if !(1..=10).contains(&request.ttl_seconds)
        || request.budget.timeout.is_zero()
        || request.budget.timeout > Duration::from_secs(30)
        || request.budget.max_tokens == 0
        || request.budget.max_tokens > 4096
        || !(2..=16_384).contains(&request.budget.max_output_bytes)
    {
        return Err(Error::Invalid);
    }
    if matches!(access.actor, Actor::Agent(AssistantRole::CatalogTags)) {
        return Err(Error::Forbidden);
    }
    access.require(Permission::ExplainOperations, &request.target)?;
    let snapshot = access.reader.read(&request.target)?;
    if snapshot.target != request.target {
        return Err(Error::Forbidden);
    }
    if snapshot.business_version != request.expected_business_version {
        return Err(Error::Conflict);
    }
    let assessment = crate::evidence::assess(&snapshot, access.now, access.policy)?;
    let permission = Action::ReviewRouting.permission();
    access.require(permission, &request.target)?;
    let input = ProviderInput {
        target: request.target.clone(),
        business_version: snapshot.business_version,
        assessment: assessment.clone(),
        max_tokens: request.budget.max_tokens,
    };
    let bytes = match tokio::time::timeout(request.budget.timeout, provider.propose(input)).await {
        Err(_) => return Ok(Outcome::ManualTakeover(ProviderFailure::TimedOut)),
        Ok(Err(failure)) => return Ok(Outcome::ManualTakeover(failure)),
        Ok(Ok(bytes)) if bytes.len() > request.budget.max_output_bytes => {
            return Ok(Outcome::ManualTakeover(ProviderFailure::BudgetExceeded));
        }
        Ok(Ok(bytes)) => bytes,
    };
    let output: ProviderOutput = match serde_json::from_slice::<ProviderOutput>(&bytes) {
        Ok(output)
            if output.used_tokens <= request.budget.max_tokens
                && !output.evidence_indices.is_empty()
                && output.evidence_indices.len() <= snapshot.evidence.len()
                && output
                    .evidence_indices
                    .iter()
                    .all(|i| *i < snapshot.evidence.len()) =>
        {
            output
        }
        Ok(output) if output.used_tokens > request.budget.max_tokens => {
            return Ok(Outcome::ManualTakeover(ProviderFailure::BudgetExceeded));
        }
        _ => return Ok(Outcome::ManualTakeover(ProviderFailure::InvalidOutput)),
    };
    if output
        .evidence_indices
        .iter()
        .enumerate()
        .any(|(i, value)| output.evidence_indices[..i].contains(value))
    {
        return Ok(Outcome::ManualTakeover(ProviderFailure::InvalidOutput));
    }
    if !assessment.evidence.is_empty() && output.evidence_indices.len() != assessment.evidence.len()
    {
        return Ok(Outcome::ManualTakeover(ProviderFailure::InvalidOutput));
    }
    if !assessment.flags.is_empty() {
        return Ok(Outcome::ManualTakeover(ProviderFailure::InvalidOutput));
    }
    let permission = output.action.permission();
    access.require(permission, &request.target)?;
    Ok(Outcome::Preview(Preview {
        target: request.target,
        business_version: snapshot.business_version,
        evidence: assessment
            .evidence
            .iter()
            .map(|e| e.reference.clone())
            .collect(),
        assessment,
        action: output.action,
        expires_at: access
            .now
            .checked_add(request.ttl_seconds)
            .ok_or(Error::Invalid)?,
        required_permission: permission,
    }))
}
