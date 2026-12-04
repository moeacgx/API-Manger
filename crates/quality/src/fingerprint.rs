//! 固定 SDK 的本地严格三题协议；不使用 SDK 的网络采集或下载入口。
use crate::{executor::now_ms, *};
#[cfg(any(target_os = "linux", test))]
use lmfpd::LoadOptions;
use lmfpd::{Analysis, Decision, Detector, Output};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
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

/// 由受信安装器持有的专属私有工作目录句柄；绝不从环境变量或共享 temp 自动选择。
pub struct ReferenceWorkspace {
    #[cfg(target_os = "linux")]
    root: std::fs::File,
    #[cfg(all(test, not(target_os = "linux")))]
    test_path: PathBuf,
}
pub struct LocalFingerprintDetector {
    registration: ReferenceRegistration,
    models: Vec<String>,
    detector: Detector,
}
impl LocalFingerprintDetector {
    pub fn load(
        registration: ReferenceRegistration,
        workspace: &ReferenceWorkspace,
    ) -> Result<Self, Reason> {
        Self::load_with(registration, workspace, |workspace, bank, data| {
            workspace.load_snapshot(bank, data)
        })
    }

    /// Worker 仅将运行时受保护文件层已打开的包外普通文件句柄交给此入口。
    /// 不按 ReferenceRegistration.path 重开；两份摘要仍以实际读取的缓冲区核对。
    #[cfg(target_os = "linux")]
    pub fn load_from_opened_files(
        registration: ReferenceRegistration,
        workspace: &ReferenceWorkspace,
        bank_file: std::fs::File,
        detector_file: std::fs::File,
    ) -> Result<Self, Reason> {
        if !registration.license_approved {
            return Err(Reason::ReferenceUnlicensed);
        }
        let bank = read_opened_reference(bank_file)?;
        let detector = read_opened_reference(detector_file)?;
        Self::load_buffers(registration, workspace, bank, detector)
    }
    fn load_with<F>(
        registration: ReferenceRegistration,
        workspace: &ReferenceWorkspace,
        load: F,
    ) -> Result<Self, Reason>
    where
        F: FnOnce(&ReferenceWorkspace, &[u8], &[u8]) -> Result<Detector, Reason>,
    {
        if !registration.path.is_absolute()
            || registration.path.to_string_lossy().starts_with("\\\\")
            || fs::symlink_metadata(&registration.path)
                .map_err(|_| Reason::ReferenceMissing)?
                .file_type()
                .is_symlink()
        {
            return Err(Reason::ReferenceInvalid);
        }
        let bank = read_reference(&registration.path.join("unified_bank.json"))?;
        let data = read_reference(&registration.path.join("shared_detector.bin"))?;
        Self::load_buffers_with(registration, workspace, bank, data, load)
    }

    #[cfg(target_os = "linux")]
    fn load_buffers(
        registration: ReferenceRegistration,
        workspace: &ReferenceWorkspace,
        bank: Vec<u8>,
        data: Vec<u8>,
    ) -> Result<Self, Reason> {
        Self::load_buffers_with(
            registration,
            workspace,
            bank,
            data,
            |workspace, bank, data| workspace.load_snapshot(bank, data),
        )
    }

