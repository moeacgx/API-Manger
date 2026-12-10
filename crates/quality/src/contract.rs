use serde::{Deserialize, Serialize};

/// 来自受信目录的精确映射；请求别名与标准型号不做模糊归一化。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelBinding {
    pub line_id: String,
    pub group_id: String,
    pub request_model: String,
    pub expected_model: String,
    pub mapping_version: String,
}

impl ModelBinding {
    pub(crate) fn valid(&self) -> bool {
        [
            &self.line_id,
            &self.group_id,
            &self.request_model,
            &self.expected_model,
            &self.mapping_version,
        ]
        .iter()
        .all(|s| !s.is_empty() && s.len() <= 200 && !s.chars().any(char::is_control))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    Availability,
    ModelAuthenticity,
    Veridrop,
    Candy,
    CacheStability,
    HtmlDrawing,
    ImageGeneration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Passed,
    Failed,
    InsufficientEvidence,
    NotConfigured,
    NotApplicable,
    BudgetExhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Measured,
    InvalidConfiguration,
    InvalidBinding,
    AuthorizationDenied,
    CredentialUnavailable,
    TokenRejected,
    Forbidden,
    RateLimited,
    BudgetAfterRateLimit,
    ModelMissing,
    Timeout,
    RequestError,
    UpstreamError,
    UnsupportedProtocol,
    IncompleteResponse,
    ResponseTooLarge,
    CandyIncorrect,
    SamplesInsufficient,
    ObservationTooShort,
    CacheFieldsUnknown,
    CachePolicyFailed,
    BudgetLimit,
    CheckNotConfigured,
    CapabilityAbsent,
    AdapterPending,
    ReferenceMissing,
    ReferenceInvalid,
    ReferenceUnlicensed,
    ExpectedModelUncovered,
    SampleBindingMismatch,
    DetectorUnknown,
    DetectorNotModel,
    RankedCandidatesOnly,
    SyntheticEvidence,
    ArtifactStoreUnavailable,
    ManualReviewRequired,
    InvalidRaster,
    RasterLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceSource {
    AuthorizedTrial,
    ProtocolFixture,
    SiteDeclaration,
    ProductionTraffic,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckSpec {
    pub kind: CheckKind,
    pub version: String,
    pub sample_bank_version: String,
    pub required: bool,
    pub configured: bool,
    pub samples: u32,
    pub minimum_samples: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CachePolicy {
    pub minimum_hits: u32,
    pub maximum_latency_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualityPlan {
    pub key: String,
    pub version: String,
    pub round: u32,
    pub minimum_observation_ms: u64,
    pub checks: Vec<CheckSpec>,
    pub cache_policy: Option<CachePolicy>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SampleEvidence {
    pub sample_id: String,
    /// 单样本开始到获得并发许可的等待时间，不计入渠道请求延迟。
    pub concurrency_wait_ms: u64,
    pub started_at_ms: u64,
    pub ended_at_ms: u64,
    /// 只有成功且可计时的上游响应才有延迟值；失败或超时保持 None。
    pub latency_ms: Option<u64>,
    pub request_attempted: bool,
    pub request_started_at_ms: Option<u64>,
    pub request_ended_at_ms: Option<u64>,
    pub outcome: Outcome,
    pub reason: Reason,
    pub http_status: Option<u16>,
    /// 仅保留摘要，不保留响应文本、上游错误消息或自报模型名称。
    pub response_sha256: Option<String>,
    pub cached_tokens: Option<u64>,
    pub prompt_tokens: Option<u64>,
    pub score: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_performance: Option<OutputPerformance>,
    /// 只有受信存储端口确认保存后才出现；绝不包含 HTML 或图片正文。
    pub artifact: Option<RestrictedArtifactEvidence>,
}

pub const MAX_SAFE_OUTPUT_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputMode {
    TextStream,
    TextFinal,
    ImageStream,
    ImageFinal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputTokenSource {
    CompletionTokens,
    OutputTokens,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutputPerformance {
    pub version: u8,
    pub mode: OutputMode,
    pub output_tokens: Option<u64>,
    pub output_token_source: Option<OutputTokenSource>,
    pub request_duration_ms: Option<u64>,
    pub first_text_ms: Option<u64>,
    pub last_text_ms: Option<u64>,
    pub post_first_output_tokens: Option<u64>,
    pub first_preview_ms: Option<u64>,
    pub final_image_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct SampleStatistics {
    /// 严格三样本本地排名附录，保持证据不足，不包含题目或回答。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<crate::FingerprintEvidence>,
    pub attempted: u32,
    pub successful: u32,
    pub cache_fields_present: u32,
    pub cache_hits: u32,
    pub minimum_latency_ms: Option<u64>,
    pub maximum_latency_ms: Option<u64>,
    pub observation_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct CheckEvidence {
    pub kind: CheckKind,
    pub check_version: String,
    pub sample_bank_version: String,
    pub required: bool,
    pub outcome: Outcome,
    pub reason: Reason,
    pub samples: Vec<SampleEvidence>,
    pub statistics: SampleStatistics,
}

#[derive(Clone, Debug, Serialize)]
pub struct RoundEvidence {
    pub binding: ModelBinding,
    pub source: EvidenceSource,
    pub executor_version: String,
    pub plan_key: String,
    pub plan_version: String,
    pub round: u32,
    pub started_at_ms: u64,
    pub ended_at_ms: u64,
    pub duration_ms: u64,
    pub maximum_duration_ms: u64,
    pub outcome: Outcome,
    pub checks: Vec<CheckEvidence>,
    pub requests_used: u32,
    /// 本片没有资格签发或批准接线；即使所有测项通过也始终为 false。
    pub qualifies_for_intake: bool,
}

/// 作品端口的持久化契约。摘要/受限存储引用独立保存，不接受可执行 HTML 正文。
#[derive(Clone, Debug, Serialize)]
pub struct RestrictedArtifactEvidence {
    pub binding: ModelBinding,
    pub check: CheckKind,
    pub sample_id: String,
    pub sha256: String,
    pub restricted_reference: String,
    pub media_type: String,
    pub rule_version: String,
    pub check_version: String,
    pub sample_bank_version: String,
    pub plan_key: String,
    pub plan_version: String,
    pub round: u32,
    pub source: EvidenceSource,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub review: ArtifactReviewRequirement,
}

use crate::ArtifactReviewRequirement;
