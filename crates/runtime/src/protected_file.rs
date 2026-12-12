//! Linux 下从根目录逐层持有目录句柄，以 O_NOFOLLOW 打开受限文件。
use std::{
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

const INVALID: &str = "受限文件不可用";

pub fn parse_path(value: &OsStr) -> Result<&Path, &'static str> {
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
pub fn open_external_file(_: &Path, _: u64) -> Result<std::fs::File, &'static str> {
    Err(INVALID)
}

#[cfg(target_os = "linux")]
pub fn open_external_file(path: &Path, maximum: u64) -> Result<std::fs::File, &'static str> {
    open_external(path, maximum, false)
}

#[cfg(not(target_os = "linux"))]
pub fn open_private_external_directory(_: &Path) -> Result<std::fs::File, &'static str> {
    Err(INVALID)
}

/// 打开包外专属目录并验证实际句柄属于当前用户且模式精确为 0700。
#[cfg(target_os = "linux")]
pub fn open_private_external_directory(path: &Path) -> Result<std::fs::File, &'static str> {
    open_external(path, 0, true)
}

#[cfg(target_os = "linux")]
fn open_external(
    path: &Path,
    maximum: u64,
    private_directory: bool,
) -> Result<std::fs::File, &'static str> {
    use std::os::unix::fs::MetadataExt;
    parse_path(path.as_os_str())?;
    let executable = std::env::current_exe().map_err(|_| INVALID)?;
    let directory = executable.parent().ok_or(INVALID)?;
    let package = if directory.file_name() == Some(OsStr::new("bin")) {
        directory.parent().ok_or(INVALID)?
    } else {
        directory
    };
    let package = package.canonicalize().map_err(|_| INVALID)?;
    if path.starts_with(&package) {
        return Err(INVALID);
    }
    let uid = effective_uid()?;
    let mut directory = std::fs::OpenOptions::new()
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
        let child = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd())).join(name);
        let last = components.peek().is_none();
        let directory_object = private_directory && last;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(
                libc::O_NOFOLLOW
                    | libc::O_NONBLOCK
                    | if !last || directory_object {
                        libc::O_DIRECTORY
                    } else {
                        0
                    },
            )
            .open(child)
            .map_err(|_| INVALID)?;
        if last {
            let metadata = file.metadata().map_err(|_| INVALID)?;
            if directory_object {
                if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o7777 != 0o700
                {
                    return Err(INVALID);
                }
                return Ok(file);
            }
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
use std::os::fd::AsRawFd;
#[cfg(target_os = "linux")]
use std::os::unix::fs::OpenOptionsExt;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_modes_size_links_and_parent_policy_are_closed() {
        assert!(file_policy(42, 0o100600, 42, 72, 4096, 1));
        assert!(file_policy(42, 0o100400, 42, 4096, 4096, 1));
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
        assert!(parse_path(std::env::current_dir().unwrap().join("keys").as_os_str()).is_ok());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn private_external_directory_returns_the_validated_handle() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let home = PathBuf::from(std::env::var_os("HOME").expect("Linux home"));
        let base = home.join(".cache/api-manger-protected-file-tests");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
        let directory = base.join(format!(
            "directory-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                std::fs::remove_dir_all(&self.0).unwrap();
            }
        }
        let _cleanup = Cleanup(directory.clone());
        let opened = open_private_external_directory(&directory).unwrap();
        let metadata = opened.metadata().unwrap();
        assert_eq!(metadata.mode() & 0o7777, 0o700);
        assert_eq!(metadata.uid(), effective_uid().unwrap());
        std::fs::rename(&directory, base.join("replaced-directory")).unwrap();
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(opened.metadata().unwrap().ino(), metadata.ino());
        assert!(open_private_external_directory(&directory).is_err());
        drop(opened);
        std::fs::remove_dir(&directory).unwrap();
        std::fs::rename(base.join("replaced-directory"), &directory).unwrap();
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn synthetic_protected_file_returns_validated_handle_and_rejects_bad_objects() {
        use std::{
            fs,
            io::{Read, Write},
            os::unix::fs::{OpenOptionsExt, PermissionsExt},
        };
        let home = PathBuf::from(std::env::var_os("HOME").expect("Linux home"));
        let base = home.join(".cache/api-manger-protected-file-tests");
        fs::create_dir_all(&base).unwrap();
        fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let directory = base.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                fs::remove_dir_all(&self.0).unwrap();
            }
        }
        let _cleanup = Cleanup(directory.clone());
        let path = directory.join("keys");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(b"synthetic-keyring").unwrap();
        drop(file);
        let mut opened = open_external_file(&path, 64).unwrap();
        let mut contents = String::new();
        opened.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, "synthetic-keyring");
        assert!(open_external_file(&path, 2).is_err());
        let link = directory.join("linked-keys");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(open_external_file(&link, 64).is_err());
        fs::hard_link(&path, directory.join("alias")).unwrap();
        assert!(open_external_file(&path, 64).is_err());
        fs::remove_file(directory.join("alias")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(open_external_file(&path, 64).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(open_external_file(&std::env::current_exe().unwrap(), 4096).is_err());
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(open_external_file(&path, 64).is_err());
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let parent_link = directory.join("linked-parent");
        std::os::unix::fs::symlink(&directory, &parent_link).unwrap();
        assert!(open_external_file(&parent_link.join("keys"), 64).is_err());
    }
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn unsupported_platform_fails_closed() {
        assert!(open_external_file(Path::new("missing"), 4096).is_err());
    }
}