    fn load_buffers_with<F>(
        registration: ReferenceRegistration,
        workspace: &ReferenceWorkspace,
        bank: Vec<u8>,
        data: Vec<u8>,
        load: F,
    ) -> Result<Self, Reason>
    where
        F: FnOnce(&ReferenceWorkspace, &[u8], &[u8]) -> Result<Detector, Reason>,
    {
        if !registration.license_approved {
            return Err(Reason::ReferenceUnlicensed);
        }
        if !valid_hex(&registration.bank_sha256)
            || !valid_hex(&registration.detector_sha256)
            || !safe_id(&registration.version)
        {
            return Err(Reason::ReferenceInvalid);
        }
        if !registration.path.is_absolute()
            || registration.path.to_string_lossy().starts_with("\\\\")
        {
            return Err(Reason::ReferenceInvalid);
        }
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
        // SDK只接收由刚才摘要验证的同一缓冲区写成的私有快照，不再重新打开登记输入路径。
        let detector = load(workspace, &bank, &data)?;
        if detector.built_at() != registration.version {
            return Err(Reason::ReferenceInvalid);
        }
        Ok(Self {
            registration,
            models: ids,
            detector,
        })
    }
}
impl ReferenceWorkspace {
    /// 安装方显式选定并预建专属目录；目录必须为当前用户私有且不是软链接。
    /// Linux以打开的目录fd锚定后续子目录，忽略句柄取得后的路径替换。
    pub fn open_private(path: impl AsRef<Path>) -> Result<Self, Reason> {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            let path = path.as_ref();
            if !path.is_absolute() {
                return Err(Reason::ReferenceInvalid);
            }
            let before = fs::symlink_metadata(path).map_err(|_| Reason::ReferenceMissing)?;
            if !before.is_dir() || before.file_type().is_symlink() {
                return Err(Reason::ReferenceInvalid);
            }
            let root = fs::File::open(path).map_err(|_| Reason::ReferenceInvalid)?;
            let opened = root.metadata().map_err(|_| Reason::ReferenceInvalid)?;
            if before.dev() != opened.dev()
                || before.ino() != opened.ino()
                || opened.mode() & 0o777 != 0o700
                || opened.uid() != linux_effective_uid()?
            {
                return Err(Reason::ReferenceInvalid);
            }
            // 以打开后的目录fd为后续唯一锚点；必须可在该权限下创建私有子目录。
            static PROBE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let probe = PathBuf::from(format!(
                "/proc/self/fd/{}",
                std::os::fd::AsRawFd::as_raw_fd(&root)
            ))
            .join(format!(
                "probe-{}-{}",
                std::process::id(),
                PROBE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::create_dir(&probe).map_err(|_| Reason::ReferenceInvalid)?;
            if fs::remove_dir(&probe).is_err() {
                let _ = fs::remove_dir(&probe);
                return Err(Reason::ReferenceInvalid);
            }
            return Ok(Self { root });
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = path;
            Err(Reason::CheckNotConfigured)
        }
    }
    /// 接管已由受保护路径层验证的 0700 目录句柄；不重新打开原始路径。
    #[cfg(target_os = "linux")]
    pub fn from_opened_private(root: std::fs::File) -> Result<Self, Reason> {
        use std::os::unix::fs::MetadataExt;
        let metadata = root.metadata().map_err(|_| Reason::ReferenceInvalid)?;
        if !metadata.is_dir()
            || metadata.uid() != linux_effective_uid()?
            || metadata.mode() & 0o7777 != 0o700
        {
            return Err(Reason::ReferenceInvalid);
        }
        static PROBE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let probe = PathBuf::from(format!(
            "/proc/self/fd/{}",
            std::os::fd::AsRawFd::as_raw_fd(&root)
        ))
        .join(format!(
            "probe-{}-{}",
            std::process::id(),
            PROBE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&probe).map_err(|_| Reason::ReferenceInvalid)?;
        if fs::remove_dir(&probe).is_err() {
            let _ = fs::remove_dir(&probe);
            return Err(Reason::ReferenceInvalid);
        }
        Ok(Self { root })
    }
    #[cfg(test)]
    pub(crate) fn for_test(path: PathBuf) -> Self {
        #[cfg(target_os = "linux")]
        {
            Self {
                root: fs::File::open(path).expect("fixture private workspace"),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self { test_path: path }
        }
    }
    fn load_snapshot(&self, bank: &[u8], detector: &[u8]) -> Result<Detector, Reason> {
        #[cfg(any(target_os = "linux", test))]
        {
            self.load_snapshot_with(
                bank,
                detector,
                |path| {
                    let source = path.to_str().ok_or(Reason::ReferenceInvalid)?.to_owned();
                    Detector::load(&LoadOptions {
                        sources: vec![source],
                        cache: PathBuf::new(),
                        ttl: 0.0,
                    })
                    .map_err(|_| Reason::ReferenceInvalid)
                },
                SnapshotGuard::cleanup_checked,
            )
        }
        #[cfg(all(not(target_os = "linux"), not(test)))]
        {
            let _ = (bank, detector);
            Err(Reason::CheckNotConfigured)
        }
    }
    #[cfg(any(target_os = "linux", test))]
    fn load_snapshot_with<L, C>(
        &self,
        bank: &[u8],
        detector: &[u8],
        load: L,
        cleanup: C,
    ) -> Result<Detector, Reason>
    where
        L: FnOnce(&Path) -> Result<Detector, Reason>,
        C: FnOnce(&mut SnapshotGuard) -> Result<(), Reason>,
    {
        let mut guard = self.create_snapshot()?;
        let loaded =
            write_snapshot(&guard.path(), bank, detector).and_then(|()| load(&guard.path()));
        // 清理状态是本地资格加载合同的一部分：无论写入还是SDK失败都先尝试所有已知资源。
        if cleanup(&mut guard).is_err() {
            return Err(Reason::ReferenceInvalid);
        }
        loaded
    }
    #[cfg(target_os = "linux")]
    fn create_snapshot(&self) -> Result<SnapshotGuard, Reason> {
        use std::os::fd::AsRawFd;
        let root = PathBuf::from(format!("/proc/self/fd/{}", self.root.as_raw_fd()));
        create_snapshot_dir(&root)
    }
    #[cfg(all(test, not(target_os = "linux")))]
    fn create_snapshot(&self) -> Result<SnapshotGuard, Reason> {
        create_test_snapshot_dir(&self.test_path)
    }
}
#[cfg(any(target_os = "linux", test))]
struct SnapshotGuard {
    dir: PathBuf,
    fd: Option<std::fs::File>,
}
#[cfg(any(target_os = "linux", test))]
impl SnapshotGuard {
    fn path(&self) -> PathBuf {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            PathBuf::from(format!(
                "/proc/self/fd/{}",
                self.fd.as_ref().expect("open snapshot").as_raw_fd()
            ))
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.dir.clone()
        }
    }
}
#[cfg(any(target_os = "linux", test))]
impl SnapshotGuard {
    /// 关闭快照句柄后，逐项尝试仅本次固定名称的两个文件与独占子目录。
    /// 不递归、不改权限、不触碰未知内容；任一清理失败都返回统一原因码。
    fn cleanup_checked(&mut self) -> Result<(), Reason> {
        drop(self.fd.take());
        let mut failed = false;
        for name in ["unified_bank.json", "shared_detector.bin"] {
            match fs::remove_file(self.dir.join(name)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => failed = true,
            }
        }
        match fs::remove_dir(&self.dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => failed = true,
        }
        if failed {
            Err(Reason::ReferenceInvalid)
        } else {
            Ok(())
        }
    }
}
#[cfg(any(target_os = "linux", test))]
impl Drop for SnapshotGuard {
    fn drop(&mut self) {
        let _ = self.cleanup_checked();
    }
}
#[cfg(target_os = "linux")]
fn linux_effective_uid() -> Result<u32, Reason> {
    let status = fs::read_to_string("/proc/self/status").map_err(|_| Reason::CheckNotConfigured)?;
    let line = status
        .lines()
        .find(|l| l.starts_with("Uid:"))
        .ok_or(Reason::CheckNotConfigured)?;
    line.split_whitespace()
        .nth(2)
        .and_then(|v| v.parse().ok())
        .ok_or(Reason::CheckNotConfigured)
}
#[cfg(target_os = "linux")]
fn create_snapshot_dir(root: &Path) -> Result<SnapshotGuard, Reason> {
    use std::os::unix::fs::PermissionsExt;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    for _ in 0..64 {
        let name = format!(
            "load-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let dir = root.join(name);
        match fs::create_dir(&dir) {
            Ok(()) => {
                if fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).is_err() {
                    let _ = fs::remove_dir(&dir);
                    return Err(Reason::ReferenceInvalid);
                }
                let fd = match fs::File::open(&dir) {
                    Ok(fd) => fd,
                    Err(_) => {
                        let _ = fs::remove_dir(&dir);
                        return Err(Reason::ReferenceInvalid);
                    }
                };
                return Ok(SnapshotGuard { dir, fd: Some(fd) });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(Reason::ReferenceInvalid),
        }
    }
    Err(Reason::ReferenceInvalid)
}
#[cfg(all(test, not(target_os = "linux")))]
fn create_test_snapshot_dir(root: &Path) -> Result<SnapshotGuard, Reason> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    for _ in 0..64 {
        let dir = root.join(format!(
            "load-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(SnapshotGuard { dir, fd: None }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(Reason::ReferenceInvalid),
        }
    }
    Err(Reason::ReferenceInvalid)
}
#[cfg(any(target_os = "linux", all(test, not(target_os = "linux"))))]
fn write_snapshot(dir: &Path, bank: &[u8], detector: &[u8]) -> Result<(), Reason> {
    for (name, bytes) in [
        ("unified_bank.json", bank),
        ("shared_detector.bin", detector),
    ] {
        if bytes.len() as u64 > MAX_REFERENCE_BYTES {
            return Err(Reason::ReferenceInvalid);
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(dir.join(name))
            .map_err(|_| Reason::ReferenceInvalid)?;
        std::io::Write::write_all(&mut file, bytes).map_err(|_| Reason::ReferenceInvalid)?;
    }
    Ok(())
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

#[cfg(target_os = "linux")]
fn read_opened_reference(mut file: std::fs::File) -> Result<Vec<u8>, Reason> {
    use std::io::Seek;
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata().map_err(|_| Reason::ReferenceInvalid)?;
    if !metadata.is_file()
        || metadata.len() > MAX_REFERENCE_BYTES
        || metadata.nlink() != 1
        || metadata.uid() != linux_effective_uid()?
        || metadata.mode() & 0o077 != 0
        || metadata.mode() & 0o400 == 0
    {
        return Err(Reason::ReferenceInvalid);
    }
    file.rewind().map_err(|_| Reason::ReferenceInvalid)?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_REFERENCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Reason::ReferenceInvalid)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_REFERENCE_BYTES {
        return Err(Reason::ReferenceInvalid);
    }
    Ok(std::mem::take(&mut *bytes))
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
    #[cfg(test)]
    pub(crate) fn expire_for_test(mut self) -> Self {
        self.expires_at_ms = now_ms().saturating_sub(1);
        self
    }
    pub(crate) fn matches(&self, binding: &ModelBinding, plan: &QualityPlan) -> bool {
        &self.binding == binding
            && self.plan_key == plan.key
            && self.plan_version == plan.version
            && self.round == plan.round
    }
    /// 精确核对受信排程模板与逐轮登记；版本必须是正整数的规范十进制字符串。
    pub fn matches_registered_plan(
        &self,
        binding: &ModelBinding,
        plan_key: &str,
        plan_version: i64,
        round: u32,
    ) -> bool {
        plan_version > 0
            && &self.binding == binding
            && self.plan_key == plan_key
            && self.plan_version == plan_version.to_string()
            && self.round == round
            && (1..=20).contains(&self.round)
    }
    pub fn matches_registered_binding(&self, binding: &ModelBinding) -> bool {
        &self.binding == binding
    }
    pub fn plan_key(&self) -> &str {
        &self.plan_key
    }
    pub fn round(&self) -> u32 {
        self.round
    }
    pub fn plan_version_number(&self) -> Option<i64> {
        let parsed = self.plan_version.parse::<i64>().ok()?;
        (parsed > 0 && self.plan_version == parsed.to_string()).then_some(parsed)
    }
    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }
    pub fn within_approval_expiry(&self, approval_expires_at_ms: u64) -> bool {
        self.expires_at_ms > now_ms() && self.expires_at_ms <= approval_expires_at_ms
    }
    pub fn matches_request_budget(&self, budget: &FingerprintRequestBudget) -> bool {
        &self.budget == budget
    }
    /// 不含路径或样本内容的定序许可摘要，纳入持久 endpoint_digest。
    pub fn authority_digest(&self) -> [u8; 32] {
        fn text(hash: &mut Sha256, value: &str) {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        }
        let mut hash = Sha256::new();
        hash.update(b"quality-model-authenticity-registration-v1\0");
        for value in [
            self.binding.line_id.as_str(),
            self.binding.group_id.as_str(),
            self.binding.request_model.as_str(),
            self.binding.expected_model.as_str(),
            self.binding.mapping_version.as_str(),
            self.plan_key.as_str(),
            self.plan_version.as_str(),
        ] {
            text(&mut hash, value);
        }
        hash.update(self.round.to_be_bytes());
        hash.update(self.expires_at_ms.to_be_bytes());
        hash.update(self.max_output_tokens.to_be_bytes());
        text(&mut hash, &self.detector.registration.version);
        text(&mut hash, &self.detector.registration.bank_sha256);
        text(&mut hash, &self.detector.registration.detector_sha256);
        hash.update([u8::from(self.detector.registration.license_approved)]);
        text(&mut hash, FINGERPRINT_CHECK_VERSION);
        text(&mut hash, FINGERPRINT_CHALLENGE_VERSION);
        hash.update(self.budget.token_ceiling.to_be_bytes());
        hash.update(self.budget.cost_micros_cny.to_be_bytes());
        text(&mut hash, &self.budget.billing_version);
        hash.finalize().into()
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
        if self.expires_at_ms > now_ms() && self.matches(binding, plan) {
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
