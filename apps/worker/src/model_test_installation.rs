//! 安装器仅提供两个受保护文件路径；默认路径不读取密钥、不创建真实试测执行器。
mod protected_file;

use api_manger_access::{
    Secret,
    credentials::{Credentials, KeyRing, Purpose, Reference, Scope, Validator, Verdict},
    postgres::PostgresStore,
};
use api_manger_quality::{
    ArtifactAdapters, HtmlAdapter, ImageAdapter, ModelBinding, QualityExecutor,
};
#[cfg(target_os = "linux")]
use api_manger_quality::{
    FingerprintRegistration, FingerprintRequestBudget, LocalFingerprintDetector,
    ReferenceRegistration, ReferenceWorkspace,
};
use api_manger_quality_jobs::{
    QualityJobs,
    artifacts::ArtifactPolicy,
    credentials::background::{
        ApprovedRegistration, RegisteredEndpoint, SchedulePermission, TrustedScheduler,
    },
    domain::Source,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use sqlx::PgPool;
#[cfg(target_os = "linux")]
use std::sync::Arc;
use std::{
    collections::HashSet,
    ffi::OsStr,
    future::Future,
    path::{Path, PathBuf},
    time::Duration,
};

const INVALID: &str = "MODEL_TEST_INSTALLATION_INVALID";
const REGISTRATIONS_FILE: &str = "API_MANGER_MODEL_TEST_REGISTRATIONS_FILE";
const KEYS_FILE: &str = "API_MANGER_MODEL_TEST_KEYS_FILE";
const MAX_REGISTRATION_BYTES: usize = 65536;
#[cfg(target_os = "linux")]
const MAX_FINGERPRINT_INPUT_BYTES: u64 = 64 * 1024 * 1024;

// 此类型保持二进制私有，不能作为 API 的反序列化入口或通用凭据服务。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    format: u8,
    maximum_concurrency: usize,
    registrations: Vec<Registration>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    instance_id: i64,
    upstream_target_id: i64,
    credential_id: i64,
    credential_version: i64,
    binding: ModelBinding,
    registration_version: i64,
    endpoint: String,
    actors: Vec<i64>,
    plan_key: String,
    plan_version_min: i64,
    plan_version_max: i64,
    allow_periodic: bool,
    expires_at: String,
    #[serde(default)]
    artifacts: ArtifactField,
    #[serde(default)]
    fingerprint: FingerprintField,
    #[serde(default, deserialize_with = "registered_bool")]
    chat_streaming: Option<bool>,
    #[serde(default, deserialize_with = "registered_bool")]
    chat_stream_usage: Option<bool>,
    #[serde(default, deserialize_with = "registered_bool")]
    chat_stream_logprobs: Option<bool>,
}

fn registered_bool<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(value).map(Some)
}

#[derive(Default)]
enum FingerprintField {
    #[default]
    Missing,
    Null,
    Value(Box<FingerprintConfig>),
}

impl<'de> Deserialize<'de> for FingerprintField {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = FingerprintField;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("null or an explicit fingerprint registration")
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(FingerprintField::Null)
            }
            fn visit_none<E>(self) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(FingerprintField::Null)
            }
            fn visit_some<D>(self, d: D) -> Result<Self::Value, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                FingerprintConfig::deserialize(d)
                    .map(Box::new)
                    .map(FingerprintField::Value)
            }
        }
        deserializer.deserialize_option(Visitor)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FingerprintConfig {
    license_approved: bool,
    workspace_path: String,
    reference_path: String,
    bank_sha256: String,
    detector_sha256: String,
    reference_version: String,
    binding: ModelBinding,
    plan_key: String,
    plan_version: i64,
    round: u32,
    expires_at: String,
    max_output_tokens: u32,
    token_ceiling: u64,
    cost_micros_cny: u64,
    billing_version: String,
}

#[derive(Default)]
enum ArtifactField {
    #[default]
    Missing,
    Null,
    Value(ArtifactRegistration),
}

