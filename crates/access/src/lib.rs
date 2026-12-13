pub mod authorization;
pub mod credentials;
mod domain;
pub mod postgres;
pub mod setup;

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
pub use domain::{Actor, Error, Permission, Role};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::{future::Future, sync::Arc};
use tokio::sync::Semaphore;
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(zeroize::Zeroizing<String>);
impl Secret {
    pub fn new(value: String) -> Self {
        Self(zeroize::Zeroizing::new(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl std::ops::Deref for Secret {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}
impl<'de> serde::Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        <String as serde::Deserialize>::deserialize(deserializer).map(Self::new)
    }
}

// 凭据和会话不实现 Debug/Serialize，只有 HTTP cookie 边界可读原始会话。
pub struct SessionToken(Secret);
impl SessionToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
pub struct Credential {
    pub actor_id: i64,
    pub password_hash: Secret,
    pub version: i64,
}

pub trait Store: Clone + Send + Sync + 'static {
    fn initialize(
        &self,
        login: &str,
        hash: &str,
    ) -> impl Future<Output = Result<i64, Error>> + Send;
    fn claim_login_attempt(&self) -> impl Future<Output = Result<(), Error>> + Send;
    fn credential(
        &self,
        login: &str,
    ) -> impl Future<Output = Result<Option<Credential>, Error>> + Send;
    fn login_failed(&self) -> impl Future<Output = Result<(), Error>> + Send;
    fn create_session(
        &self,
        credential: &Credential,
        digest: &str,
    ) -> impl Future<Output = Result<(), Error>> + Send;
    fn current(
        &self,
        digest: &str,
        scope: Option<(i64, Permission)>,
    ) -> impl Future<Output = Result<(Actor, bool), Error>> + Send;
    fn logout(&self, digest: &str) -> impl Future<Output = Result<(), Error>> + Send;
}

#[derive(Clone)]
pub struct Access<S: Store> {
    store: S,
    hashing: Arc<Semaphore>,
}

impl<S: Store> Access<S> {
    pub fn new(store: S) -> Self {
        Self {
            store,
            hashing: Arc::new(Semaphore::new(2)),
        }
    }

    pub async fn initialize(&self, login: &str, password: Secret) -> Result<i64, Error> {
        let hash = self.initial_hash(login, password).await?;
        self.store.initialize(login, &hash).await
    }

    async fn initial_hash(&self, login: &str, password: Secret) -> Result<Secret, Error> {
        if !valid_login(login) || !(12..=1024).contains(&password.len()) {
            return Err(Error::InvalidInput);
        }
        let permit = self
            .hashing
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::RateLimited)?;
        let hash = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            hash_password(&password)
        })
        .await
        .map_err(|_| Error::Unavailable)??;
        Ok(hash)
    }

    pub async fn login(&self, login: &str, password: Secret) -> Result<SessionToken, Error> {
        self.store.claim_login_attempt().await?;
        if !valid_login(login) || password.len() > 1024 {
            self.store.login_failed().await?;
            return Err(Error::Unauthenticated);
        }
        let credential = self.store.credential(login).await?;
        let hash = credential.as_ref().map(|c| c.password_hash.clone());
        let permit = self
            .hashing
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::RateLimited)?;
        let verified = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match hash {
                Some(hash) => PasswordHash::new(&hash).is_ok_and(|parsed| {
                    Argon2::default()
                        .verify_password(password.as_bytes(), &parsed)
                        .is_ok()
                }),
                None => {
                    let _ = hash_password(&password);
                    false
                }
            }
        })
        .await
        .map_err(|_| Error::Unavailable)?;
        if !verified {
            self.store.login_failed().await?;
            return Err(Error::Unauthenticated);
        }
        let credential = credential.ok_or(Error::Unauthenticated)?;
        let token = new_session_token()?;
        self.store
            .create_session(&credential, &token_digest(token.as_str())?)
            .await?;
        Ok(token)
    }

    pub async fn current(&self, token: &str) -> Result<Actor, Error> {
        self.store
            .current(&token_digest(token)?, None)
            .await
            .map(|(actor, _)| actor)
    }

    pub async fn authorize(
        &self,
        token: &str,
        instance_id: i64,
        permission: Permission,
    ) -> Result<Actor, Error> {
        let (actor, granted) = self
            .store
            .current(&token_digest(token)?, Some((instance_id, permission)))
            .await?;
        if !granted || !actor.role.allows(permission) {
            return Err(Error::Forbidden);
        }
        Ok(actor)
    }

    pub async fn logout(&self, token: &str) -> Result<(), Error> {
        self.store.logout(&token_digest(token)?).await
    }
}

fn new_session_token() -> Result<SessionToken, Error> {
    let mut bytes = [0_u8; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Error::Unavailable)?;
    Ok(SessionToken(Secret::new(hex(&bytes))))
}

fn valid_login(login: &str) -> bool {
    (1..=64).contains(&login.len())
        && login
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
}
fn hash_password(password: &str) -> Result<Secret, Error> {
    let mut salt = [0_u8; 16];
    OsRng
        .try_fill_bytes(&mut salt)
        .map_err(|_| Error::Unavailable)?;
    let salt = SaltString::encode_b64(&salt).map_err(|_| Error::Unavailable)?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| Secret::new(hash.to_string()))
        .map_err(|_| Error::Unavailable)
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn token_digest(token: &str) -> Result<String, Error> {
    if token.len() != 64
        || !token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::Unauthenticated);
    }
    Ok(hex(&Sha256::digest(token.as_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passwords_are_salted_and_verified() {
        let first = hash_password("test-only-password").unwrap();
        let second = hash_password("test-only-password").unwrap();
        assert!(first != second);
        assert!(!first.contains("test-only-password"));
        let parsed = PasswordHash::new(&first).unwrap();
        assert!(
            Argon2::default()
                .verify_password(b"test-only-password", &parsed)
                .is_ok()
        );
        assert!(
            Argon2::default()
                .verify_password(b"wrong-password", &parsed)
                .is_err()
        );
    }
    #[test]
    fn tokens_reject_legacy_bearer_and_malformed_values() {
        for value in ["", "development-token", "Bearer secret", &"A".repeat(64)] {
            assert_eq!(token_digest(value), Err(Error::Unauthenticated));
        }
        let token = "a".repeat(64);
        assert_ne!(token_digest(&token).unwrap(), token);
    }
}
