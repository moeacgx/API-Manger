use std::{
    collections::HashSet,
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

#[derive(Clone)]
pub struct RedactedSample {
    pub sample_id: String,
    pub text: Zeroizing<String>,
    pub consented_and_redacted: bool,
    pub binding: ModelBinding,
    pub check: CheckKind,
}

impl std::fmt::Debug for RedactedSample {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RedactedSample")
            .field("sample_id", &self.sample_id)
            .field("text", &"[REDACTED]")
            .field("consented_and_redacted", &self.consented_and_redacted)
            .field("binding", &self.binding)
            .field("check", &self.check)
            .finish()
    }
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
    pub sample_ids: Vec<String>,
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
            sample_ids: Vec::new(),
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
        let samples = match select_samples(binding, samples) {
            Ok(samples) => samples,
            Err(reason) => return base(Outcome::InsufficientEvidence, reason),
        };
        let outputs: Vec<_> = samples
            .iter()
            .take(3)
            .map(|sample| Output {
                text: sample.text.to_string(),
                expected_count: 300,
            })
            .collect();
        let sample_ids = samples
            .iter()
            .take(outputs.len())
            .map(|sample| sample.sample_id.clone())
            .collect();
        let analysis = match self.detector.analyze(&outputs, true) {
            Ok(analysis) => analysis,
            Err(_) => return base(Outcome::InsufficientEvidence, Reason::DetectorUnknown),
        };
        fingerprint_result(
            base(Outcome::InsufficientEvidence, Reason::RankedCandidatesOnly),
            analysis,
            sample_ids,
            binding,
            expected_models,
        )
    }
}

/// 返回至多三条真正送入分析器的唯一、绑定匹配且脱敏样本。
fn select_samples<'a>(
    binding: &ModelBinding,
    samples: &'a [RedactedSample],
) -> Result<Vec<&'a RedactedSample>, Reason> {
    let mut seen = HashSet::new();
    let selected: Vec<_> = samples
        .iter()
        .filter(|sample| {
            let id = sample.sample_id.trim();
            sample.consented_and_redacted
                && &sample.binding == binding
                && sample.check == CheckKind::Candy
                && !sample.text.trim().is_empty()
                && !id.is_empty()
                && id.len() <= 128
                && id == sample.sample_id
                && !id.chars().any(char::is_control)
                && seen.insert(id.to_owned())
        })
        .take(3)
        .collect();
    if selected.len() < 3 {
        Err(Reason::SamplesInsufficient)
    } else {
        Ok(selected)
    }
}

fn fingerprint_result(
    mut evidence: FingerprintEvidence,
    analysis: Analysis,
    sample_ids: Vec<String>,
    binding: &ModelBinding,
    expected_models: &[String],
) -> FingerprintEvidence {
    evidence.used_samples = sample_ids.len();
    evidence.sample_ids = sample_ids;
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

    #[test]
    fn redacted_sample_debug_does_not_expose_response_text() {
        let sample = RedactedSample {
            sample_id: "sample-1".into(),
            text: Zeroizing::new("private original response body".into()),
            consented_and_redacted: true,
            binding: ModelBinding {
                line_id: "line-1".into(),
                group_id: "group-1".into(),
                request_model: "alias".into(),
                expected_model: "canonical".into(),
                mapping_version: "map-v1".into(),
            },
            check: CheckKind::Candy,
        };
        let debug = format!("{sample:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("private original response body"));
    }

    #[test]
    fn sample_selection_excludes_duplicate_ids_and_wrong_bindings() {
        let binding = ModelBinding {
            line_id: "line-1".into(),
            group_id: "group-1".into(),
            request_model: "alias".into(),
            expected_model: "canonical".into(),
            mapping_version: "map-v1".into(),
        };
        let make = |sample_id: &str, sample_binding: ModelBinding| RedactedSample {
            sample_id: sample_id.into(),
            text: Zeroizing::new("redacted answer".into()),
            consented_and_redacted: true,
            binding: sample_binding,
            check: CheckKind::Candy,
        };
        let wrong_line = ModelBinding {
            line_id: "other-line".into(),
            ..binding.clone()
        };
        let wrong_group = ModelBinding {
            group_id: "other-group".into(),
            ..binding.clone()
        };
        let wrong_request = ModelBinding {
            request_model: "other-alias".into(),
            ..binding.clone()
        };
        let wrong_expected = ModelBinding {
            expected_model: "other-canonical".into(),
            ..binding.clone()
        };
        let wrong_mapping = ModelBinding {
            mapping_version: "map-v2".into(),
            ..binding.clone()
        };
        let mut wrong_check = make("not-candy", binding.clone());
        wrong_check.check = CheckKind::Availability;
        let samples = vec![
            make("", binding.clone()),
            make("  \n", binding.clone()),
            make(&"x".repeat(129), binding.clone()),
            wrong_check,
            make("sample-1", binding.clone()),
            make("sample-1", binding.clone()),
            make("line", wrong_line),
            make("group", wrong_group),
            make("request", wrong_request),
            make("expected", wrong_expected),
            make("mapping", wrong_mapping),
            make("sample-2", binding.clone()),
            make("sample-3", binding.clone()),
            make("sample-4", binding.clone()),
        ];
        let selected = select_samples(&binding, &samples).unwrap();
        // 内测替身只核验输入切片计数，不加载样本库、不调用 lmfpd，也不声称真实验真结论。
        let test_double_analysis_count = selected.len();
        assert_eq!(test_double_analysis_count, 3);
        assert_eq!(
            selected
                .iter()
                .map(|s| s.sample_id.as_str())
                .collect::<Vec<_>>(),
            ["sample-1", "sample-2", "sample-3"]
        );
    }

    #[test]
    fn duplicate_ids_cannot_fill_three_analysis_slots() {
        let binding = ModelBinding {
            line_id: "line-1".into(),
            group_id: "group-1".into(),
            request_model: "alias".into(),
            expected_model: "canonical".into(),
            mapping_version: "map-v1".into(),
        };
        let samples = (0..3)
            .map(|_| RedactedSample {
                sample_id: "same-id".into(),
                text: Zeroizing::new("redacted answer".into()),
                consented_and_redacted: true,
                binding: binding.clone(),
                check: CheckKind::Candy,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            select_samples(&binding, &samples).unwrap_err(),
            Reason::SamplesInsufficient
        );
    }
}
