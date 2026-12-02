use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
pub struct BindingKey {
    pub downstream_instance: String,
    pub target_group: String,
    pub upstream_line_id: String,
    pub model_id: String,
}

/// 仅由内部审批复核流程构造；不提供面向浏览器的反序列化入口。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingRequest {
    pub request_id: String,
    pub approval_ref: String,
    pub approval_version: i64,
    pub rule_version: i64,
    pub plan_version: i64,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
            || self.multiplier.is_empty()
            || self.multiplier.len() > 64
            || self
                .confirmed_tags
                .iter()
                .any(|t| t.is_empty() || t.len() > 64)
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
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BindingResult {
    pub state: BindingState,
    pub binding_id: String,
    pub remote_channel_id: Option<String>,
    pub reason: Option<String>,
    pub simulated: bool,
    pub evidence: Vec<ReadbackEvidence>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadbackEvidence {
    pub page: Option<u32>,
    pub candidate_count: u32,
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
}
