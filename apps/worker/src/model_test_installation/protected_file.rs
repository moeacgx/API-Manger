//! Linux 下逐层持有目录句柄，再以 O_NOFOLLOW 打开子对象；不做检查后重开。
use super::{INVALID, Prepared};
use std::{
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

pub(super) fn parse_path(value: &OsStr) -> Result<&Path, &'static str> {
    let text = value.to_str().ok_or(INVALID)?;
    let path = Path::new(value);
    let normalized: PathBuf = path.components().collect();
    if text.is_empty()
        || text.len() > 4096
        || text.chars().any(char::is_control)
        || !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        || normalized.as_os_str() != value
    {
        return Err(INVALID);
    }
    Ok(path)
}

#[cfg(not(target_os = "linux"))]
pub(super) fn load(_: &Path, _: &Path) -> Result<Prepared, &'static str> {
    // 没有 Linux 所有者、目录句柄及权限证明时固定拒绝，绝不猜测 Windows ACL。
    Err(INVALID)
}

#[cfg(target_os = "linux")]
pub(super) fn load(registrations: &Path, keys: &Path) -> Result<Prepared, &'static str> {
    use api_manger_access::credentials::KeyRing;
    use std::io::Read;
    let executable = std::env::current_exe().map_err(|_| INVALID)?;
    let directory = executable.parent().ok_or(INVALID)?;
    let package = if directory.file_name() == Some(OsStr::new("bin")) {
        directory.parent().ok_or(INVALID)?
    } else {
        directory
    };
    let package = package.canonicalize().map_err(|_| INVALID)?;
    let uid = effective_uid()?;
    let file = open(
        registrations,
        &package,
        super::MAX_REGISTRATION_BYTES as u64,
        uid,
    )?;
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(super::MAX_REGISTRATION_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    let approved = super::parse_registrations(&bytes, chrono::Utc::now())?;
    let key_file = open(keys, &package, 4096, uid)?;
    let keys = KeyRing::from_opened_file(key_file).map_err(|_| INVALID)?;
    Ok(Prepared { approved, keys })
}

#[cfg(target_os = "linux")]
fn effective_uid() -> Result<u32, &'static str> {
    let status = std::fs::read_to_string("/proc/self/status").map_err(|_| INVALID)?;
    status
        .lines()
        .find_map(|line| {
            line.strip_prefix("Uid:")?
                .split_whitespace()
                .nth(1)?
                .parse()
                .ok()
        })
        .ok_or(INVALID)
}

#[cfg(any(target_os = "linux", test))]
fn file_policy(owner: u32, mode: u32, uid: u32, len: u64, maximum: u64, links: u64) -> bool {
    owner == uid
        && mode & 0o077 == 0
        && mode & 0o400 != 0
        && len > 0
        && len <= maximum
        && links == 1
}

#[cfg(any(target_os = "linux", test))]
fn directory_policy(owner: u32, mode: u32, uid: u32) -> bool {
    (owner == 0 || owner == uid) && mode & 0o022 == 0
}

