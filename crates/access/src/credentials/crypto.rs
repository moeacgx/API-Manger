use super::{Envelope, Purpose, Reason, Reference};
use crate::Secret;
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use rand_core::{OsRng, RngCore};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

/// 受限文件或受管环境：active_version;version:64位小写十六进制密钥,...。
/// 旧版本仅用于解密，轮换不自动重加密其他行。禁止 Debug/Serialize。
pub struct KeyRing {
    active: i32,
    keys: BTreeMap<i32, Zeroizing<[u8; 32]>>,
}
/// 仅加密存储字段，不实现 Debug 或 Serialize。
pub struct AgentEnvelope {
    pub key_version: i32,
    pub nonce: Vec<u8>,
    pub ciphertext: Vec<u8>,
}
impl KeyRing {
    /// Agent 专用域；不接受站点或试测凭据引用。目标、配置版本和模型均参与认证。
    pub fn seal_agent(&self, binding: &[u8], secret: &Secret) -> Result<AgentEnvelope, Reason> {
        if binding.len() > 2048 || secret.is_empty() || secret.len() > 4096 {
            return Err(Reason::InvalidInput);
        }
        let key = self.keys.get(&self.active).ok_or(Reason::CryptoFailed)?;
        let cipher =
            ChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| Reason::CryptoFailed)?;
        let mut nonce = vec![0; 12];
        OsRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| Reason::CryptoFailed)?;
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: secret.as_bytes(),
                    aad: &agent_aad(binding, self.active),
                },
            )
            .map_err(|_| Reason::CryptoFailed)?;
        Ok(AgentEnvelope {
            key_version: self.active,
            nonce,
            ciphertext,
        })
    }
    pub fn open_agent(&self, binding: &[u8], envelope: &AgentEnvelope) -> Result<Secret, Reason> {
        if binding.len() > 2048
            || envelope.nonce.len() != 12
            || !(17..=4112).contains(&envelope.ciphertext.len())
        {
            return Err(Reason::CryptoFailed);
        }
        let key = self
            .keys
            .get(&envelope.key_version)
            .ok_or(Reason::CryptoFailed)?;
        let cipher =
            ChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| Reason::CryptoFailed)?;
        let bytes = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&envelope.nonce),
                    Payload {
                        msg: &envelope.ciphertext,
                        aad: &agent_aad(binding, envelope.key_version),
                    },
                )
                .map_err(|_| Reason::CryptoFailed)?,
        );
        Ok(Secret::new(
            std::str::from_utf8(&bytes)
                .map_err(|_| Reason::CryptoFailed)?
                .to_owned(),
        ))
    }
    pub fn from_env() -> Result<Self, Reason> {
        if let Some(path) = std::env::var_os("CREDENTIAL_STORE_KEYS_FILE") {
            if std::env::var_os("CREDENTIAL_STORE_KEYS").is_some() {
                return Err(Reason::Unavailable);
            }
            return Self::from_file(std::path::Path::new(&path));
        }
        let raw = std::env::var("CREDENTIAL_STORE_KEYS").map_err(|_| Reason::Unavailable)?;
        Self::parse(Secret::new(raw))
    }
    /// 部署器负责限制文件目录与 Windows ACL；文件不得随安装包发布。
    pub fn from_file(path: &std::path::Path) -> Result<Self, Reason> {
        let metadata = std::fs::symlink_metadata(path).map_err(|_| Reason::Unavailable)?;
        if !metadata.is_file() || metadata.len() > 4096 {
            return Err(Reason::Unavailable);
        }
        let file = std::fs::File::open(path).map_err(|_| Reason::Unavailable)?;
        Self::read_file(file)
    }

    /// 受信 Linux 宿主负责无链接地打开并验证包外父目录；接管同一句柄，绝不重开路径。
    /// 仅供已有 ModelTest 引用的宿主装配，不接受正文或环境密钥替代。
    #[cfg(target_os = "linux")]
    pub fn from_opened_file(mut file: std::fs::File) -> Result<Self, Reason> {
        use std::io::Seek;
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata().map_err(|_| Reason::Unavailable)?;
        let status =
            std::fs::read_to_string("/proc/self/status").map_err(|_| Reason::Unavailable)?;
        let uid = status
            .lines()
            .find_map(|line| {
                line.strip_prefix("Uid:")?
                    .split_whitespace()
                    .nth(1)?
                    .parse::<u32>()
                    .ok()
            })
            .ok_or(Reason::Unavailable)?;
        if !metadata.is_file()
            || metadata.len() > 4096
            || metadata.uid() != uid
            || metadata.mode() & 0o077 != 0
            || metadata.mode() & 0o400 == 0
            || metadata.nlink() != 1
        {
            return Err(Reason::Unavailable);
        }
        // 宿主即使已探测过句柄，也必须解析完整文件，不能从任意偏移接受后缀。
        file.rewind().map_err(|_| Reason::Unavailable)?;
        Self::read_file(file)
    }

    fn read_file(file: std::fs::File) -> Result<Self, Reason> {
        use std::io::Read;
        let metadata = file.metadata().map_err(|_| Reason::Unavailable)?;
        if !metadata.is_file() || metadata.len() > 4096 {
            return Err(Reason::Unavailable);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(Reason::Unavailable);
            }
        }
        let mut raw = Zeroizing::new(String::new());
        file.take(4097)
            .read_to_string(&mut raw)
            .map_err(|_| Reason::Unavailable)?;
        if raw.len() > 4096 {
            return Err(Reason::Unavailable);
        }
        Self::parse(Secret::new(raw.trim_end_matches(['\r', '\n']).to_owned()))
    }
    #[cfg(any(test, feature = "postgres-integration"))]
    /// 仅 CI 隔离集成测试可用，禁止产品调用。
    pub fn from_test_config(config: Secret) -> Result<Self, Reason> {
        Self::parse(config)
    }
    fn parse(config: Secret) -> Result<Self, Reason> {
        if config.len() > 4096 {
            return Err(Reason::Unavailable);
        }
        let (active, entries) = config.split_once(';').ok_or(Reason::Unavailable)?;
        let active = version(active)?;
        let mut keys = BTreeMap::new();
        for entry in entries.split(',') {
            let (id, value) = entry.split_once(':').ok_or(Reason::Unavailable)?;
            let id = version(id)?;
            if value.len() != 64 {
                return Err(Reason::Unavailable);
            }
            let mut key = Zeroizing::new([0_u8; 32]);
            let (pairs, _) = value.as_bytes().as_chunks::<2>();
            for (index, pair) in pairs.iter().enumerate() {
                key[index] = nibble(pair[0])? * 16 + nibble(pair[1])?;
            }
            if keys.insert(id, key).is_some() {
                return Err(Reason::Unavailable);
            }
            if keys.len() > 16 {
                return Err(Reason::Unavailable);
            }
        }
        if !keys.contains_key(&active) {
            return Err(Reason::Unavailable);
        }
        Ok(Self { active, keys })
    }
    pub(super) fn encrypt(
        &self,
        reference: Reference,
        secret: &Secret,
    ) -> Result<Envelope, Reason> {
        let key = self.keys.get(&self.active).ok_or(Reason::CryptoFailed)?;
        let cipher =
            ChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| Reason::CryptoFailed)?;
        let mut nonce = vec![0_u8; 12];
        OsRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| Reason::CryptoFailed)?;
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: secret.as_bytes(),
                    aad: &aad(reference, self.active),
                },
            )
            .map_err(|_| Reason::CryptoFailed)?;
        Ok(Envelope {
            key_version: self.active,
            nonce,
            ciphertext,
        })
    }
    pub(super) fn decrypt(
        &self,
        reference: Reference,
        envelope: &Envelope,
    ) -> Result<Secret, Reason> {
        if envelope.nonce.len() != 12 || !(17..=16400).contains(&envelope.ciphertext.len()) {
            return Err(Reason::CryptoFailed);
        }
        let key = self
            .keys
            .get(&envelope.key_version)
            .ok_or(Reason::CryptoFailed)?;
        let cipher =
            ChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| Reason::CryptoFailed)?;
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&envelope.nonce),
                    Payload {
                        msg: &envelope.ciphertext,
                        aad: &aad(reference, envelope.key_version),
                    },
                )
                .map_err(|_| Reason::CryptoFailed)?,
        );
        let text = std::str::from_utf8(&plaintext).map_err(|_| Reason::CryptoFailed)?;
        Ok(Secret::new(text.to_owned()))
    }

    pub fn seal_site_connection(
        &self,
        context: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, Reason> {
        if plaintext.is_empty() || plaintext.len() > 8192 {
            return Err(Reason::CryptoFailed);
        }
        let key = self.keys.get(&self.active).ok_or(Reason::CryptoFailed)?;
        let cipher =
            ChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| Reason::CryptoFailed)?;
        let mut nonce = [0; 12];
        OsRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| Reason::CryptoFailed)?;
        let encrypted = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: &site_connection_aad(self.active, context),
                },
            )
            .map_err(|_| Reason::CryptoFailed)?;
        let mut envelope = self.active.to_be_bytes().to_vec();
        envelope.extend(nonce);
        envelope.extend(encrypted);
        Ok(envelope)
    }

    pub fn open_site_connection(
        &self,
        context: &[u8],
        envelope: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, Reason> {
        if !(33..=8224).contains(&envelope.len()) {
            return Err(Reason::CryptoFailed);
        }
        let version =
            i32::from_be_bytes(envelope[..4].try_into().map_err(|_| Reason::CryptoFailed)?);
        let key = self.keys.get(&version).ok_or(Reason::CryptoFailed)?;
        let cipher =
            ChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| Reason::CryptoFailed)?;
        cipher
            .decrypt(
                Nonce::from_slice(&envelope[4..16]),
                Payload {
                    msg: &envelope[16..],
                    aad: &site_connection_aad(version, context),
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| Reason::CryptoFailed)
    }
}

