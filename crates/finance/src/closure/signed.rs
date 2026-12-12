//! 仅可信宿主安装逐来源公钥；回执不携带公钥、许可或登记选择器。
use super::{
    Error, Material, NativeExtent, NativeStatement, NativeStatementVerifier, SealProof, Side,
    digest, field, number, valid_digest,
};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const SCHEMA: &str = "finance.native.source-signature.v1";
const DOMAIN: &[u8] = b"api-manger/finance/native-source-signature/v1\0";
pub const MAX_MESSAGE_BYTES: usize = 2048;
const MAX_REGISTRATION_BYTES: usize = 131072;

/// 不实现反序列化；来源许可和空侧许可由独立受信安装者决定。
pub struct TrustedSource {
    namespace: String,
    side: Side,
    public_key: [u8; 32],
    allow_empty: bool,
}
impl TrustedSource {
    pub fn install(
        namespace: &str,
        side: Side,
        approved_public_key: [u8; 32],
        independently_allow_empty: bool,
    ) -> Result<Self, Error> {
        if !key(namespace) || !canonical_non_small_order_point(&approved_public_key) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            namespace: namespace.into(),
            side,
            public_key: approved_public_key,
            allow_empty: independently_allow_empty,
        })
    }
}

/// 同一批回执独立于信任表，只保存当前调用的64字节签名；不实现Debug或序列化。
pub struct SourceSignature {
    namespace: String,
    side: Side,
    signature: [u8; 64],
}
impl SourceSignature {
    pub fn new(namespace: &str, side: Side, signature: &[u8]) -> Result<Self, Error> {
        if !key(namespace) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            namespace: namespace.into(),
            side,
            signature: signature.try_into().map_err(|_| Error::Invalid)?,
        })
    }
}

/// 宿主必须独立批准原生登记全文及版本，不能从待验签调用包自动安装。
/// 无文件、网络、配置读取及私钥，不支持发现公钥或把供应商公钥当作商业许可。
pub struct PinnedSources {
    target_key: String,
    registration_digest: String,
    sources: Vec<TrustedSource>,
}
impl PinnedSources {
    pub fn install(
        target_key: &str,
        approved_registration: &Value,
        approved_sources: Vec<TrustedSource>,
    ) -> Result<Self, Error> {
        if !key(target_key) || approved_sources.len() < 2 || approved_sources.len() > 8 {
            return Err(Error::Invalid);
        }
        validate_registration(approved_registration, target_key)?;
        // 同名跨侧不推断身份，要求安装者提供可独立区分的来源命名空间。
        let mut namespaces = BTreeSet::new();
        let mut public_keys = BTreeSet::new();
        for source in &approved_sources {
            if !namespaces.insert(&source.namespace) || !public_keys.insert(source.public_key) {
                return Err(Error::Invalid);
            }
        }
        if !approved_sources.iter().any(|s| s.side == Side::Downstream)
            || !approved_sources.iter().any(|s| s.side == Side::Upstream)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            target_key: target_key.into(),
            registration_digest: registration_digest(approved_registration)?,
            sources: approved_sources,
        })
    }

    /// schema未知即拒绝；签名集合必须与宿主固定表一一对应，不能增补信任。
    pub fn receipt(
        self: std::sync::Arc<Self>,
        schema: &str,
        signatures: Vec<SourceSignature>,
    ) -> Result<SignedStatements, Error> {
        if schema != SCHEMA || signatures.len() != self.sources.len() {
            return Err(Error::Invalid);
        }
        let mut seen = BTreeSet::new();
        for signature in &signatures {
            if !seen.insert((&signature.namespace, &signature.side))
                || !self
                    .sources
                    .iter()
                    .any(|s| s.namespace == signature.namespace && s.side == signature.side)
            {
                return Err(Error::Denied);
            }
        }
        Ok(SignedStatements {
            pins: self,
            signatures,
        })
    }
}

