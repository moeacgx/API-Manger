//! Worker 专用文件组装；受限路径打开策略与 API 共用 runtime 实现。
use super::{INVALID, Prepared};
use std::{ffi::OsStr, path::Path};

pub(super) fn parse_path(value: &OsStr) -> Result<&Path, &'static str> {
    api_manger_runtime::protected_file::parse_path(value).map_err(|_| INVALID)
}

#[cfg(not(target_os = "linux"))]
pub(super) fn load(_: &Path, _: &Path) -> Result<Prepared, &'static str> {
    Err(INVALID)
}

#[cfg(target_os = "linux")]
pub(super) fn load(registrations: &Path, keys: &Path) -> Result<Prepared, &'static str> {
    use api_manger_access::credentials::KeyRing;
    use std::io::Read;
    let file = api_manger_runtime::protected_file::open_external_file(
        registrations,
        super::MAX_REGISTRATION_BYTES as u64,
    )
    .map_err(|_| INVALID)?;
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(super::MAX_REGISTRATION_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    let approved = super::parse_registrations(&bytes, chrono::Utc::now())?;
    let key_file =
        api_manger_runtime::protected_file::open_external_file(keys, 4096).map_err(|_| INVALID)?;
    let keys = KeyRing::from_opened_file(key_file).map_err(|_| INVALID)?;
    Ok(Prepared { approved, keys })
}
