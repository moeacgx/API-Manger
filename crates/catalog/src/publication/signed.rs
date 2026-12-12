//! 宿主固定公钥的离线Ed25519端口。构造固定信任的是宿主，不是签名包、数据库或面板输入。
use super::{
    PublicationAuthority, PublicationClaim, PublicationFact, SourceScope, digest, key,
    validate_scope,
};
use crate::Error;
use ring::signature::{ED25519, UnparsedPublicKey};
use sha2::{Digest, Sha256};

const KEY_DOMAIN: &[u8] = b"api-manger/catalog/publisher-key/v1\0";
const SOURCE_DOMAIN: &[u8] = b"api-manger/catalog/source-authorize/v1\0";
const EVENT_DOMAIN: &[u8] = b"api-manger/catalog/publication-attest/v1\0";
pub const MAX_SIGNED_MESSAGE_BYTES: usize = 4096;

/// 独立安装许可；签名内的complete_from_origin永远不能自行扩大此许可。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OriginPermission {
    EventsOnly,
    CompleteHistory,
}

/// 不实现Deserialize；仅可信宿主用已批准的原始32字节公钥和准确对象身份构造。
/// 不加载文件、URL、密钥发现字段或数据库配置，不拥有私钥。
pub struct PinnedPublisher {
    scope: SourceScope,
    public_key: [u8; 32],
    origin: OriginPermission,
}
impl PinnedPublisher {
    pub fn install(
        site_id: &str,
        group_id: &str,
        namespace: &str,
        approved_public_key: [u8; 32],
        origin: OriginPermission,
    ) -> Result<Self, Error> {
        if !key(site_id)
            || !key(group_id)
            || !crate::domain::valid_key(namespace)
            || !canonical_non_small_order_point(&approved_public_key)
        {
            return Err(Error::Invalid);
        }
        let mut bytes = Frame::new(KEY_DOMAIN);
        bytes.text(site_id)?;
        bytes.text(group_id)?;
        bytes.text(namespace)?;
        bytes.boolean(origin == OriginPermission::CompleteHistory);
        bytes.raw(&approved_public_key);
        let authority_digest = format!("{:x}", Sha256::digest(bytes.finish()?));
        Ok(Self {
            scope: SourceScope {
                site_id: site_id.into(),
                group_id: group_id.into(),
                namespace: namespace.into(),
                authority_digest,
            },
            public_key: approved_public_key,
            origin,
        })
    }
    pub fn scope(&self) -> &SourceScope {
        &self.scope
    }
    /// 签名方与核验方使用同一版本化协议字节；调用此方法不表示获得信任或授权。
    pub fn source_message(&self, next_version: i64) -> Result<Vec<u8>, Error> {
        if next_version < 1 {
            return Err(Error::Invalid);
        }
        let mut frame = Frame::new(SOURCE_DOMAIN);
        frame.scope(&self.scope)?;
        frame.number(next_version);
        frame.boolean(true);
        frame.finish()
    }
    pub fn publication_message(
        &self,
        fact: &PublicationFact,
        claim: &PublicationClaim,
    ) -> Result<Vec<u8>, Error> {
        validate_fact(&self.scope, self.origin, fact, claim)?;
        let mut frame = Frame::new(EVENT_DOMAIN);
        frame.scope(&self.scope)?;
        frame.number(claim.source_version);
        frame.text(&fact.site_id)?;
        frame.text(&fact.group_id)?;
        frame.text(&fact.event_id)?;
        frame.number(fact.group_version);
        frame.number(fact.generation);
        frame.boolean(fact.before_listed);
        frame.boolean(fact.after_listed);
        frame.text(&fact.predecessor_kind)?;
        match &fact.predecessor {
            Some(id) => {
                frame.boolean(true);
                frame.text(id)?;
            }
            None => frame.boolean(false),
        }
        frame.number(fact.recorded_at.timestamp_micros());
        frame.text(&claim.event_id)?;
        frame.text(&claim.operation_digest)?;
        frame.text(&claim.evidence_digest)?;
        frame.number(claim.occurred_at.timestamp_micros());
        frame.boolean(claim.complete_from_origin);
        frame.finish()
    }
    pub fn source_authority<'a>(
        &'a self,
        next_version: i64,
        signature: &[u8],
    ) -> Result<SignedAuthority<'a>, Error> {
        self.source_message(next_version)?;
        Ok(SignedAuthority {
            publisher: self,
            proof: Proof::Source { next_version },
            signature: signature.try_into().map_err(|_| Error::Invalid)?,
        })
    }
    pub fn publication_authority<'a>(
        &'a self,
        signature: &[u8],
    ) -> Result<SignedAuthority<'a>, Error> {
        Ok(SignedAuthority {
            publisher: self,
            proof: Proof::Publication,
            signature: signature.try_into().map_err(|_| Error::Invalid)?,
        })
    }
    fn matches(&self, scope: &SourceScope) -> bool {
        validate_scope(scope).is_ok()
            && scope.site_id == self.scope.site_id
            && scope.group_id == self.scope.group_id
            && scope.namespace == self.scope.namespace
            && scope.authority_digest == self.scope.authority_digest
    }
    fn verify_signature(&self, message: &[u8], signature: &[u8; 64]) -> bool {
        let r: [u8; 32] = signature[..32].try_into().expect("固定签名长度");
        // ring执行Ed25519方程与规范S检查；额外拒绝非规范点及小阶公钥/R。
        canonical_non_small_order_point(&r)
            && UnparsedPublicKey::new(&ED25519, self.public_key)
                .verify(message, signature)
                .is_ok()
    }
}