#[cfg(target_os = "linux")]
fn open(
    path: &Path,
    package: &Path,
    maximum: u64,
    uid: u32,
) -> Result<std::fs::File, &'static str> {
    use std::{
        fs::OpenOptions,
        os::{
            fd::AsRawFd,
            unix::fs::{MetadataExt, OpenOptionsExt},
        },
    };
    parse_path(path.as_os_str())?;
    if path.starts_with(package) {
        return Err(INVALID);
    }
    let mut directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open("/")
        .map_err(|_| INVALID)?;
    let mut components = path.components().skip(1).peekable();
    while let Some(component) = components.next() {
        let metadata = directory.metadata().map_err(|_| INVALID)?;
        if !metadata.is_dir() || !directory_policy(metadata.uid(), metadata.mode(), uid) {
            return Err(INVALID);
        }
        let Component::Normal(name) = component else {
            return Err(INVALID);
        };
        // proc 仅作本进程已持有目录句柄的锚；用户路径的每层均不得为链接。
        let child = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd())).join(name);
        let last = components.peek().is_none();
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(
                libc::O_NOFOLLOW | libc::O_NONBLOCK | if last { 0 } else { libc::O_DIRECTORY },
            )
            .open(child)
            .map_err(|_| INVALID)?;
        if last {
            let metadata = file.metadata().map_err(|_| INVALID)?;
            if !metadata.is_file()
                || !file_policy(
                    metadata.uid(),
                    metadata.mode(),
                    uid,
                    metadata.len(),
                    maximum,
                    metadata.nlink(),
                )
            {
                return Err(INVALID);
            }
            return Ok(file);
        }
        directory = file;
    }
    Err(INVALID)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_modes_size_links_and_parent_policy_are_closed() {
        assert!(file_policy(42, 0o600, 42, 72, 4096, 1));
        assert!(file_policy(42, 0o400, 42, 4096, 4096, 1));
        for (owner, mode, len, links) in [
            (0, 0o600, 72, 1),
            (42, 0o640, 72, 1),
            (42, 0o620, 72, 1),
            (42, 0o604, 72, 1),
            (42, 0o200, 72, 1),
            (42, 0o600, 4097, 1),
            (42, 0o600, 0, 1),
            (42, 0o600, 72, 2),
        ] {
            assert!(!file_policy(owner, mode, 42, len, 4096, links));
        }
        assert!(directory_policy(0, 0o755, 42));
        assert!(directory_policy(42, 0o700, 42));
        for (owner, mode) in [(43, 0o700), (0, 0o777), (0, 0o1777), (42, 0o720)] {
            assert!(!directory_policy(owner, mode, 42));
        }
    }

    #[test]
    fn paths_must_be_explicit_and_normalized() {
        for value in [
            "",
            "relative",
            "../keys",
            "/a/../keys",
            "/a//keys",
            "/a/./keys",
            "/a/keys/",
            "/a/keys\n",
        ] {
            assert!(parse_path(OsStr::new(value)).is_err());
        }
        let good = std::env::current_dir().unwrap().join("synthetic.keys");
        assert!(parse_path(good.as_os_str()).is_ok());
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn unsupported_platform_never_reads_supplied_paths() {
        assert!(
            load(
                Path::new("missing-registration"),
                Path::new("missing-keyring")
            )
            .is_err()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn actual_open_walk_rejects_links_modes_and_replacement_cannot_redirect_handle() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::{
            fs,
            io::{Read, Write},
            os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink},
        };
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/protected-file-unit");
        fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let directory = base.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                fs::remove_dir_all(&self.0).unwrap();
            }
        }
        let _cleanup = Cleanup(directory.clone());
        let path = directory.join("registration");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(b"original").unwrap();
        drop(file);
        let uid = effective_uid().unwrap();
        // 此成功断言要求仓库也处于受保护父目录；/tmp 等可写父目录应按合同拒绝。
        let mut handle = open(&path, &directory.join("package"), 64, uid).unwrap();
        fs::rename(&path, directory.join("original")).unwrap();
        symlink(directory.join("original"), &path).unwrap();
        assert!(open(&path, &directory.join("package"), 64, uid).is_err());
        let mut text = String::new();
        handle.read_to_string(&mut text).unwrap();
        assert_eq!(text, "original");
        let original = directory.join("original");
        assert!(open(&original, &directory, 64, uid).is_err());
        assert!(open(&original, &directory.join("package"), 2, uid).is_err());
        assert!(
            open(
                &original,
                &directory.join("package"),
                64,
                uid.wrapping_add(1)
            )
            .is_err()
        );
        fs::set_permissions(&original, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(open(&original, &directory.join("package"), 64, uid).is_err());
        fs::set_permissions(&original, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(open(&original, &directory.join("package"), 64, uid).is_err());
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let link = directory.join("parent-link");
        symlink(&directory, &link).unwrap();
        assert!(open(&link.join("original"), &directory.join("package"), 64, uid).is_err());
        assert!(open(&directory, &directory.join("package"), 64, uid).is_err());
    }
}
