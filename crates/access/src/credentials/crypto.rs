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
impl KeyRing {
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
        use std::io::Read;
        let metadata = std::fs::symlink_metadata(path).map_err(|_| Reason::Unavailable)?;
        if !metadata.is_file() || metadata.len() > 4096 {
            return Err(Reason::Unavailable);
        }
        let file = std::fs::File::open(path).map_err(|_| Reason::Unavailable)?;
        let metadata = file.metadata().map_err(|_| Reason::Unavailable)?;
        if !metadata.is_file() {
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