pub struct SignedStatements {
    pins: std::sync::Arc<PinnedSources>,
    signatures: Vec<SourceSignature>,
}
impl NativeStatementVerifier for SignedStatements {
    fn verifier_id(&self) -> &str {
        "native_ed25519_sources_v1"
    }
    fn verify(&self, material: &Material, proof: &SealProof) -> Result<(), Error> {
        validate(material, proof)?;
        if material.target_key != self.pins.target_key
            || registration_digest(&material.registration)? != self.pins.registration_digest
            || material.sources.len() != self.pins.sources.len()
        {
            return Err(Error::Denied);
        }
        for statement in &proof.statements {
            let source = self
                .pins
                .sources
                .iter()
                .find(|s| {
                    s.namespace == statement.source.namespace && s.side == statement.source.side
                })
                .ok_or(Error::Denied)?;
            if statement.extent == NativeExtent::ExplicitlyEmpty && !source.allow_empty {
                return Err(Error::Denied);
            }
            let signature = self
                .signatures
                .iter()
                .find(|s| s.namespace == source.namespace && s.side == source.side)
                .ok_or(Error::Denied)?;
            let message = message_unchecked(material, proof, statement)?;
            let r: [u8; 32] = signature.signature[..32]
                .try_into()
                .map_err(|_| Error::Denied)?;
            if !canonical_non_small_order_point(&r) {
                return Err(Error::Denied);
            }
            UnparsedPublicKey::new(&ED25519, source.public_key)
                .verify(&message, &signature.signature)
                .map_err(|_| Error::Denied)?;
        }
        Ok(())
    }
}

