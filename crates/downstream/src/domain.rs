use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
pub struct BindingKey {
    pub downstream_instance: String,
    pub target_group: String,
    pub upstream_line_id: String,
    pub model_id: String,
}

/// 仅由内部审批复核流程构造；不提供面向浏览器的反序列化入口。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BindingRequest {
    pub request_id: String,
    pub approval_ref: String,
    pub approval_version: i64,
    pub rule_version: i64,
    pub plan_version: i64,
    pub quote_id: String,
    pub key: BindingKey,
    pub channel_name: String,
    pub model: String,
    pub group: String,
    pub multiplier: String,
    pub confirmed_tags: Vec<String>,
    pub authorized: bool,
    pub passed: bool,
    pub listed: bool,
    pub target_permission: bool,
    pub single_model_single_group: bool,
    pub existing_owner: ExistingOwner,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExistingOwner {
    None,
    ThisBinding,
    OtherBinding,
    Manual,
    Unknown,
}

impl BindingRequest {
    pub fn validate(&self) -> Result<(), BindingError> {
        let fields = [
            &self.request_id,
            &self.approval_ref,
            &self.quote_id,
            &self.key.downstream_instance,
            &self.key.target_group,
            &self.key.upstream_line_id,
            &self.key.model_id,
            &self.channel_name,
            &self.model,
            &self.group,
        ];
        if fields.iter().any(|v| v.trim().is_empty() || v.len() > 256)
            || self.approval_version < 1
            || self.rule_version < 1
            || self.plan_version < 1
            || self.normalized_multiplier().is_err()
            || self.group != self.key.target_group
            || self.confirmed_tags.is_empty()
            || self.confirmed_tags.len() > 32
            || self.confirmed_tags.iter().any(|t| {
                t.is_empty()
                    || t.len() > 64
                    || !t.as_bytes()[0].is_ascii_lowercase()
                    || !t
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            })
            || self
                .confirmed_tags
                .iter()
                .enumerate()
                .any(|(i, tag)| self.confirmed_tags[..i].contains(tag))
        {
            return Err(BindingError::InvalidRequest);
        }
        if !self.passed
            || !self.authorized
            || !self.listed
            || !self.target_permission
            || !self.single_model_single_group
            || !matches!(
                self.existing_owner,
                ExistingOwner::None | ExistingOwner::ThisBinding
            )
        {
            return Err(BindingError::Conflict);
        }
        Ok(())
    }

    pub fn normalized_multiplier(&self) -> Result<String, BindingError> {
        let value = rust_decimal::Decimal::from_str_exact(&self.multiplier)
            .map_err(|_| BindingError::InvalidRequest)?;
        let normalized = value.normalize();
        if normalized <= rust_decimal::Decimal::ZERO || normalized.scale() > 12 {
            return Err(BindingError::InvalidRequest);
        }
        Ok(normalized.to_string())
    }

    /// 不含当前授权真值的不可变写入参数快照，重试时必须逐字段相同。
    pub fn write_snapshot(&self) -> Result<Value, BindingError> {
        Ok(json!({
            "key":self.key,
            "approval_ref":self.approval_ref,
            "approval_version":self.approval_version,
            "rule_version":self.rule_version,
            "plan_version":self.plan_version,
            "quote_id":self.quote_id,
            "channel_name":self.channel_name,
            "model":self.model,
            "group":self.group,
            "multiplier":self.normalized_multiplier()?,
            "confirmed_tags":self.confirmed_tags,
        }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimMode {
    Submit,
    Readback,
    Verify,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationClaim {
    pub binding_id: String,
    pub operation_id: String,
    pub fencing_token: String,
    pub mode: ClaimMode,
    pub remote_channel_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateChange {
    pub state: BindingState,
    pub remote_id: Option<String>,
    pub reason: Option<String>,
    pub evidence: Vec<ReadbackEvidence>,
    pub simulated: bool,
    pub keep_claim: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reservation {
    Claimed(OperationClaim),
    InProgress {
        binding_id: String,
        operation_id: String,
    },
    Existing(BindingResult),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BindingState {
    IntentRecorded,
    Submitting,
    OutcomeUnknown,
    Confirmed,
    Conflict,
    Unchanged,
    RetryableNotSubmitted,
    InProgress,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BindingResult {
    pub state: BindingState,
    pub binding_id: String,
    pub operation_id: Option<String>,
    pub remote_channel_id: Option<String>,
    pub reason: Option<String>,
    pub simulated: bool,
    pub evidence: Vec<ReadbackEvidence>,
}

impl BindingResult {
    pub fn in_progress(binding_id: String, operation_id: String, simulated: bool) -> Self {
        Self {
            state: BindingState::InProgress,
            binding_id,
            operation_id: Some(operation_id),
            remote_channel_id: None,
            reason: Some("operation_in_progress".into()),
            simulated,
            evidence: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadbackEvidence {
    pub page: Option<u32>,
    pub candidate_count: u32,
    pub candidate_ids: Vec<String>,
    pub requested_id: Option<String>,
    pub returned_id: Option<String>,
    pub returned_id_matches: Option<bool>,
    pub exact_check: String,
    pub config_matches: bool,
    pub ownership_matches: bool,
    pub status_enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingError {
    InvalidRequest,
    Conflict,
    Unavailable,
    SecretOrRawData,
    StaleClaim,
    StorageStage(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateKind {
    SameName,
    KnownRemoteId,
    SameModelDifferentLine,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnershipProof {
    LocalBinding(String),
    Unproven,
}
