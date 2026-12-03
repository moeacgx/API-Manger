use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);
/// 完全构造的微型参考格式，只证明SDK算法可调用，不代表合法真实模型样本。
pub(crate) struct Fixture {
    path: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}
impl Fixture {
    pub(crate) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "quality-synthetic-reference-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir(&path).unwrap();
        let bank = json!({"built_at":"synthetic-v1","models":[{"id":"canonical","display_name":"synthetic only","family":"synthetic","family_name":"synthetic","response_count":3}]});
        let zero = |n| vec![0.0; n];
        let ones = |n| vec![1.0; n];
        let params = |n| json!({"mean":zero(n),"scale":ones(n)});
        let feature = |n| json!({"feature_mean":zero(n),"feature_scale":ones(n),"nuisance_basis":[],"centroids":[zero(n)]});
        let mut ordered = feature(74);
        ordered["environment_centroids"] = json!([[zero(74)]]);
        let header = json!({"schema":"shared-detector-v2","bank_built_at":"synthetic-v1","model_ids":["canonical"],"response_counts":[3],"base_sha256":"0".repeat(64),
            "ranker":{"head_params":[params(355),params(74)],"full_params":[params(355),params(74)],"lda_weights":[zero(429)],"lda_bias":[0.0],"references":[[zero(429)]],
                "bank":{"hellinger":feature(355),"ordered_blocks":ordered},"blend":{"frequency":1.0,"positional":0.0},
                "positional":{"params":[params(355),params(74),params(102),params(220)],"weights":[zero(751)],"bias":[0.0]}}});
        let header = serde_json::to_vec(&header).unwrap();
        let mut data = (header.len() as u32).to_le_bytes().to_vec();
        data.extend(header);
        while !data.len().is_multiple_of(4) {
            data.push(0);
        }
        fs::write(
            path.join("unified_bank.json"),
            serde_json::to_vec(&bank).unwrap(),
        )
        .unwrap();
        fs::write(path.join("shared_detector.bin"), data).unwrap();
        Self { path }
    }
    fn reference(&self) -> ReferenceRegistration {
        ReferenceRegistration {
            path: self.path.clone(),
            bank_sha256: digest(&fs::read(self.path.join("unified_bank.json")).unwrap()),
            detector_sha256: digest(&fs::read(self.path.join("shared_detector.bin")).unwrap()),
            version: "synthetic-v1".into(),
            license_approved: true,
        }
    }
    pub(crate) fn detector(&self) -> Arc<LocalFingerprintDetector> {
        Arc::new(LocalFingerprintDetector::load(self.reference()).unwrap())
    }
}
pub(crate) fn binding() -> ModelBinding {
    ModelBinding {
        line_id: "line".into(),
        group_id: "group".into(),
        request_model: "alias".into(),
        expected_model: "canonical".into(),
        mapping_version: "v1".into(),
    }
}
pub(crate) fn budget() -> FingerprintRequestBudget {
    FingerprintRequestBudget {
        token_ceiling: 8192,
        cost_micros_cny: 1,
        billing_version: "v1".into(),
    }
}
pub(crate) fn registration(f: &Fixture) -> FingerprintRegistration {
    FingerprintRegistration::trusted(
        f.detector(),
        binding(),
        "plan".into(),
        "1".into(),
        1,
        now_ms() + 60_000,
        2048,
        budget(),
    )
    .unwrap()
}
pub(crate) fn plan() -> QualityPlan {
    QualityPlan {
        key: "plan".into(),
        version: "1".into(),
        round: 1,
        minimum_observation_ms: 0,
        cache_policy: None,
        checks: vec![CheckSpec {
            kind: CheckKind::ModelAuthenticity,
            version: FINGERPRINT_CHECK_VERSION.into(),
            sample_bank_version: "synthetic-v1".into(),
            required: true,
            configured: true,
            samples: 3,
            minimum_samples: 3,
        }],
    }
}
fn target() -> AuthorizedTarget {
    AuthorizedTarget::registered_https(
        binding(),
        "https://approved.invalid/v1",
        "synthetic-only".into(),
        Capabilities {
            text: true,
            html_drawing: false,
            image_generation: false,
        },
    )
    .unwrap()
}
pub(crate) fn numbers(count: usize) -> String {
    (0..count)
        .map(|i| if i % 2 == 0 { "17" } else { "311" })
        .collect::<Vec<_>>()
        .join(",")
}
#[test]
fn sdk_generated_challenges_are_distinct_bound_and_strict_three_real_counts() {
    let f = Fixture::new();
    let reg = Arc::new(registration(&f));
    let p = plan();
    let mut round = reg
        .start(&target(), &p, &p.checks[0], Some(budget()), 3, 8192)
        .unwrap();
    assert_eq!(round.challenges.len(), 3);
    let counts: HashSet<_> = round.challenges.iter().map(|c| c.expected_count).collect();
    assert_eq!(counts.len(), 3);
    assert_eq!(
        round
            .challenges
            .iter()
            .map(|c| &c.id)
            .collect::<HashSet<_>>()
            .len(),
        3
    );
    assert!(round.finish().is_err());
    for i in 0..3 {
        round
            .accept(
                i,
                &numbers(round.challenges[i].expected_count as usize),
                false,
            )
            .unwrap();
    }
    let result = round.finish().unwrap();
    assert_eq!(result.reason, Reason::RankedCandidatesOnly);
    assert_eq!(result.outcome, Outcome::InsufficientEvidence);
    assert_eq!(result.used_samples, 3);
    assert_eq!(result.candidates.len(), 1);
    assert!(result.valid_for(&binding()));
    assert!(!serde_json::to_string(&result).unwrap().contains("17,311"));
}
#[test]
fn candy_short_truncated_text_and_duplicate_slots_are_not_fingerprint_inputs() {
    let f = Fixture::new();
    let reg = Arc::new(registration(&f));
    let p = plan();
    for bad in ["27", "secret-key-text", "17,0,311", "17,-1,311"] {
        assert!(strict_numbers(bad, 300).is_err());
    }
    assert!(strict_numbers(&numbers(299), 300).is_err());
    assert!(strict_numbers(&numbers(301), 300).is_err());
    let mut round = reg
        .start(&target(), &p, &p.checks[0], Some(budget()), 3, 8192)
        .unwrap();
    let value = numbers(round.challenges[0].expected_count as usize);
    assert!(round.accept(0, &value, true).is_err());
    round.accept(0, &value, false).unwrap();
    assert!(round.accept(0, &value, false).is_err());
    assert!(round.finish().is_err());
}
#[test]
fn reference_permission_digest_version_binding_and_budget_fail_closed() {
    let f = Fixture::new();
    let mut r = f.reference();
    r.license_approved = false;
    assert!(matches!(
        LocalFingerprintDetector::load(r),
        Err(Reason::ReferenceUnlicensed)
    ));
    let mut r = f.reference();
    r.bank_sha256 = "a".repeat(64);
    assert!(LocalFingerprintDetector::load(r).is_err());
    let mut r = f.reference();
    r.version = "wrong-v".into();
    assert!(LocalFingerprintDetector::load(r).is_err());
    let reg = Arc::new(registration(&f));
    let p = plan();
    let mut wrong = target();
    wrong.binding.line_id = "different".into();
    assert!(matches!(
        reg.start(&wrong, &p, &p.checks[0], Some(budget()), 3, 8192),
        Err(Reason::SampleBindingMismatch)
    ));
    assert!(
        reg.start(&target(), &p, &p.checks[0], None, 3, 8192)
            .is_err()
    );
    assert!(
        reg.start(&target(), &p, &p.checks[0], Some(budget()), 2, 8192)
            .is_err()
    );
    let mut small = registration(&f);
    small.budget.token_ceiling = 100;
    let small = Arc::new(small);
    assert!(
        small
            .start(
                &target(),
                &p,
                &p.checks[0],
                Some(small.budget.clone()),
                3,
                8192
            )
            .is_err()
    );
    let mut wrong = p.clone();
    wrong.checks[0].kind = CheckKind::Candy;
    assert!(
        reg.start(&target(), &wrong, &wrong.checks[0], Some(budget()), 3, 8192)
            .is_err()
    );
    let mut expired = registration(&f);
    expired.expires_at_ms = 0;
    assert!(
        Arc::new(expired)
            .start(&target(), &p, &p.checks[0], Some(budget()), 3, 8192)
            .is_err()
    );
}
