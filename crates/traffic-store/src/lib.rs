//! 运营观察账本；没有生产端口、HTTP 认证、定时摄取或下游写入。

mod model;
mod ports;
mod postgres;
use api_manger_traffic::{
    BindingProof, Window,
    newapi::{ReadError, StabilityRequest},
};
pub use model::*;
pub use ports::*;
pub use postgres::*;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Disabled,
    Unauthorized,
    Invalid,
    Changed,
    Unavailable,
    InvalidCursor,
    ExpiredInput,
    HistoryEvicted,
    Protocol(ReadError),
}

/// 仅供受信服务端端口返回，不实现反序列化。窗口也来自受信采集计划。
#[derive(Clone, PartialEq, Eq)]
pub struct Registration {
    pub proof: BindingProof,
    pub revision: u64,
    pub window: Window,
    pub bucket_level: String,
    pub bucket_seconds: u64,
    pub max_age_seconds: u64,
}

impl Registration {
    pub fn validate(&self, now: u64) -> Result<(), Error> {
        if !self.proof.permitted || now >= self.proof.expires_at {
            return Err(Error::Unauthorized);
        }
        if self.revision == 0
            || self.revision > i64::MAX as u64
            || self.proof.key.binding_generation > i64::MAX as u64
            || !(1..=RETENTION_SECONDS).contains(&self.max_age_seconds)
        {
            return Err(Error::Invalid);
        }
        self.proof.key.validate().map_err(|_| Error::Invalid)?;
        self.request(now)?;
        Ok(())
    }
}

impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}
impl Registration {
    fn request(&self, now: u64) -> Result<StabilityRequest, Error> {
        StabilityRequest::new(
            self.proof.key.channel_id,
            self.proof.key.group_code.as_str(),
            self.proof.key.requested_model.as_str(),
            self.proof.key.upstream_model.as_str(),
            (&self.bucket_level, self.bucket_seconds),
            self.window,
            now,
        )
        .map_err(Error::Protocol)
    }
    fn scope(&self) -> String {
        // 完整关联键及授权版本参与哈希，禁止用展示名称或短哈希代替。
        let key = &self.proof.key;
        let values = (
            key.instance.as_str(),
            key.channel_id,
            key.group_code.as_str(),
            key.requested_model.as_str(),
            key.upstream_model.as_str(),
            key.binding_generation,
            self.proof.source.as_str(),
            self.revision,
            &self.bucket_level,
            self.bucket_seconds,
            self.max_age_seconds,
        );
        format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&values).expect("固定元组可序列化"))
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use api_manger_traffic::{Id, ModelKey};

    fn registration() -> Registration {
        Registration {
            proof: BindingProof {
                key: ModelKey {
                    instance: Id::new("fixture-instance").unwrap(),
                    channel_id: 7,
                    group_code: Id::new("Paid+组").unwrap(),
                    requested_model: Id::new("Model,A").unwrap(),
                    upstream_model: Id::new("Up/Model?B").unwrap(),
                    binding_generation: 1,
                },
                source: Id::new("fixture-source").unwrap(),
                permitted: true,
                expires_at: 5000,
            },
            revision: 1,
            window: Window {
                start: 900,
                end: 1200,
            },
            bucket_level: "5m".into(),
            bucket_seconds: 300,
            max_age_seconds: 60,
        }
    }

    #[test]
    fn denies_revoked_or_expired_registration_before_any_read() {
        let mut registration = registration();
        registration.proof.permitted = false;
        assert_eq!(registration.validate(1210), Err(Error::Unauthorized));
        registration.proof.permitted = true;
        assert_eq!(registration.validate(5000), Err(Error::Unauthorized));
    }

    #[test]
    fn rejects_invalid_generation_window_or_unbounded_freshness() {
        for field in 0..5 {
            let mut registration = registration();
            match field {
                0 => registration.proof.key.binding_generation = 0,
                1 => registration.revision = 0,
                2 => registration.window.end = 1500,
                3 => registration.bucket_seconds = 0,
                _ => registration.max_age_seconds = u64::MAX,
            }
            assert!(registration.validate(1210).is_err());
        }
        assert_eq!(registration().validate(1210), Ok(()));
    }
}
