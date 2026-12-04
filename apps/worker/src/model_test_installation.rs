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
use std::{collections::HashSet, ffi::OsStr, future::Future, path::Path, time::Duration};

const INVALID: &str = "MODEL_TEST_INSTALLATION_INVALID";
const REGISTRATIONS_FILE: &str = "API_MANGER_MODEL_TEST_REGISTRATIONS_FILE";
const KEYS_FILE: &str = "API_MANGER_MODEL_TEST_KEYS_FILE";
const MAX_REGISTRATION_BYTES: usize = 65536;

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

fn parse_registrations(bytes: &[u8], now: DateTime<Utc>) -> Result<Approved, &'static str> {
    if bytes.is_empty() || bytes.len() > MAX_REGISTRATION_BYTES {
        return Err(INVALID);
    }
    // 直接反序列化到封闭结构：重复键与所有嵌套多余字段均拒绝。
    let document: Document = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if !(1..=2).contains(&document.format)
        || !(1..=8).contains(&document.maximum_concurrency)
        || document.registrations.is_empty()
        || document.registrations.len() > 64
    {
        return Err(INVALID);
    }
    let mut seen = HashSet::new();
    let mut registrations = Vec::with_capacity(document.registrations.len());
    let mut earliest_expiration = DateTime::<Utc>::MAX_UTC;
    #[cfg(test)]
    let mut artifact_modes = Vec::with_capacity(document.registrations.len());
    #[cfg(test)]
    let mut bindings = Vec::with_capacity(document.registrations.len());
    let mut has_artifact_registration = false;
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
        let endpoint = RegisteredEndpoint::trusted(
            scope,
            binding.clone(),
            r.registration_version,
            Source::AuthorizedTrial,
            r.endpoint,
        )
        .map_err(|_| INVALID)?;
        let (endpoint, _html_enabled, _image_enabled) = match (document.format, r.artifacts) {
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
            _ => return Err(INVALID),
        };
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
    Ok(Approved {
        registrations,
        maximum_concurrency: document.maximum_concurrency,
        earliest_expiration,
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