fn site_connection_aad(version: i32, context: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(33 + context.len()));
    bytes.extend_from_slice(b"api-manger/site-connection/v1");
    bytes.extend_from_slice(&version.to_be_bytes());
    bytes.extend_from_slice(context);
    bytes
}
fn agent_aad(binding: &[u8], key_version: i32) -> Vec<u8> {
    let mut aad = b"api-manger/agent-model-connection/v1\0".to_vec();
    aad.extend(key_version.to_be_bytes());
    aad.extend(binding);
    aad
}
fn version(raw: &str) -> Result<i32, Reason> {
    raw.parse::<i32>()
        .ok()
        .filter(|v| *v > 0)
        .ok_or(Reason::Unavailable)
}
fn nibble(value: u8) -> Result<u8, Reason> {
    match value {
        b'0'..=b'9' => Ok(value - b'0'),
        b'a'..=b'f' => Ok(value - b'a' + 10),
        _ => Err(Reason::Unavailable),
    }
}
fn aad(reference: Reference, key_version: i32) -> Vec<u8> {
    // 固定长度编码与域分隔消除拼接歧义；包含信封格式及密钥版本。
    let mut bytes = b"api-manger/credential/v1".to_vec();
    bytes.extend(reference.id.to_be_bytes());
    bytes.push(match reference.purpose {
        Purpose::UpstreamAdmin => 1,
        Purpose::ModelTest => 2,
        Purpose::DownstreamAdmin => 3,
    });
    bytes.extend(reference.scope.instance_id.to_be_bytes());
    bytes.extend(
        reference
            .scope
            .upstream_target_id
            .unwrap_or(0)
            .to_be_bytes(),
    );
    bytes.extend(reference.version.to_be_bytes());
    bytes.extend(key_version.to_be_bytes());
    bytes
}