/// 原生签署方使用的公开字节合同，不授予信任；生产材料只可由现有数据库事务重建。
pub fn signing_message(
    material: &Material,
    proof: &SealProof,
    namespace: &str,
    side: &Side,
) -> Result<Vec<u8>, Error> {
    validate(material, proof)?;
    let statement = proof
        .statements
        .iter()
        .find(|s| s.source.namespace == namespace && &s.source.side == side)
        .ok_or(Error::Invalid)?;
    message_unchecked(material, proof, statement)
}
fn validate(material: &Material, proof: &SealProof) -> Result<(), Error> {
    if !key(&material.target_key)
        || field(&material.registration, "target_key")? != material.target_key
        || field(&material.registration, "provenance")? != "observed"
        || number(&material.registration, "registration_revision")? < 1
        || material.sources.len() < 2
        || material.sources.len() > 8
        || proof.statements.len() != material.sources.len()
        || !valid_digest(&material.snapshot_digest)
        || proof.snapshot_digest != material.snapshot_digest
        || !key(&proof.seal_key)
        || proof.expires_at <= 0
    {
        return Err(Error::Invalid);
    }
    let mut sources = BTreeSet::new();
    let mut sides = BTreeSet::new();
    for source in &material.sources {
        if !key(&source.namespace)
            || !valid_digest(&source.records_digest)
            || source.record_count > 5000
            || !sources.insert(&source.namespace)
        {
            return Err(Error::Invalid);
        }
        sides.insert(&source.side);
    }
    if sides.len() != 2
        || material
            .sources
            .windows(2)
            .any(|pair| pair[0].namespace >= pair[1].namespace)
        || proof
            .statements
            .iter()
            .zip(&material.sources)
            .any(|(statement, source)| &statement.source != source)
    {
        return Err(Error::Invalid);
    }
    validate_registration(&material.registration, &material.target_key)?;
    let mut grouped: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
    let mut encoded_bytes = 0usize;
    for record in &material.records {
        encoded_bytes = encoded_bytes
            .checked_add(
                serde_json::to_vec(record)
                    .map_err(|_| Error::Invalid)?
                    .len(),
            )
            .ok_or(Error::Limit)?;
        if encoded_bytes > 2 * 1024 * 1024 {
            return Err(Error::Limit);
        }
        let object = record.as_object().ok_or(Error::Invalid)?;
        if object.len() != 5
            || !["source", "key", "kind", "occurred_at", "payload"]
                .iter()
                .all(|key| object.contains_key(*key))
        {
            return Err(Error::Invalid);
        }
        let namespace = field(record, "source")?;
        let key = field(record, "key")?;
        if !key.starts_with("Downstream:") && !key.starts_with("Upstream:") {
            return Err(Error::Invalid);
        }
        grouped.entry(namespace).or_default().push(record);
    }
    for source in &material.sources {
        let records = grouped
            .get(source.namespace.as_str())
            .cloned()
            .unwrap_or_default();
        if records.len() != source.record_count
            || digest(&serde_json::json!(records))? != source.records_digest
        {
            return Err(Error::Invalid);
        }
        let expected_prefix = match source.side {
            Side::Downstream => "Downstream:",
            Side::Upstream => "Upstream:",
        };
        if records.iter().any(|record| {
            field(record, "key").map_or(true, |key| !key.starts_with(expected_prefix))
        }) {
            return Err(Error::Invalid);
        }
    }
    if grouped.keys().any(|namespace| {
        !material
            .sources
            .iter()
            .any(|source| source.namespace.as_str() == *namespace)
    }) {
        return Err(Error::Invalid);
    }
    let mut seen = BTreeSet::new();
    let mut identities = BTreeSet::new();
    for statement in &proof.statements {
        if !material.sources.contains(&statement.source)
            || !seen.insert(&statement.source.namespace)
            || !valid_digest(&statement.statement_identity_digest)
            || !valid_digest(&statement.statement_evidence_digest)
            || !identities.insert(&statement.statement_identity_digest)
            || matches!(
                (&statement.extent, statement.source.record_count),
                (NativeExtent::CompleteRecords, 0) | (NativeExtent::ExplicitlyEmpty, 1..)
            )
            || (statement.extent == NativeExtent::ExplicitlyEmpty
                && statement.source.records_digest != digest(&serde_json::json!([]))?)
        {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}
fn validate_registration(registration: &Value, target: &str) -> Result<(), Error> {
    for field_name in [
        "ledger_instance_id",
        "channel_id",
        "group_id",
        "requested_model",
        "upstream_model",
        "purpose",
        "billing_unit",
        "currency",
    ] {
        let value = field(registration, field_name)?;
        let maximum = match field_name {
            "requested_model" | "upstream_model" => 256,
            "purpose" => 80,
            _ => 160,
        };
        if value.is_empty() || value.len() > maximum || value.chars().any(char::is_control) {
            return Err(Error::Invalid);
        }
    }
    if field(registration, "target_key")? != target
        || field(registration, "provenance")? != "observed"
        || number(registration, "instance_id")? < 1
        || number(registration, "binding_generation")? < 1
        || number(registration, "registration_revision")? < 1
        || number(registration, "period_end")? <= number(registration, "period_start")?
        || !(1..=86400).contains(&number(registration, "max_age_seconds")?)
        || !matches!(
            field(registration, "billing_unit")?,
            "million_tokens" | "image"
        )
        || field(registration, "currency")?.len() != 3
        || !field(registration, "currency")?
            .bytes()
            .all(|b| b.is_ascii_uppercase())
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
fn registration_digest(value: &Value) -> Result<String, Error> {
    // 先有界遍历，防止公开签名构造器对超深或超大调用数据递归/分配失控。
    fn bounded(value: &Value, depth: usize, budget: &mut usize) -> Result<(), Error> {
        if depth > 32 {
            return Err(Error::Limit);
        }
        let cost = match value {
            Value::String(s) => s.len().checked_add(2).ok_or(Error::Limit)?,
            Value::Object(map) => map.keys().try_fold(2usize, |sum, key| {
                sum.checked_add(key.len())
                    .and_then(|n| n.checked_add(4))
                    .ok_or(Error::Limit)
            })?,
            _ => 32,
        };
        *budget = (*budget).checked_sub(cost).ok_or(Error::Limit)?;
        match value {
            Value::Object(map) => {
                for v in map.values() {
                    bounded(v, depth + 1, budget)?;
                }
            }
            Value::Array(items) => {
                for v in items {
                    bounded(v, depth + 1, budget)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut budget = MAX_REGISTRATION_BYTES;
    bounded(value, 0, &mut budget)?;
    let bytes = serde_json::to_vec(value).map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX_REGISTRATION_BYTES {
        return Err(Error::Limit);
    }
    digest(value)
}
fn message_unchecked(
    material: &Material,
    proof: &SealProof,
    statement: &NativeStatement,
) -> Result<Vec<u8>, Error> {
    let mut bytes = DOMAIN.to_vec();
    for text in [
        material.target_key.as_str(),
        &registration_digest(&material.registration)?,
        &material.snapshot_digest,
        &proof.seal_key,
    ] {
        text_field(&mut bytes, text);
    }
    bytes.extend_from_slice(&proof.expires_at.to_be_bytes());
    text_field(&mut bytes, &statement.source.namespace);
    bytes.push(match &statement.source.side {
        Side::Downstream => 0,
        Side::Upstream => 1,
    });
    bytes.extend_from_slice(&(statement.source.record_count as u64).to_be_bytes());
    text_field(&mut bytes, &statement.source.records_digest);
    text_field(&mut bytes, &statement.statement_identity_digest);
    text_field(&mut bytes, &statement.statement_evidence_digest);
    bytes.push(match &statement.extent {
        NativeExtent::CompleteRecords => 0,
        NativeExtent::ExplicitlyEmpty => 1,
    });
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(Error::Limit);
    }
    Ok(bytes)
}
fn text_field(bytes: &mut Vec<u8>, text: &str) {
    bytes.extend_from_slice(&(text.len() as u32).to_be_bytes());
    bytes.extend_from_slice(text.as_bytes());
}
fn key(text: &str) -> bool {
    !text.is_empty() && text.len() <= 160 && !text.chars().any(char::is_control)
}
/// 只做编码规范性和小阶拒绝；曲线方程、S标量和签名方程全部交给ring。
fn canonical_non_small_order_point(encoded: &[u8; 32]) -> bool {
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
