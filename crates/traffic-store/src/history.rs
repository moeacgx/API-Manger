//! 只读历史范围，不包含采集窗口、地址、凭据或可执行网络端口。
use crate::{Error, RETENTION_SECONDS, Registration};
use api_manger_traffic::BindingProof;
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub struct HistoryRegistration {
    pub proof: BindingProof,
    pub revision: u64,
    pub bucket_level: String,
    pub bucket_seconds: u64,
    pub max_age_seconds: u64,
}
impl From<&Registration> for HistoryRegistration {
    fn from(registration: &Registration) -> Self {
        Self {
            proof: registration.proof.clone(),
            revision: registration.revision,
            bucket_level: registration.bucket_level.clone(),
            bucket_seconds: registration.bucket_seconds,
            max_age_seconds: registration.max_age_seconds,
        }
    }
}
impl HistoryRegistration {
    pub(crate) fn validate(&self, now: u64) -> Result<(), Error> {
        if !self.proof.permitted || now >= self.proof.expires_at {
            return Err(Error::Unauthorized);
        }
        self.proof.key.validate().map_err(|_| Error::Invalid)?;
        let group = self.proof.key.group_code.as_str();
        if now > i64::MAX as u64
            || self.revision == 0
            || self.revision > i64::MAX as u64
            || self.proof.key.binding_generation > i64::MAX as u64
            || self.proof.key.channel_id > i32::MAX as u64
            || group.len() > 64
            || group.contains(',')
            || !(1..=RETENTION_SECONDS).contains(&self.max_age_seconds)
            || !(1..=86400).contains(&self.bucket_seconds)
            || self.bucket_level.is_empty()
            || self.bucket_level.len() > 32
            || !self
                .bucket_level
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    pub(crate) fn scope(&self) -> String {
        // 与历史摄取键逐项一致；不加入浏览器参数或临时鉴权时间。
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
