use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);
/// 完全构造的微型参考格式，只证明SDK算法可调用，不代表合法真实模型样本。
pub(crate) struct Fixture {
    path: PathBuf,
    workspace_path: PathBuf,
    workspace: ReferenceWorkspace,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            fs::read_dir(&self.workspace_path).unwrap().count(),
            0,
            "temporary SDK snapshots must be removed"
        );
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
        let workspace_path = path.join("private-workspace");
        fs::create_dir(&workspace_path).unwrap();
        let workspace = ReferenceWorkspace::for_test(workspace_path.clone());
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
        Self {
            path,
            workspace_path,
            workspace,
        }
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
        Arc::new(LocalFingerprintDetector::load(self.reference(), &self.workspace).unwrap())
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

#[test]
fn trusted_registration_commitment_and_plan_binding_cover_all_authority_fields() {
    let fixture = Fixture::new();
    let base = registration(&fixture);
    assert!(base.matches_registered_plan(&binding(), "plan", 1, 1));
    assert!(!base.matches_registered_plan(&binding(), "plan", 2, 1));
    assert!(!base.matches_registered_plan(&binding(), "plan", 1, 2));
    let mut other_line = binding();
    other_line.line_id.push_str("-other");
    assert!(!base.matches_registered_plan(&other_line, "plan", 1, 1));
    assert_eq!(base.plan_version_number(), Some(1));
    assert!(base.within_approval_expiry(base.expires_at_ms() + 1));
    assert!(!base.within_approval_expiry(base.expires_at_ms() - 1));
    assert!(base.matches_request_budget(&budget()));
    let mut changed_budget = budget();
    changed_budget.cost_micros_cny += 1;
    assert!(!base.matches_request_budget(&changed_budget));

    let expected = base.authority_digest();
    let mut variants = Vec::new();
    for field in 0..17 {
        let mut changed = registration(&fixture);
        match field {
            0 => changed.binding.line_id.push('x'),
            1 => changed.binding.group_id.push('x'),
            2 => changed.binding.request_model.push('x'),
            3 => changed.binding.expected_model.push('x'),
            4 => changed.binding.mapping_version.push('x'),
            5 => changed.plan_key.push('x'),
            6 => changed.plan_version.push('0'),
            7 => changed.round += 1,
            8 => changed.expires_at_ms += 1,
            9 => changed.max_output_tokens -= 1,
            10 => changed.budget.token_ceiling += 1,
            11 => changed.budget.cost_micros_cny += 1,
            12 => changed.budget.billing_version.push('x'),
            13 => {
                let detector = Arc::get_mut(&mut changed.detector).unwrap();
                detector.registration.version.push('x');
            }
            14 => {
                let detector = Arc::get_mut(&mut changed.detector).unwrap();
                detector.registration.bank_sha256 = "0".repeat(64);
            }
            15 => {
                let detector = Arc::get_mut(&mut changed.detector).unwrap();
                detector.registration.detector_sha256 = "0".repeat(64);
            }
            _ => {
                let detector = Arc::get_mut(&mut changed.detector).unwrap();
                detector.registration.license_approved = false;
            }
        }
        variants.push(changed.authority_digest());
    }
    assert!(variants.iter().all(|digest| digest != &expected));

    let mut path_only = registration(&fixture);
    path_only.expires_at_ms = base.expires_at_ms;
    Arc::get_mut(&mut path_only.detector)
        .unwrap()
        .registration
        .path = PathBuf::from("ignored-private-reference-path");
    assert_eq!(path_only.authority_digest(), expected);

    let noncanonical = FingerprintRegistration::trusted(
        fixture.detector(),
        binding(),
        "plan".into(),
        "01".into(),
        1,
        now_ms() + 60_000,
        2048,
        budget(),
    )
    .unwrap();
    assert_eq!(noncanonical.plan_version_number(), None);
    assert!(!noncanonical.matches_registered_plan(&binding(), "plan", 1, 1));
    assert!(
        !registration(&fixture)
            .expire_for_test()
            .within_approval_expiry(now_ms() + 60_000)
    );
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
        LocalFingerprintDetector::load(r, &f.workspace),
        Err(Reason::ReferenceUnlicensed)
    ));
    let mut r = f.reference();
    r.bank_sha256 = "a".repeat(64);
    assert!(LocalFingerprintDetector::load(r, &f.workspace).is_err());
    let mut r = f.reference();
    r.version = "wrong-v".into();
    assert!(LocalFingerprintDetector::load(r, &f.workspace).is_err());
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