enum Proof {
    Source { next_version: i64 },
    Publication,
}
/// 只保留本次签名的内存副本，不实现序列化或Debug，不写入发布账本。
pub struct SignedAuthority<'a> {
    publisher: &'a PinnedPublisher,
    proof: Proof,
    signature: [u8; 64],
}
impl PublicationAuthority for SignedAuthority<'_> {
    fn authorize_source_version(&self, scope: &SourceScope, next_version: i64) -> bool {
        if !self.publisher.matches(scope) {
            return false;
        }
        let Proof::Source {
            next_version: bound,
        } = &self.proof
        else {
            return false;
        };
        *bound == next_version
            && self
                .publisher
                .source_message(next_version)
                .is_ok_and(|m| self.publisher.verify_signature(&m, &self.signature))
    }
    fn verify(
        &self,
        scope: &SourceScope,
        fact: &PublicationFact,
        claim: &PublicationClaim,
    ) -> bool {
        matches!(self.proof, Proof::Publication)
            && self.publisher.matches(scope)
            && self
                .publisher
                .publication_message(fact, claim)
                .is_ok_and(|m| self.publisher.verify_signature(&m, &self.signature))
    }
}
fn validate_fact(
    scope: &SourceScope,
    origin: OriginPermission,
    fact: &PublicationFact,
    claim: &PublicationClaim,
) -> Result<(), Error> {
    if fact.site_id != scope.site_id
        || fact.group_id != scope.group_id
        || fact.event_id != claim.event_id
        || !key(&fact.event_id)
        || claim.source_version < 1
        || fact.group_version < 1
        || fact.generation < 1
        || fact.before_listed
        || !fact.after_listed
        || fact
            .predecessor
            .as_deref()
            .is_none_or(|p| !key(p) || p == fact.event_id)
        || !matches!(
            fact.predecessor_kind.as_str(),
            "tracking_started" | "legacy_state" | "unlisted"
        )
        || (fact.predecessor_kind == "tracking_started" && fact.generation != 1)
        || !digest(&claim.operation_digest)
        || !digest(&claim.evidence_digest)
        || !fact
            .recorded_at
            .timestamp_subsec_nanos()
            .is_multiple_of(1000)
        || !claim
            .occurred_at
            .timestamp_subsec_nanos()
            .is_multiple_of(1000)
        || (claim.complete_from_origin
            && (origin != OriginPermission::CompleteHistory
                || fact.predecessor_kind != "tracking_started"
                || fact.generation != 1))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
/// 每个可变长文本用u32大端长度+UTF-8原字节；有符号时间/代数用i64大端，布尔为单字节。
struct Frame(Vec<u8>);
impl Frame {
    fn new(domain: &[u8]) -> Self {
        Self(domain.into())
    }
    fn raw(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }
    fn text(&mut self, text: &str) -> Result<(), Error> {
        if text.len() > 256 {
            return Err(Error::Invalid);
        }
        self.raw(&(text.len() as u32).to_be_bytes());
        self.raw(text.as_bytes());
        Ok(())
    }
    fn number(&mut self, value: i64) {
        self.raw(&value.to_be_bytes());
    }
    fn boolean(&mut self, value: bool) {
        self.0.push(u8::from(value));
    }
    fn scope(&mut self, scope: &SourceScope) -> Result<(), Error> {
        self.text(&scope.site_id)?;
        self.text(&scope.group_id)?;
        self.text(&scope.namespace)?;
        self.text(&scope.authority_digest)
    }
    fn finish(self) -> Result<Vec<u8>, Error> {
        if self.0.len() > MAX_SIGNED_MESSAGE_BYTES {
            Err(Error::Invalid)
        } else {
            Ok(self.0)
        }
    }
}
fn canonical_non_small_order_point(encoded: &[u8; 32]) -> bool {
    // 压缩Edwards点以低255位编码y；先拒绝y>=2^255-19，再排除8阶扭点的5种y。
    let mut y = *encoded;
    y[31] &= 0x7f;
    let mut prime = [0xff; 32];
    prime[0] = 0xed;
    prime[31] = 0x7f;
    if y.iter().rev().cmp(prime.iter().rev()) != std::cmp::Ordering::Less {
        return false;
    }
    let mut one = [0; 32];
    one[0] = 1;
    let mut minus_one = prime;
    minus_one[0] -= 1;
    const ORDER_EIGHT_A: [u8; 32] = [
        0x26, 0xe8, 0x95, 0x8f, 0xc2, 0xb2, 0x27, 0xb0, 0x45, 0xc3, 0xf4, 0x89, 0xf2, 0xef, 0x98,
        0xf0, 0xd5, 0xdf, 0xac, 0x05, 0xd3, 0xc6, 0x33, 0x39, 0xb1, 0x38, 0x02, 0x88, 0x6d, 0x53,
        0xfc, 0x05,
    ];
    const ORDER_EIGHT_B: [u8; 32] = [
        0xc7, 0x17, 0x6a, 0x70, 0x3d, 0x4d, 0xd8, 0x4f, 0xba, 0x3c, 0x0b, 0x76, 0x0d, 0x10, 0x67,
        0x0f, 0x2a, 0x20, 0x53, 0xfa, 0x2c, 0x39, 0xcc, 0xc6, 0x4e, 0xc7, 0xfd, 0x77, 0x92, 0xac,
        0x03, 0x7a,
    ];
    ![[0; 32], one, minus_one, ORDER_EIGHT_A, ORDER_EIGHT_B].contains(&y)
}

#[cfg(test)]
mod tests;
