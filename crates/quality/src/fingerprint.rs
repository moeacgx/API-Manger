//! 固定 SDK 的本地严格三题协议；不使用 SDK 的网络采集或下载入口。
use crate::{executor::now_ms, *};
use lmfpd::{Analysis, Decision, Detector, LoadOptions, Output};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::{Zeroize, Zeroizing};

pub const FINGERPRINT_CHECK_VERSION: &str = "lmfpd-strict-three-59ce13d-v1";
pub const FINGERPRINT_CHALLENGE_VERSION: &str = "lmfpd-challenge-59ce13d-v1";
const MAX_REFERENCE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_REPLY: usize = 4096;

/// 只有独立审阅过样本许可的安装方能提供；开源代码许可证不是样本许可。
pub struct ReferenceRegistration {
    pub path: PathBuf,
    pub bank_sha256: String,
    pub detector_sha256: String,
    pub version: String,
    pub license_approved: bool,
}
pub struct LocalFingerprintDetector {
    registration: ReferenceRegistration,
    models: Vec<String>,
    detector: Detector,
}
impl LocalFingerprintDetector {
    pub fn load(registration: ReferenceRegistration) -> Result<Self, Reason> {
        if !registration.license_approved {
            return Err(Reason::ReferenceUnlicensed);
        }
        if !valid_hex(&registration.bank_sha256)
            || !valid_hex(&registration.detector_sha256)
            || !safe_id(&registration.version)
        {
            return Err(Reason::ReferenceInvalid);
        }
        // 安装目录必须本机绝对路径且不可被非受信进程改写，不接受 URL/UNC/符号链接。
        if !registration.path.is_absolute()
            || registration.path.to_string_lossy().starts_with("\\\\")
            || fs::symlink_metadata(&registration.path)
                .map_err(|_| Reason::ReferenceMissing)?
                .file_type()
                .is_symlink()
        {
            return Err(Reason::ReferenceInvalid);
        }
        let bank_path = registration.path.join("unified_bank.json");
        let detector_path = registration.path.join("shared_detector.bin");
        let bank = read_reference(&bank_path)?;
        let data = read_reference(&detector_path)?;
        if digest(&bank) != registration.bank_sha256
            || digest(&data) != registration.detector_sha256
        {
            return Err(Reason::ReferenceInvalid);
        }
        let value: serde_json::Value =
            serde_json::from_slice(&bank).map_err(|_| Reason::ReferenceInvalid)?;
        if value["built_at"].as_str() != Some(&registration.version) {
            return Err(Reason::ReferenceInvalid);
        }
        let models = value["models"]
            .as_array()
            .filter(|m| !m.is_empty() && m.len() <= 64)
            .ok_or(Reason::ReferenceInvalid)?;
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        for model in models {
            let id = model["id"]
                .as_str()
                .filter(|id| safe_id(id))
                .ok_or(Reason::ReferenceInvalid)?;
            if !seen.insert(id)
                || !model["response_count"]
                    .as_f64()
                    .is_some_and(|n| n.is_finite() && n >= 3.0)
            {
                return Err(Reason::ReferenceInvalid);
            }
            ids.push(id.into());
        }
        // SDK 单一本地目录分支，无 URL fallback、cache刷新或下载。安装器须保证目录不可变。
        let detector = Detector::load(&LoadOptions {
            sources: vec![
                registration
                    .path
                    .to_str()
                    .ok_or(Reason::ReferenceInvalid)?
                    .into(),
            ],
            cache: PathBuf::new(),
            ttl: 0.0,
        })
        .map_err(|_| Reason::ReferenceInvalid)?;
        if detector.built_at() != registration.version
            || digest(&read_reference(&bank_path)?) != registration.bank_sha256
            || digest(&read_reference(&detector_path)?) != registration.detector_sha256
        {
            return Err(Reason::ReferenceInvalid);
        }
        Ok(Self {
            registration,
            models: ids,
            detector,
        })
    }
}
fn read_reference(path: &Path) -> Result<Vec<u8>, Reason> {
    let meta = fs::symlink_metadata(path).map_err(|_| Reason::ReferenceMissing)?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_REFERENCE_BYTES {
        return Err(Reason::ReferenceInvalid);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| Reason::ReferenceMissing)?
        .take(MAX_REFERENCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Reason::ReferenceInvalid)?;
    if bytes.len() > MAX_REFERENCE_BYTES as usize {
        return Err(Reason::ReferenceInvalid);
    }
    Ok(bytes)
}
fn valid_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn safe_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:".contains(&b))
}