#[cfg(all(test, target_os = "linux"))]
mod opened_file_tests {
    use super::*;
    use std::{
        fs,
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        path::PathBuf,
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.tmp/keyring-handle-unit")
                .join(format!(
                    "{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::SeqCst)
                ));
            fs::create_dir_all(&directory).unwrap();
            Self(directory)
        }
        fn write(&self, name: &str, content: &str) -> fs::File {
            let path = self.0.join(name);
            let mut file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .unwrap();
            file.write_all(content.as_bytes()).unwrap();
            drop(file);
            fs::File::open(path).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn opened_keyring_is_not_replaced_by_a_new_path_or_link() {
        let fixture = Fixture::new();
        let first = fixture.write("current", &format!("1;1:{}", "ab".repeat(32)));
        fs::rename(fixture.0.join("current"), fixture.0.join("original")).unwrap();
        let replacement = fixture.write("replacement", &format!("2;2:{}", "cd".repeat(32)));
        drop(replacement);
        std::os::unix::fs::symlink(fixture.0.join("replacement"), fixture.0.join("current"))
            .unwrap();
        let keys = KeyRing::from_opened_file(first).unwrap();
        assert_eq!(keys.active, 1);
        assert!(!keys.keys.contains_key(&2));
        assert!(KeyRing::from_file(&fixture.0.join("current")).is_err());
    }

    #[test]
    fn actual_opened_metadata_and_bounded_reader_are_required() {
        let fixture = Fixture::new();
        for (name, text, mode) in [
            ("bad", "malformed".to_owned(), 0o600),
            ("long", "a".repeat(4097), 0o600),
            ("readable", format!("1;1:{}", "ab".repeat(32)), 0o644),
            ("writable", format!("1;1:{}", "ab".repeat(32)), 0o620),
        ] {
            let file = fixture.write(name, &text);
            fs::set_permissions(fixture.0.join(name), fs::Permissions::from_mode(mode)).unwrap();
            assert!(KeyRing::from_opened_file(file).is_err());
        }
        let linked = fixture.write("linked", &format!("1;1:{}", "ab".repeat(32)));
        fs::hard_link(fixture.0.join("linked"), fixture.0.join("alias")).unwrap();
        assert!(KeyRing::from_opened_file(linked).is_err());
        assert!(KeyRing::from_opened_file(fs::File::open(&fixture.0).unwrap()).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::Scope;
    fn keys() -> KeyRing {
        KeyRing::parse(Secret::new(format!("1;1:{}", "01".repeat(32)))).unwrap()
    }
    #[test]
    fn authenticated_envelopes_bind_every_identity_field() {
        let keys = keys();
        let reference = Reference {
            id: 1,
            purpose: Purpose::ModelTest,
            scope: Scope {
                instance_id: 2,
                upstream_target_id: Some(3),
            },
            version: 1,
        };
        let secret = Secret::new("synthetic-candidate".into());
        let mut envelope = keys.encrypt(reference, &secret).unwrap();
        assert!(keys.decrypt(reference, &envelope).unwrap() == secret);
        let second = keys.encrypt(reference, &secret).unwrap();
        assert!(envelope.nonce != second.nonce);
        for other in [
            Reference { id: 2, ..reference },
            Reference {
                purpose: Purpose::UpstreamAdmin,
                ..reference
            },
            Reference {
                version: 2,
                ..reference
            },
            Reference {
                scope: Scope {
                    instance_id: 3,
                    ..reference.scope
                },
                ..reference
            },
            Reference {
                scope: Scope {
                    upstream_target_id: Some(4),
                    ..reference.scope
                },
                ..reference
            },
        ] {
            assert!(matches!(
                keys.decrypt(other, &envelope),
                Err(Reason::CryptoFailed)
            ));
        }
        envelope.ciphertext[0] ^= 1;
        assert!(matches!(
            keys.decrypt(reference, &envelope),
            Err(Reason::CryptoFailed)
        ));
        envelope.ciphertext[0] ^= 1;
        envelope.key_version = 2;
        assert!(matches!(
            keys.decrypt(reference, &envelope),
            Err(Reason::CryptoFailed)
        ));
    }
    #[test]
    fn configuration_fails_closed() {
        for config in [
            "".to_owned(),
            "1;".into(),
            format!("2;1:{}", "01".repeat(32)),
            format!("1;1:{},1:{}", "01".repeat(32), "02".repeat(32)),
            "1;1:bad".into(),
        ] {
            assert!(matches!(
                KeyRing::parse(Secret::new(config)),
                Err(Reason::Unavailable)
            ));
        }
    }
}
