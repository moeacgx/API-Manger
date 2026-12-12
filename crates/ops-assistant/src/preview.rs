//! 可替换提供者只能消费结构化脱敏输入并提出预定义动作，不拥有工具和业务写端口。
use crate::{
    Access, Actor, AssistantRole, CommandAuthorizer, Error, Permission, Target,
    evidence::{Assessment, EvidenceRead, EvidenceRef},
};
use serde::{Deserialize, Serialize};
use std::{
    future::Future,
    time::{Duration, Instant},
};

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
    pub action: Action,
    pub business_version: u64,
    pub assessment: Assessment,
    /// 全量证据数组的规范排序索引；输入中的证据不会被提供方筛选。
    pub eligible_indices: Vec<usize>,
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
    eligible_evidence: Vec<EvidenceRef>,
    assessment: Assessment,
    action: Action,
    expires_at: u64,
    required_permission: Permission,
    #[serde(skip)]
    issued: Instant,
    #[serde(skip)]
    ttl: Duration,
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
        if access.now >= self.expires_at || self.issued.elapsed() >= self.ttl {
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
        let mut assessment = crate::evidence::assess(&snapshot, access.now, access.policy)?;
        assessment
            .evidence
            .sort_by(|a, b| a.reference.cmp(&b.reference));
        if refs(&assessment) != self.evidence {
            return Err(Error::Conflict);
        }
        if eligible(&assessment, self.action, access.now, access.policy) != self.eligible_evidence {
            return Err(Error::EvidenceInsufficient);
        }
        // 保留资格失效的原错误；完整材料包括已展示但不合格的说明证据。
        // flags 随时间重新计算，不是来源内容，不能仅因时间推进判冲突。
        if assessment.evidence != self.assessment.evidence {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Outcome {
    Preview(Box<Preview>),
    ManualTakeover(ProviderFailure),
}

pub struct PreviewRequest {
    pub target: Target,
    pub action: Action,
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
    // 服务端可信秒级基点与单调计时共同覆盖读取及提供者等待。
    let issued = Instant::now();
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
    access.require(request.action.permission(), &request.target)?;
    let snapshot = access.reader.read(&request.target)?;
    if snapshot.target != request.target {
        return Err(Error::Forbidden);
    }
    if snapshot.business_version != request.expected_business_version {
        return Err(Error::Conflict);
    }
    let mut assessment = crate::evidence::assess(&snapshot, access.now, access.policy)?;
    assessment
        .evidence
        .sort_by(|a, b| a.reference.cmp(&b.reference));
    let eligible_evidence = eligible(&assessment, request.action, access.now, access.policy);
    if eligible_evidence.is_empty() {
        return Err(Error::EvidenceInsufficient);
    }
    let eligible_indices = assessment
        .evidence
        .iter()
        .enumerate()
        .filter_map(|(i, item)| eligible_evidence.contains(&item.reference).then_some(i))
        .collect();
    let permission = request.action.permission();
    access.require(permission, &request.target)?;
    let input = ProviderInput {
        target: request.target.clone(),
        action: request.action,
        business_version: snapshot.business_version,
        assessment: assessment.clone(),
        eligible_indices,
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
            if output.action == request.action
                && output.used_tokens <= request.budget.max_tokens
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
    if output.evidence_indices != (0..assessment.evidence.len()).collect::<Vec<_>>() {
        return Ok(Outcome::ManualTakeover(ProviderFailure::InvalidOutput));
    }
    if issued.elapsed() >= Duration::from_secs(request.ttl_seconds) {
        return Ok(Outcome::ManualTakeover(ProviderFailure::TimedOut));
    }
    access.require(Permission::ExplainOperations, &request.target)?;
    access.require(permission, &request.target)?;
    let current = access.reader.read(&request.target)?;
    if current.target != request.target {
        return Err(Error::Forbidden);
    }
    if current.business_version != snapshot.business_version {
        return Err(Error::Conflict);
    }
    let current_now = access
        .now
        .checked_add(issued.elapsed().as_secs())
        .ok_or(Error::Invalid)?;
    let mut current_assessment = crate::evidence::assess(&current, current_now, access.policy)?;
    current_assessment
        .evidence
        .sort_by(|a, b| a.reference.cmp(&b.reference));
    if refs(&current_assessment) != refs(&assessment) {
        return Err(Error::Conflict);
    }
    if eligible(
        &current_assessment,
        request.action,
        current_now,
        access.policy,
    ) != eligible_evidence
    {
        return Err(Error::EvidenceInsufficient);
    }
    // 绑定提供方实际看到的全部规范排序材料，不能仅凭同引用替换内容。
    if current_assessment.evidence != assessment.evidence {
        return Err(Error::Conflict);
    }
    if issued.elapsed() >= Duration::from_secs(request.ttl_seconds) {
        return Ok(Outcome::ManualTakeover(ProviderFailure::TimedOut));
    }
    Ok(Outcome::Preview(Box::new(Preview {
        target: request.target,
        business_version: snapshot.business_version,
        evidence: refs(&assessment),
        eligible_evidence,
        assessment: current_assessment,
        action: request.action,
        expires_at: access
            .now
            .checked_add(request.ttl_seconds)
            .ok_or(Error::Invalid)?,
        required_permission: permission,
        issued,
        ttl: Duration::from_secs(request.ttl_seconds),
    })))
}

fn refs(assessment: &Assessment) -> Vec<EvidenceRef> {
    let mut result: Vec<_> = assessment
        .evidence
        .iter()
        .map(|e| e.reference.clone())
        .collect();
    result.sort();
    result
}

fn eligible(
    assessment: &Assessment,
    action: Action,
    now: u64,
    policy: crate::evidence::Policy,
) -> Vec<EvidenceRef> {
    let mut result: Vec<_> = assessment
        .evidence
        .iter()
        .filter(|item| {
            crate::evidence::qualifies_for_action(item, &assessment.evidence, action, now, policy)
        })
        .map(|item| item.reference.clone())
        .collect();
    result.sort();
    result
}