impl<'de> Deserialize<'de> for ArtifactField {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct FieldVisitor;
        impl<'de> serde::de::Visitor<'de> for FieldVisitor {
            type Value = ArtifactField;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("null or an artifact registration object")
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(ArtifactField::Null)
            }
            fn visit_none<E>(self) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(ArtifactField::Null)
            }
            fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                ArtifactRegistration::deserialize(deserializer).map(ArtifactField::Value)
            }
        }
        deserializer.deserialize_option(FieldVisitor)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactRegistration {
    #[serde(default)]
    html: AdapterField,
    #[serde(default)]
    image: AdapterField,
    policy: ArtifactLimits,
}

#[derive(Default)]
enum AdapterField {
    #[default]
    Missing,
    Null,
    Value(String),
}

impl<'de> Deserialize<'de> for AdapterField {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct AdapterVisitor;
        impl<'de> serde::de::Visitor<'de> for AdapterVisitor {
            type Value = AdapterField;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("null or an artifact protocol name")
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(AdapterField::Null)
            }
            fn visit_none<E>(self) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(AdapterField::Null)
            }
            fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                String::deserialize(deserializer).map(AdapterField::Value)
            }
        }
        deserializer.deserialize_option(AdapterVisitor)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactLimits {
    maximum_bytes: i64,
    job_bytes: i64,
    instance_bytes: i64,
    retention_seconds: i64,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArtifactMode {
    Html,
    Image,
    HtmlAndImage,
}

struct Approved {
    registrations: Vec<ApprovedRegistration>,
    maximum_concurrency: usize,
    earliest_expiration: DateTime<Utc>,
    earliest_fingerprint_expiration: Option<DateTime<Utc>>,
    #[cfg(test)]
    artifact_modes: Vec<Option<ArtifactMode>>,
    #[cfg(test)]
    bindings: Vec<ModelBinding>,
}

fn exact_text(value: &str, maximum: usize) -> bool {
    !value.is_empty()
        && value.len() <= maximum
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
fn load_fingerprint(
    config: FingerprintConfig,
    binding: &ModelBinding,
    plan_key: &str,
    plan_version_min: i64,
    plan_version_max: i64,
    registration_expiration: DateTime<Utc>,
    total_bytes: &mut u64,
    workspaces: &mut HashSet<PathBuf>,
) -> Result<(api_manger_quality::FingerprintRegistration, DateTime<Utc>), &'static str> {
    let (expires, workspace_path, reference_path) = validate_fingerprint_config(
        &config,
        binding,
        plan_key,
        plan_version_min,
        plan_version_max,
        registration_expiration,
        Utc::now(),
    )?;
    if !workspaces.insert(workspace_path.clone()) {
        return Err(INVALID);
    }
    let workspace_handle =
        api_manger_runtime::protected_file::open_private_external_directory(&workspace_path)
            .map_err(|_| INVALID)?;
    let workspace =
        ReferenceWorkspace::from_opened_private(workspace_handle).map_err(|_| INVALID)?;
    let bank_file = api_manger_runtime::protected_file::open_external_file(
        &reference_path.join("unified_bank.json"),
        16 * 1024 * 1024,
    )
    .map_err(|_| INVALID)?;
    let detector_file = api_manger_runtime::protected_file::open_external_file(
        &reference_path.join("shared_detector.bin"),
        16 * 1024 * 1024,
    )
    .map_err(|_| INVALID)?;
    let sizes = [
        bank_file.metadata().map_err(|_| INVALID)?.len(),
        detector_file.metadata().map_err(|_| INVALID)?.len(),
    ];
    let combined = sizes[0].checked_add(sizes[1]).ok_or(INVALID)?;
    *total_bytes = total_bytes.checked_add(combined).ok_or(INVALID)?;
    if *total_bytes > MAX_FINGERPRINT_INPUT_BYTES {
        return Err(INVALID);
    }
    let reference = ReferenceRegistration {
        path: reference_path.to_path_buf(),
        bank_sha256: config.bank_sha256,
        detector_sha256: config.detector_sha256,
        version: config.reference_version,
        license_approved: true,
    };
    let detector = Arc::new(
        LocalFingerprintDetector::load_from_opened_files(
            reference,
            &workspace,
            bank_file,
            detector_file,
        )
        .map_err(|_| INVALID)?,
    );
    if expires <= Utc::now() {
        return Err(INVALID);
    }
    let expires_at_ms = u64::try_from(expires.timestamp_millis()).map_err(|_| INVALID)?;
    let registration = FingerprintRegistration::trusted(
        detector,
        config.binding,
        config.plan_key,
        config.plan_version.to_string(),
        config.round,
        expires_at_ms,
        config.max_output_tokens,
        FingerprintRequestBudget {
            token_ceiling: config.token_ceiling,
            cost_micros_cny: config.cost_micros_cny,
            billing_version: config.billing_version,
        },
    )
    .map_err(|_| INVALID)?;
    Ok((registration, expires))
}

fn validate_fingerprint_config(
    config: &FingerprintConfig,
    binding: &ModelBinding,
    plan_key: &str,
    plan_version_min: i64,
    plan_version_max: i64,
    registration_expiration: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(DateTime<Utc>, PathBuf, PathBuf), &'static str> {
    if !config.license_approved
        || &config.binding != binding
        || config.plan_key != plan_key
        || config.plan_version < plan_version_min
        || config.plan_version > plan_version_max
        || !config.expires_at.ends_with('Z')
        || !valid_sha256(&config.bank_sha256)
        || !valid_sha256(&config.detector_sha256)
        || !safe_identifier(&config.reference_version)
        || !safe_identifier(&config.plan_key)
        || !safe_identifier(&config.billing_version)
        || !(1..=20).contains(&config.round)
        || !(1328..=2048).contains(&config.max_output_tokens)
        || config.token_ceiling == 0
        || config.cost_micros_cny == 0
    {
        return Err(INVALID);
    }
    let expires = DateTime::parse_from_rfc3339(&config.expires_at)
        .map_err(|_| INVALID)?
        .with_timezone(&Utc);
    if expires <= now || expires > registration_expiration {
        return Err(INVALID);
    }
    let workspace = protected_path(&config.workspace_path)?;
    let reference = protected_path(&config.reference_path)?;
    if workspace == reference
        || workspace.starts_with(reference)
        || reference.starts_with(workspace)
    {
        return Err(INVALID);
    }
    Ok((expires, workspace.to_path_buf(), reference.to_path_buf()))
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn safe_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_./:".contains(&byte))
}

fn decode_document(bytes: &[u8]) -> Result<Document, &'static str> {
    if bytes.is_empty() || bytes.len() > MAX_REGISTRATION_BYTES {
        return Err(INVALID);
    }
    let document: Document = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if !(1..=3).contains(&document.format)
        || !(1..=8).contains(&document.maximum_concurrency)
        || document.registrations.is_empty()
        || document.registrations.len() > 64
        || document.registrations.iter().any(|entry| {
            (document.format == 1 && entry.chat_streaming.is_some())
                || (entry.chat_streaming != Some(true)
                    && (entry.chat_stream_usage.is_some() || entry.chat_stream_logprobs.is_some()))
        })
        || (document.format == 3
            && !document
                .registrations
                .iter()
                .any(|entry| matches!(&entry.fingerprint, FingerprintField::Value(_))))
    {
        return Err(INVALID);
    }
    Ok(document)
}