#[test]
fn sdk_load_uses_the_verified_byte_snapshot_after_registered_paths_are_replaced() {
    let fixture = Fixture::new();
    let registration = fixture.reference();
    let workspace = &fixture.workspace;
    let bank_path = registration.path.join("unified_bank.json");
    let detector_path = registration.path.join("shared_detector.bin");
    let good_bank = fs::read(&bank_path).unwrap();
    let good_detector = fs::read(&detector_path).unwrap();
    let loaded = LocalFingerprintDetector::load_with(
        registration,
        workspace,
        |workspace, bank, detector| {
            // 证明验证已结束后原始登记路径可以消失/变坏；SDK拿到的仍是传入的确切快照。
            fs::remove_file(&bank_path).unwrap();
            fs::remove_file(&detector_path).unwrap();
            fs::write(&bank_path, b"replacement bank").unwrap();
            fs::write(&detector_path, b"replacement detector").unwrap();
            assert_eq!(bank, good_bank);
            assert_eq!(detector, good_detector);
            workspace.load_snapshot(bank, detector)
        },
    )
    .unwrap();
    assert_eq!(loaded.models, ["canonical"]);
    assert_eq!(fs::read(&bank_path).unwrap(), b"replacement bank");
}
#[test]
fn verified_snapshot_failure_is_closed_and_reclaims_the_private_child() {
    let fixture = Fixture::new();
    let registration = fixture.reference();
    let bank_path = registration.path.join("unified_bank.json");
    let data_path = registration.path.join("shared_detector.bin");
    let result = LocalFingerprintDetector::load_with(
        registration,
        &fixture.workspace,
        |workspace, bank, _data| {
            fs::remove_file(&bank_path).unwrap();
            fs::remove_file(&data_path).unwrap();
            workspace.load_snapshot(bank, b"broken decoder input")
        },
    );
    assert!(result.is_err());
    assert_eq!(fs::read_dir(&fixture.workspace_path).unwrap().count(), 0);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_product_workspace_rejects_shared_permissions_and_symlinks() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    fs::set_permissions(&fixture.workspace_path, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        ReferenceWorkspace::open_private(&fixture.workspace_path),
        Err(Reason::ReferenceInvalid)
    ));
    fs::set_permissions(&fixture.workspace_path, fs::Permissions::from_mode(0o700)).unwrap();
    let link = fixture.path.join("workspace-link");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&fixture.workspace_path, &link).unwrap();
    }
    assert!(ReferenceWorkspace::open_private(&link).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn opened_reference_files_are_verified_and_sdk_uses_the_same_handles_after_path_replacement() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    fs::set_permissions(
        &fixture.path.join("unified_bank.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::set_permissions(
        &fixture.path.join("shared_detector.bin"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let registration = fixture.reference();
    let bank_path = fixture.path.join("unified_bank.json");
    let detector_path = fixture.path.join("shared_detector.bin");
    let bank_file = fs::File::open(&bank_path).unwrap();
    let detector_file = fs::File::open(&detector_path).unwrap();
    fs::rename(&bank_path, fixture.path.join("original-bank")).unwrap();
    fs::rename(&detector_path, fixture.path.join("original-detector")).unwrap();
    fs::write(&bank_path, b"replacement bank that must never be reopened").unwrap();
    fs::write(&detector_path, b"replacement detector").unwrap();

    let detector = LocalFingerprintDetector::load_from_opened_files(
        registration,
        &fixture.workspace,
        bank_file,
        detector_file,
    )
    .unwrap();
    assert_eq!(detector.detector.built_at(), "fixture-v1");
    assert_eq!(fs::read_dir(&fixture.workspace_path).unwrap().count(), 0);

    let invalid = ReferenceRegistration {
        path: fixture.path.clone(),
        bank_sha256: "0".repeat(64),
        detector_sha256: "0".repeat(64),
        version: "fixture-v1".into(),
        license_approved: true,
    };
    assert!(
        LocalFingerprintDetector::load_from_opened_files(
            invalid,
            &fixture.workspace,
            fs::File::open(fixture.path.join("original-bank")).unwrap(),
            fs::File::open(fixture.path.join("original-detector")).unwrap(),
        )
        .is_err()
    );
    fs::set_permissions(&fixture.workspace_path, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        ReferenceWorkspace::from_opened_private(fs::File::open(&fixture.workspace_path).unwrap())
            .is_err()
    );
    fs::set_permissions(&fixture.workspace_path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn snapshot_cleanup_failure_discards_detector_cleans_known_files_and_preserves_unknown() {
    let fixture = Fixture::new();
    let bank = fs::read(fixture.path.join("unified_bank.json")).unwrap();
    let detector = fs::read(fixture.path.join("shared_detector.bin")).unwrap();
    let mut sdk_succeeded = false;
    let result = fixture.workspace.load_snapshot_with(
        &bank,
        &detector,
        |path| {
            let source = path.to_str().ok_or(Reason::ReferenceInvalid)?.to_owned();
            let loaded = Detector::load(&LoadOptions {
                sources: vec![source],
                cache: PathBuf::new(),
                ttl: 0.0,
            })
            .map_err(|_| Reason::ReferenceInvalid)?;
            sdk_succeeded = true;
            Ok(loaded)
        },
        |guard| {
            // 模拟同一私有子目录出现意外内容：已知文件必须尝试清理，不能删未知标记。
            fs::write(guard.dir.join("unknown-marker"), b"test-owned marker")
                .map_err(|_| Reason::ReferenceInvalid)?;
            guard.cleanup_checked()
        },
    );
    assert!(sdk_succeeded, "复现旧Drop忽略失败时SDK本可返回检测器的场景");
    assert!(
        matches!(result, Err(Reason::ReferenceInvalid)),
        "清理未确认必须丢弃Detector"
    );
    let snapshot = fs::read_dir(&fixture.workspace_path)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(!snapshot.join("unified_bank.json").exists());
    assert!(!snapshot.join("shared_detector.bin").exists());
    assert_eq!(
        fs::read(snapshot.join("unknown-marker")).unwrap(),
        b"test-owned marker"
    );
    // 测试只清理自己创建的标记及本次独占目录。
    fs::remove_file(snapshot.join("unknown-marker")).unwrap();
    fs::remove_dir(snapshot).unwrap();
}
