use std::{
    fs,
    path::{Path, PathBuf},
};

use lmfpd::{Analysis, Decision, Detector, LoadOptions, Output};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::{CheckKind, ModelBinding, Outcome, Reason, digest};

/// 运营只读预登记的本地参考目录。license_approved 必须由独立许可审查流程设置。
#[derive(Clone, Debug)]
pub struct ReferenceRegistration {
    pub path: PathBuf,
    pub bank_sha256: String,
    pub detector_sha256: String,
    pub version: String,
    pub license_approved: bool,
}

#[derive(Clone, Debug)]
pub struct RedactedSample {
    pub sample_id: String,
    pub text: Zeroizing<String>,
    pub consented_and_redacted: bool,
    pub binding: ModelBinding,
    pub check: CheckKind,
}

#[derive(Clone, Debug, Serialize)]
pub struct FingerprintEvidence {
    pub binding: ModelBinding,
    pub outcome: Outcome,
    pub reason: Reason,
    pub reference_version: String,
    pub reference_bank_sha256: String,
    pub reference_detector_sha256: String,
    pub decision: Option<String>,
    pub prediction: Option<String>,
    pub mapped_prediction: Option<String>,
    pub covered_models: Vec<String>,
    pub candidates: Vec<FingerprintCandidate>,
    pub used_samples: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct FingerprintCandidate {
    pub model: String,
    pub score: f64,
    pub probability: Option<f64>,
}

pub struct LocalFingerprintDetector {
    registration: ReferenceRegistration,
    bank_sha256: String,
    detector_sha256: String,
    detector: Detector,
}

impl LocalFingerprintDetector {
    pub fn load(registration: ReferenceRegistration) -> Result<Self, Reason> {
        if !registration.license_approved {
            return Err(Reason::ReferenceUnlicensed);
        }
        if !valid_hex(&registration.bank_sha256)
            || !valid_hex(&registration.detector_sha256)
            || registration.version.is_empty()
            || registration.version.len() > 128
        {
            return Err(Reason::InvalidConfiguration);
        }
        let bank = registration.path.join("unified_bank.json");
        let data = registration.path.join("shared_detector.bin");
        let bank_hash = file_hash(&bank).ok_or(Reason::ReferenceMissing)?;
        let data_hash = file_hash(&data).ok_or(Reason::ReferenceMissing)?;
        if bank_hash != registration.bank_sha256 || data_hash != registration.detector_sha256 {
            return Err(Reason::ReferenceInvalid);
        }
        let path = registration.path.to_string_lossy().into_owned();
        // 单一非 URL 源强制本地 read_dir，无缓存刷新或 SDK 网络下载。
        let detector = Detector::load(&LoadOptions {
            sources: vec![path],
            cache: PathBuf::new(),
            ttl: 0.0,
        })
        .map_err(|_| Reason::ReferenceInvalid)?;
        Ok(Self {
            registration,
            bank_sha256: bank_hash,
            detector_sha256: data_hash,
            detector,
        })
    }

    /// 只消费先前已采集、同一线路/糖果题库版本绑定且脱敏的文本；从不发起模型请求。
    pub fn analyze(
        &self,
        binding: &ModelBinding,
        expected_models: &[String],
        expected_bank_version: &str,
        samples: &[RedactedSample],
    ) -> FingerprintEvidence {
        let base = |outcome, reason| FingerprintEvidence {
            binding: binding.clone(),
            outcome,
            reason,
            reference_version: self.registration.version.clone(),
            reference_bank_sha256: self.bank_sha256.clone(),
            reference_detector_sha256: self.detector_sha256.clone(),
            decision: None,
            prediction: None,
            mapped_prediction: None,
            covered_models: Vec::new(),
            candidates: Vec::new(),
            used_samples: 0,
        };
        if expected_bank_version != self.registration.version {
            return base(Outcome::InsufficientEvidence, Reason::ReferenceInvalid);
        }
        if !expected_models
            .iter()
            .any(|model| model == &binding.expected_model)
        {
            return base(
                Outcome::InsufficientEvidence,
                Reason::ExpectedModelUncovered,
            );
        }
        let samples: Vec<_> = samples
            .iter()
            .filter(|sample| {
                sample.consented_and_redacted
                    && &sample.binding == binding
                    && sample.check == CheckKind::Candy
                    && !sample.text.trim().is_empty()
            })
            .collect();
        if samples.len() < 3 {
            return base(Outcome::InsufficientEvidence, Reason::SamplesInsufficient);
        }
        let outputs: Vec<_> = samples
            .iter()
            .take(3)
            .map(|sample| Output {
                text: sample.text.to_string(),
                expected_count: 300,
            })
            .collect();
        let analysis = match self.detector.analyze(&outputs, true) {
            Ok(analysis) => analysis,
            Err(_) => return base(Outcome::InsufficientEvidence, Reason::DetectorUnknown),
        };
        fingerprint_result(
            base(Outcome::InsufficientEvidence, Reason::RankedCandidatesOnly),
            analysis,
            samples.len(),
            binding,
            expected_models,
        )
    }
}

fn fingerprint_result(
    mut evidence: FingerprintEvidence,
    analysis: Analysis,
    used_samples: usize,
    binding: &ModelBinding,
    expected_models: &[String],
) -> FingerprintEvidence {
    evidence.used_samples = used_samples;
    evidence.decision = Some(format!("{:?}", analysis.decision).to_ascii_lowercase());
    evidence.prediction = Some(analysis.prediction.clone());
    evidence.candidates = analysis
        .results
        .iter()
        .map(|candidate| FingerprintCandidate {
            model: candidate.model.clone(),
            score: candidate.score,
            probability: candidate.probability,
        })
        .collect();
    evidence.covered_models = expected_models
        .iter()
        .filter(|model| {
            analysis
                .results
                .iter()
                .any(|candidate| &candidate.model == *model)
        })
        .cloned()
        .collect();
    if analysis.decision == Decision::NotModel {
        evidence.reason = Reason::DetectorNotModel;
    } else if !matches!(analysis.decision, Decision::Scored) {
        evidence.reason = Reason::DetectorUnknown;
    } else if evidence.covered_models.is_empty() {
        evidence.reason = Reason::ExpectedModelUncovered;
    } else if analysis.prediction != binding.expected_model {
        evidence.reason = Reason::DetectorUnknown;
    } else {
        // lmfpd 的 decision 和概率本身明示不足以当作身份保证。
        evidence.reason = Reason::RankedCandidatesOnly;
    }
    evidence.outcome = Outcome::InsufficientEvidence;
    evidence.mapped_prediction = evidence
        .covered_models
        .iter()
        .find(|model| *model == &analysis.prediction)
        .cloned();
    evidence
}

fn file_hash(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(digest(&bytes))
}

fn valid_hex(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_data_without_explicit_license_approval_is_rejected() {
        let registration = ReferenceRegistration {
            path: PathBuf::from("not-read"),
            bank_sha256: "0".repeat(64),
            detector_sha256: "0".repeat(64),
            version: "registered-v1".into(),
            license_approved: false,
        };
        assert!(matches!(
            LocalFingerprintDetector::load(registration),
            Err(Reason::ReferenceUnlicensed)
        ));
    }
}