#[cfg(not(target_os = "linux"))]
#[allow(clippy::too_many_arguments)]
fn load_fingerprint(
    _: FingerprintConfig,
    _: &ModelBinding,
    _: &str,
    _: i64,
    _: i64,
    _: DateTime<Utc>,
    _: &mut u64,
    _: &mut HashSet<PathBuf>,
) -> Result<(api_manger_quality::FingerprintRegistration, DateTime<Utc>), &'static str> {
    Err(INVALID)
}

fn protected_path(value: &str) -> Result<&Path, &'static str> {
    if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
        return Err(INVALID);
    }
    let path = Path::new(value);
    let parsed =
        api_manger_runtime::protected_file::parse_path(path.as_os_str()).map_err(|_| INVALID)?;
    if parsed.to_string_lossy() != value {
        return Err(INVALID);
    }
    Ok(parsed)
}

fn parse_registrations(bytes: &[u8], now: DateTime<Utc>) -> Result<Approved, &'static str> {
    // 直接反序列化到封闭结构：重复键与所有嵌套多余字段均拒绝。
    let document = decode_document(bytes)?;
    let mut seen = HashSet::new();
    let mut registrations = Vec::with_capacity(document.registrations.len());
    let mut earliest_expiration = DateTime::<Utc>::MAX_UTC;
    let mut earliest_fingerprint_expiration: Option<DateTime<Utc>> = None;
    #[cfg(test)]
    let mut artifact_modes = Vec::with_capacity(document.registrations.len());
    #[cfg(test)]
    let mut bindings = Vec::with_capacity(document.registrations.len());
    let mut has_artifact_registration = false;
    let mut total_fingerprint_bytes = 0u64;
    let mut fingerprint_workspaces = HashSet::new();
    let mut has_fingerprint_registration = false;
    for r in document.registrations {
        if !seen.insert((r.plan_key.clone(), r.binding.line_id.clone()))
            || !exact_text(&r.plan_key, 200)
            || ![
                &r.binding.line_id,
                &r.binding.group_id,
                &r.binding.request_model,
                &r.binding.expected_model,
                &r.binding.mapping_version,
            ]
            .iter()
            .all(|value| exact_text(value, 200))
            || !exact_text(&r.endpoint, 2048)
            || r.actors.len() > 64
            || !r.expires_at.ends_with('Z')
        {
            return Err(INVALID);
        }
        let expires = DateTime::parse_from_rfc3339(&r.expires_at)
            .map_err(|_| INVALID)?
            .with_timezone(&Utc);
        if expires <= now {
            return Err(INVALID);
        }
        earliest_expiration = earliest_expiration.min(expires);
        let url = url::Url::parse(&r.endpoint).map_err(|_| INVALID)?;
        if url.as_str() != r.endpoint {
            // 不接受解析器静默修复的反斜线、点段、主机别名或空白。
            return Err(INVALID);
        }
        let scope = Scope {
            instance_id: r.instance_id,
            upstream_target_id: Some(r.upstream_target_id),
        };
        let binding = r.binding;
        let mut endpoint = RegisteredEndpoint::trusted(
            scope,
            binding.clone(),
            r.registration_version,
            Source::AuthorizedTrial,
            r.endpoint,
        )
        .map_err(|_| INVALID)?;
        let (mut endpoint, _html_enabled, _image_enabled) = match (document.format, r.artifacts) {
            (1, ArtifactField::Missing) => (endpoint, false, false),
            // Format 1 是冻结的纯文本合同；即使显式 null 也不接受作品字段。
            (1, _) => return Err(INVALID),
            (2, ArtifactField::Missing) => (endpoint, false, false),
            // null 不是明确许可，不能与省略字段等价。
            (2, ArtifactField::Null) => return Err(INVALID),
            (2, ArtifactField::Value(artifacts)) => {
                let html = match artifacts.html {
                    AdapterField::Missing => None,
                    AdapterField::Null => return Err(INVALID),
                    AdapterField::Value(protocol) if protocol == "chat_completions_v1" => {
                        Some(HtmlAdapter::ChatCompletionsV1)
                    }
                    AdapterField::Value(_) => return Err(INVALID),
                };
                let image = match artifacts.image {
                    AdapterField::Missing => None,
                    AdapterField::Null => return Err(INVALID),
                    AdapterField::Value(protocol)
                        if protocol == "images_generate_base64_png_v1" =>
                    {
                        Some(ImageAdapter::ImagesGenerateBase64PngV1)
                    }
                    AdapterField::Value(protocol)
                        if protocol == "images_generate_base64_png_stream_v1" =>
                    {
                        Some(ImageAdapter::ImagesGenerateBase64PngStreamV1)
                    }
                    AdapterField::Value(_) => return Err(INVALID),
                };
                let html_enabled = html.is_some();
                let image_enabled = image.is_some();
                if !html_enabled && !image_enabled {
                    return Err(INVALID);
                }
                let policy = ArtifactPolicy::bounded(
                    artifacts.policy.maximum_bytes,
                    artifacts.policy.job_bytes,
                    artifacts.policy.instance_bytes,
                    artifacts.policy.retention_seconds,
                )
                .map_err(|_| INVALID)?;
                let endpoint = endpoint
                    .register_artifacts(ArtifactAdapters { html, image }, policy)
                    .map_err(|_| INVALID)?;
                has_artifact_registration = true;
                (endpoint, html_enabled, image_enabled)
            }
            (3, ArtifactField::Missing) => (endpoint, false, false),
            (3, ArtifactField::Null) => return Err(INVALID),
            (3, ArtifactField::Value(artifacts)) => {
                let html = match artifacts.html {
                    AdapterField::Missing => None,
                    AdapterField::Null => return Err(INVALID),
                    AdapterField::Value(protocol) if protocol == "chat_completions_v1" => {
                        Some(HtmlAdapter::ChatCompletionsV1)
                    }
                    AdapterField::Value(_) => return Err(INVALID),
                };
                let image = match artifacts.image {
                    AdapterField::Missing => None,
                    AdapterField::Null => return Err(INVALID),
                    AdapterField::Value(protocol)
                        if protocol == "images_generate_base64_png_v1" =>
                    {
                        Some(ImageAdapter::ImagesGenerateBase64PngV1)
                    }
                    AdapterField::Value(protocol)
                        if protocol == "images_generate_base64_png_stream_v1" =>
                    {
                        Some(ImageAdapter::ImagesGenerateBase64PngStreamV1)
                    }
                    AdapterField::Value(_) => return Err(INVALID),
                };
                if html.is_none() && image.is_none() {
                    return Err(INVALID);
                }
                let policy = ArtifactPolicy::bounded(
                    artifacts.policy.maximum_bytes,
                    artifacts.policy.job_bytes,
                    artifacts.policy.instance_bytes,
                    artifacts.policy.retention_seconds,
                )
                .map_err(|_| INVALID)?;
                endpoint = endpoint
                    .register_artifacts(ArtifactAdapters { html, image }, policy)
                    .map_err(|_| INVALID)?;
                has_artifact_registration = true;
                (endpoint, html.is_some(), image.is_some())
            }
            _ => return Err(INVALID),
        };
        if r.chat_streaming == Some(true) {
            endpoint = endpoint.register_chat_streaming(
                r.chat_stream_usage.unwrap_or(true),
                r.chat_stream_logprobs.unwrap_or(false),
            );
        }
        let fingerprint = match (document.format, r.fingerprint) {
            (1 | 2, FingerprintField::Missing) => None,
            (1 | 2, _) => return Err(INVALID),
            (3, FingerprintField::Missing) => None,
            (3, FingerprintField::Null) => return Err(INVALID),
            (3, FingerprintField::Value(config)) => {
                let (fingerprint, expires) = load_fingerprint(
                    *config,
                    &binding,
                    &r.plan_key,
                    r.plan_version_min,
                    r.plan_version_max,
                    expires,
                    &mut total_fingerprint_bytes,
                    &mut fingerprint_workspaces,
                )?;
                earliest_fingerprint_expiration = Some(
                    earliest_fingerprint_expiration
                        .map_or(expires, |earliest| earliest.min(expires)),
                );
                has_fingerprint_registration = true;
                Some(fingerprint)
            }
            _ => return Err(INVALID),
        };
        if let Some(fingerprint) = fingerprint {
            endpoint = endpoint
                .register_fingerprint(fingerprint)
                .map_err(|_| INVALID)?;
        }
        let registration = ApprovedRegistration::new(
            endpoint,
            Reference {
                id: r.credential_id,
                purpose: Purpose::ModelTest,
                scope,
                version: r.credential_version,
            },
            SchedulePermission {
                actors: r.actors,
                plan_key: r.plan_key,
                plan_versions: r.plan_version_min..=r.plan_version_max,
                expires_at: expires,
                allow_periodic: r.allow_periodic,
            },
        )
        .map_err(|_| INVALID)?;
        registrations.push(registration);
        #[cfg(test)]
        {
            artifact_modes.push(match (_html_enabled, _image_enabled) {
                (true, true) => Some(ArtifactMode::HtmlAndImage),
                (true, false) => Some(ArtifactMode::Html),
                (false, true) => Some(ArtifactMode::Image),
                (false, false) => None,
            });
            bindings.push(binding);
        }
    }
    if document.format == 2 && !has_artifact_registration {
        return Err(INVALID);
    }
    if document.format == 3 && !has_fingerprint_registration {
        return Err(INVALID);
    }
    Ok(Approved {
        registrations,
        maximum_concurrency: document.maximum_concurrency,
        earliest_expiration,
        earliest_fingerprint_expiration,
        #[cfg(test)]
        artifact_modes,
        #[cfg(test)]
        bindings,
    })
}