/// 来自精确当前登记的保守预算口径；无 Deserialize，不由浏览器设置。
#[derive(Clone, PartialEq, Eq)]
pub struct FingerprintRequestBudget {
    pub token_ceiling: u64,
    pub cost_micros_cny: u64,
    pub billing_version: String,
}
pub struct FingerprintRegistration {
    detector: Arc<LocalFingerprintDetector>,
    binding: ModelBinding,
    plan_key: String,
    plan_version: String,
    round: u32,
    expires_at_ms: u64,
    max_output_tokens: u32,
    budget: FingerprintRequestBudget,
    source: EvidenceSource,
}
impl FingerprintRegistration {
    #[allow(clippy::too_many_arguments)]
    pub fn trusted(
        detector: Arc<LocalFingerprintDetector>,
        binding: ModelBinding,
        plan_key: String,
        plan_version: String,
        round: u32,
        expires_at_ms: u64,
        max_output_tokens: u32,
        budget: FingerprintRequestBudget,
    ) -> Result<Self, Reason> {
        if !binding.valid()
            || !safe_id(&plan_key)
            || !safe_id(&plan_version)
            || round == 0
            || round > 20
            || expires_at_ms <= now_ms()
            || !(1328..=2048).contains(&max_output_tokens)
            || budget.token_ceiling == 0
            || budget.cost_micros_cny == 0
            || !safe_id(&budget.billing_version)
        {
            return Err(Reason::InvalidConfiguration);
        }
        if !detector.models.contains(&binding.expected_model) {
            return Err(Reason::ExpectedModelUncovered);
        }
        Ok(Self {
            detector,
            binding,
            plan_key,
            plan_version,
            round,
            expires_at_ms,
            max_output_tokens,
            budget,
            source: EvidenceSource::AuthorizedTrial,
        })
    }
    #[cfg(test)]
    pub(crate) fn fixture_only(mut self) -> Self {
        self.source = EvidenceSource::ProtocolFixture;
        self
    }
    pub(crate) fn matches(&self, binding: &ModelBinding, plan: &QualityPlan) -> bool {
        &self.binding == binding
            && self.plan_key == plan.key
            && self.plan_version == plan.version
            && self.round == plan.round
    }
    pub(crate) fn preflight(
        &self,
        target: &AuthorizedTarget,
        plan: &QualityPlan,
        spec: &CheckSpec,
        current: Option<FingerprintRequestBudget>,
    ) -> Result<(), Reason> {
        if !self.matches(&target.binding, plan) || target.source != self.source {
            return Err(Reason::SampleBindingMismatch);
        }
        if self.expires_at_ms <= now_ms() {
            return Err(Reason::ReferenceInvalid);
        }
        if spec.kind != CheckKind::ModelAuthenticity
            || spec.version != FINGERPRINT_CHECK_VERSION
            || spec.sample_bank_version != self.detector.registration.version
        {
            return Err(Reason::ReferenceInvalid);
        }
        if spec.samples != 3 || spec.minimum_samples != 3 {
            return Err(Reason::SamplesInsufficient);
        }
        if current.as_ref() != Some(&self.budget) {
            return Err(Reason::CheckNotConfigured);
        }
        Ok(())
    }
    pub(crate) fn start(
        self: &Arc<Self>,
        target: &AuthorizedTarget,
        plan: &QualityPlan,
        spec: &CheckSpec,
        current: Option<FingerprintRequestBudget>,
        remaining: u32,
        response_limit: usize,
    ) -> Result<FingerprintRound, Reason> {
        self.preflight(target, plan, spec, current)?;
        if remaining < 3 || response_limit < 8192 {
            return Err(Reason::BudgetLimit);
        }
        let generated = lmfpd::generate_challenges(3).map_err(|_| Reason::DetectorUnknown)?;
        let mut counts = HashSet::new();
        let mut ids = HashSet::new();
        let mut challenges = Vec::new();
        for mut challenge in generated {
            let prompt = Zeroizing::new(std::mem::take(&mut challenge.prompt));
            if !(292..=332).contains(&challenge.expected_count)
                || !counts.insert(challenge.expected_count)
                || !safe_id(&challenge.id)
                || !ids.insert(challenge.id.clone())
                || prompt.len() > 4096
            {
                return Err(Reason::DetectorUnknown);
            }
            // 完整JSON编码每字节按一个输入token计，包含转义，再加1024协议余量。
            let envelope=serde_json::to_vec(&serde_json::json!({
                "model":self.binding.request_model,"messages":[{"role":"user","content":prompt.as_str()}],
                "temperature":0,"stream":false,"max_tokens":self.max_output_tokens
            })).map_err(|_|Reason::InvalidConfiguration)?;
            let required = envelope.len() as u64 + 1024 + u64::from(self.max_output_tokens);
            if required > self.budget.token_ceiling {
                return Err(Reason::CheckNotConfigured);
            }
            let id = digest(
                &serde_json::to_vec(&(
                    &self.binding,
                    &plan.key,
                    &plan.version,
                    plan.round,
                    FINGERPRINT_CHALLENGE_VERSION,
                    &self.detector.registration.version,
                    &challenge.id,
                ))
                .map_err(|_| Reason::InvalidConfiguration)?,
            );
            challenges.push(FingerprintChallenge {
                id: format!("ModelAuthenticity-{id}"),
                prompt,
                expected_count: challenge.expected_count,
            });
        }
        Ok(FingerprintRound {
            registration: self.clone(),
            challenges,
            outputs: Vec::new(),
            sample_ids: Vec::new(),
        })
    }
    pub(crate) fn configure(&self, binding: &ModelBinding, plan: &mut QualityPlan) {
        if self.matches(binding, plan) {
            for check in &mut plan.checks {
                if check.kind == CheckKind::ModelAuthenticity
                    && !check.configured
                    && check.version == "1"
                    && check.sample_bank_version == "fixed-v1"
                {
                    check.configured = true;
                    check.version = FINGERPRINT_CHECK_VERSION.into();
                    check.sample_bank_version = self.detector.registration.version.clone();
                }
            }
        }
    }
}
pub(crate) struct FingerprintChallenge {
    pub id: String,
    pub prompt: Zeroizing<String>,
    pub expected_count: u64,
}
pub(crate) struct FingerprintRound {
    pub registration: Arc<FingerprintRegistration>,
    pub challenges: Vec<FingerprintChallenge>,
    outputs: Vec<Output>,
    sample_ids: Vec<String>,
}
impl Drop for FingerprintRound {
    fn drop(&mut self) {
        for output in &mut self.outputs {
            output.text.zeroize();
        }
    }
}
impl FingerprintRound {
    pub(crate) fn max_output_tokens(&self) -> u32 {
        self.registration.max_output_tokens
    }
    pub(crate) fn accept(
        &mut self,
        index: usize,
        reply: &str,
        incomplete: bool,
    ) -> Result<(), Reason> {
        let challenge = self
            .challenges
            .get(index)
            .ok_or(Reason::SampleBindingMismatch)?;
        if index != self.outputs.len() || self.sample_ids.contains(&challenge.id) || incomplete {
            return Err(Reason::SamplesInsufficient);
        }
        let numeric = strict_numbers(reply, challenge.expected_count)?;
        self.outputs.push(Output {
            text: numeric,
            expected_count: challenge.expected_count,
        });
        self.sample_ids.push(challenge.id.clone());
        Ok(())
    }
    pub(crate) fn finish(&self) -> Result<FingerprintEvidence, Reason> {
        if self.outputs.len() != 3 || self.sample_ids.len() != 3 {
            return Err(Reason::SamplesInsufficient);
        }
        if self.registration.expires_at_ms <= now_ms() {
            return Err(Reason::ReferenceInvalid);
        }
        let analysis = self
            .registration
            .detector
            .detector
            .analyze(&self.outputs, true)
            .map_err(|_| Reason::DetectorUnknown)?;
        if self.registration.expires_at_ms <= now_ms() {
            return Err(Reason::ReferenceInvalid);
        }
        project(&self.registration, &analysis, &self.sample_ids)
    }
}
fn strict_numbers(reply: &str, count: u64) -> Result<String, Reason> {
    if reply.len() > MAX_REPLY
        || reply.is_empty()
        || reply
            .bytes()
            .any(|b| !b.is_ascii_digit() && !b.is_ascii_whitespace() && b != b',')
    {
        return Err(Reason::SampleBindingMismatch);
    }
    let tokens: Vec<_> = reply
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.len() as u64 != count
        || tokens.iter().any(|s| {
            s.len() > 3
                || s.starts_with('0')
                || !s.parse::<u32>().is_ok_and(|n| (1..=355).contains(&n))
        })
        || lmfpd::parse_numbers(reply).len() as u64 != count
    {
        return Err(Reason::SamplesInsufficient);
    }
    Ok(tokens.join(","))
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FingerprintEvidence {
    pub binding: ModelBinding,
    pub outcome: Outcome,
    pub reason: Reason,
    pub detector_version: String,
    pub challenge_version: String,
    pub reference_version: String,
    pub reference_bank_sha256: String,
    pub reference_detector_sha256: String,
    pub candidates: Vec<FingerprintCandidate>,
    pub used_samples: usize,
    pub sample_ids: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FingerprintCandidate {
    pub model: String,
    pub rank: usize,
    pub score: f64,
    pub probability: Option<f64>,
}
impl FingerprintEvidence {
    pub fn valid_for(&self, binding: &ModelBinding) -> bool {
        &self.binding == binding
            && self.outcome == Outcome::InsufficientEvidence
            && self.reason == Reason::RankedCandidatesOnly
            && self.detector_version == FINGERPRINT_CHECK_VERSION
            && self.challenge_version == FINGERPRINT_CHALLENGE_VERSION
            && safe_id(&self.reference_version)
            && valid_hex(&self.reference_bank_sha256)
            && valid_hex(&self.reference_detector_sha256)
            && self.used_samples == 3
            && self.sample_ids.len() == 3
            && self
                .sample_ids
                .iter()
                .all(|s| s.strip_prefix("ModelAuthenticity-").is_some_and(valid_hex))
            && self.sample_ids.iter().collect::<HashSet<_>>().len() == 3
            && self.candidates.len() == 1
            && self.candidates[0].model == binding.expected_model
            && (1..=64).contains(&self.candidates[0].rank)
            && self.candidates[0].score.is_finite()
            && self.candidates[0]
                .probability
                .is_none_or(|p| p.is_finite() && (0.0..=1.0).contains(&p))
    }
}
fn project(
    reg: &FingerprintRegistration,
    analysis: &Analysis,
    ids: &[String],
) -> Result<FingerprintEvidence, Reason> {
    if analysis.decision != Decision::Scored
        || analysis.used_outputs != 3
        || analysis.diagnostics.len() != 3
        || analysis
            .diagnostics
            .iter()
            .any(|d| !d.accepted || d.raw_out_of_range_count != 0)
    {
        return Err(if analysis.decision == Decision::NotModel {
            Reason::DetectorNotModel
        } else {
            Reason::DetectorUnknown
        });
    }
    let candidate = analysis
        .results
        .iter()
        .find(|c| c.model == reg.binding.expected_model)
        .ok_or(Reason::ExpectedModelUncovered)?;
    // 只投影受审的精确标准型号，绝不透传SDK显示名、错误文本或其它库内自由文本。
    let evidence = FingerprintEvidence {
        binding: reg.binding.clone(),
        outcome: Outcome::InsufficientEvidence,
        reason: Reason::RankedCandidatesOnly,
        detector_version: FINGERPRINT_CHECK_VERSION.into(),
        challenge_version: FINGERPRINT_CHALLENGE_VERSION.into(),
        reference_version: reg.detector.registration.version.clone(),
        reference_bank_sha256: reg.detector.registration.bank_sha256.clone(),
        reference_detector_sha256: reg.detector.registration.detector_sha256.clone(),
        candidates: vec![FingerprintCandidate {
            model: candidate.model.clone(),
            rank: analysis
                .results
                .iter()
                .position(|c| c.model == candidate.model)
                .ok_or(Reason::DetectorUnknown)?
                + 1,
            score: candidate.score,
            probability: candidate.probability,
        }],
        used_samples: 3,
        sample_ids: ids.to_vec(),
    };
    if !evidence.valid_for(&reg.binding) {
        return Err(Reason::DetectorUnknown);
    }
    Ok(evidence)
}
#[cfg(test)]
pub(crate) mod tests;