struct Prepared {
    approved: Approved,
    keys: KeyRing,
}

pub(super) struct Installation(Option<Prepared>);

impl Installation {
    fn load(
        registrations: Option<&OsStr>,
        keys: Option<&OsStr>,
        loader: impl FnOnce(&Path, &Path) -> Result<Prepared, &'static str>,
    ) -> Result<Self, &'static str> {
        match (registrations, keys) {
            (None, None) => Ok(Self(None)),
            (Some(registrations), Some(keys)) => {
                let registrations = protected_file::parse_path(registrations)?;
                let keys = protected_file::parse_path(keys)?;
                if registrations == keys {
                    return Err(INVALID);
                }
                loader(registrations, keys).map(|prepared| Self(Some(prepared)))
            }
            _ => Err(INVALID),
        }
    }

    pub(super) fn from_env() -> Result<Self, &'static str> {
        Self::load(
            std::env::var_os(REGISTRATIONS_FILE).as_deref(),
            std::env::var_os(KEYS_FILE).as_deref(),
            protected_file::load,
        )
    }

    pub(super) fn assemble(self, pool: PgPool) -> Result<QualityWorker, &'static str> {
        let jobs = QualityJobs::worker(pool.clone());
        match self.0 {
            None => Ok(QualityWorker::Unconfigured(jobs)),
            Some(Prepared { approved, keys }) => {
                // 读取 key ring 和启动准备消耗的时间不能把到期模板变成已装配。
                if approved.earliest_expiration <= Utc::now() {
                    return Err(INVALID);
                }
                if approved
                    .earliest_fingerprint_expiration
                    .is_some_and(|deadline| deadline <= Utc::now())
                {
                    return Err(INVALID);
                }
                let credentials = Credentials::new(
                    PostgresStore::new(pool),
                    keys,
                    DenyValidation,
                    Duration::from_secs(1),
                )
                .map_err(|_| INVALID)?;
                let executor =
                    QualityExecutor::new(approved.maximum_concurrency).map_err(|_| INVALID)?;
                let scheduler =
                    TrustedScheduler::new(jobs, approved.registrations, credentials, executor)
                        .map_err(|_| INVALID)?;
                Ok(QualityWorker::Trusted(Box::new(scheduler)))
            }
        }
    }
}

// 此宿主仅沿已有 ModelTest 委托取用链读取已保存引用；不验证、录入或轮换任何凭据。
pub(super) struct DenyValidation;
impl Validator for DenyValidation {
    async fn validate(&self, _: Scope, _: Purpose, _: &Secret) -> Verdict {
        Verdict::Rejected
    }
}

pub(super) enum QualityWorker {
    Unconfigured(QualityJobs),
    Trusted(Box<TrustedScheduler<PostgresStore, DenyValidation>>),
}
impl QualityWorker {
    pub(super) async fn run(self, shutdown: impl Future<Output = ()>) {
        match self {
            Self::Unconfigured(jobs) => api_manger_quality_jobs::worker::run(jobs, shutdown).await,
            Self::Trusted(scheduler) => {
                api_manger_quality_jobs::worker::run_trusted(*scheduler, shutdown).await
            }
        }
    }
}

#[cfg(test)]
mod tests;
