//! 固定 NewAPI-Mao 16e54faa 的只读协议。输出只有观察数据，不能创建许可或保护证据。
//! 端点及凭据只由后续可信客户端持有；此处没有 URL、授权头或实例身份参数。

use std::io::Read;

use serde::Deserialize;
use sha2::{Digest, Sha256};

pub use crate::newapi_dto::{BackfillMetadata, BackfillStatus, Metadata, WindowMetrics};

pub const SOURCE_COMMIT: &str = "16e54faa7cd9f00bbdba719dffd18f9e55a32d9a";
pub const MAX_RESPONSE_BYTES: usize = 65_536;
pub const MAX_FIELD_BYTES: usize = 512;
pub const REQUEST_TIMEOUT_SECONDS: u64 = 10;
const ROUTE: &str = "/api/channel-analytics/stability";

/// 安全原因码不携带服务端正文、身份、URL 或底层错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    InvalidTarget,
    UnrepresentableGroup,
    InvalidWindow,
    Disabled,
    Transport,
    Timeout,
    Unauthorized,
    Forbidden,
    RedirectRejected,
    HttpStatus(u16),
    RemoteRejected,
    TooLarge,
    FieldTooLarge,
    Truncated,
    Malformed,
    MissingData,
    Ambiguous,
    TargetMismatch,
    WindowMismatch,
    InvalidMetrics,
}

/// 不实现 Deserialize/Debug，不能把浏览器字段当成可信绑定或泄漏请求身份。
#[derive(Clone)]
pub struct StabilityRequest {
    channel_id: u64,
    group: String,
    requested_hash: String,
    upstream_hash: String,
    bucket_level: String,
    bucket_seconds: u64,
    start: u64,
    end: u64,
}

impl StabilityRequest {
    /// 模型按完整 UTF-8 原文计算哈希，逗号、大小写和空格均不归一化。
    /// groups 在服务端 URL 解码后仍按逗号切分，因此无法无损表达的组必须拒绝。
    pub fn new(
        channel_id: u64,
        group: &str,
        requested_model: &str,
        upstream_model: &str,
        bucket: (&str, u64),
        window: crate::Window,
        trusted_now: u64,
    ) -> Result<Self, ReadError> {
        if channel_id == 0
            || channel_id > i32::MAX as u64
            || [group, requested_model, upstream_model].iter().any(|v| {
                v.is_empty() || v.len() > MAX_FIELD_BYTES || v.chars().any(char::is_control)
            })
        {
            return Err(ReadError::InvalidTarget);
        }
        if group.len() > 64 || group.trim() != group || group.contains(',') {
            return Err(ReadError::UnrepresentableGroup);
        }
        let (level, seconds) = bucket;
        if level.is_empty()
            || level.len() > 32
            || !level
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            || seconds == 0
            || seconds > 86_400
            || window.start == 0
            || window.start >= window.end
            || window.end > trusted_now
            || trusted_now > i64::MAX as u64
            || window.end - window.start > 14 * 86_400
            || !window.start.is_multiple_of(seconds)
            || !window.end.is_multiple_of(seconds)
        {
            return Err(ReadError::InvalidWindow);
        }
        Ok(Self {
            channel_id,
            group: group.into(),
            requested_hash: digest(requested_model),
            upstream_hash: digest(upstream_model),
            bucket_level: level.into(),
            bucket_seconds: seconds,
            start: window.start,
            end: window.end,
        })
    }

    pub fn method(&self) -> &'static str {
        "GET"
    }
    pub fn route(&self) -> &'static str {
        ROUTE
    }

    /// 只返回固定路径和编码参数，不接受或包含源站地址。
    pub fn relative_target(&self) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        for (name, value) in [
            ("dimension", "group_channel_model"),
            ("model_dimension", "requested"),
            ("data_origin", "live"),
            ("traffic_source", "relay"),
            ("groups", &self.group),
            ("requested_model_hashes", &self.requested_hash),
            ("upstream_model_hashes", &self.upstream_hash),
            ("granularity", &self.bucket_level),
            ("page", "1"),
            ("page_size", "1"),
        ] {
            query.append_pair(name, value);
        }
        query.append_pair("channel_ids", &self.channel_id.to_string());
        query.append_pair("end_timestamp", &self.end.to_string());
        query.append_pair("windows", &(self.end - self.start).to_string());
        format!("{ROUTE}?{}", query.finish())
    }
}

fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

/// 实现必须固定可信端点，禁用重定向，在整个读取中执行超时，且不可预先无界缓存正文。
/// 不提供生产实现；认证、许可版本和端点绑定留给后续可信接线。
pub trait ReadClient {
    type Body: Read;
    fn get(&mut self, request: &StabilityRequest) -> Result<ReadResponse<Self::Body>, ReadError>;
}

pub struct ReadResponse<B> {
    pub status: u16,
    /// 指解码后的正文长度；压缩传输的 Content-Length 不可直接放在这里。
    pub decoded_length: Option<u64>,
    pub body: B,
}

pub struct DisabledClient;
impl ReadClient for DisabledClient {
    type Body = std::io::Empty;
    fn get(&mut self, _: &StabilityRequest) -> Result<ReadResponse<Self::Body>, ReadError> {
        Err(ReadError::Disabled)
    }
}

/// 输出从不包含实例、绑定代数、许可证、原始响应或建议。
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub metrics: WindowMetrics,
    pub metadata: Metadata,
    /// 复用核心覆盖结构，但固定为未封闭，不能作为保护窗口。
    pub coverage: crate::Coverage,
    pub reasons: Vec<ObservationReason>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ObservationReason {
    NonAtomicAggregates,
    NoTargetClosureWatermark,
    FiltersNotEchoed,
    UpstreamOriginNotReported,
    NoSamples,
    LowVolume,
    MissingStatus,
    MissingLatency,
    MissingUsage,
    UnknownSource,
    LegacyBackfill,
    Partial,
    DataLoss,
    CoverageInsufficient,
    WatermarkLag,
    PendingFlush,
    FlushFailure,
    Stale,
    UnknownTimestamp,
    ReportedRateMismatch,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReadOutcome {
    /// 没有行无法区分无流量和缺数据，不制造零计数。
    NoMatchingRow {
        metadata: Box<Metadata>,
    },
    Observed(Box<Observation>),
}

#[derive(Deserialize)]
struct Envelope {
    success: bool,
    data: Option<Response>,
}
#[derive(Deserialize)]
struct Response {
    dimension: String,
    items: Vec<Item>,
    total: u64,
    page: u64,
    page_size: u64,
    meta: Metadata,
}
#[derive(Deserialize)]
struct Item {
    group: String,
    channel_id: u64,
    model_hash: String,
    windows: Vec<WindowMetrics>,
}

pub fn read_stability<C: ReadClient>(
    client: &mut C,
    request: &StabilityRequest,
    trusted_now: u64,
    max_age_seconds: u64,
) -> Result<ReadOutcome, ReadError> {
    let response = client.get(request)?;
    decode_stability(request, response, trusted_now, max_age_seconds)
}

/// 有界流式读入，不读错误体，不保留 JSON 内容；只返回有类型的聚合度量。
pub fn decode_stability<B: Read>(
    request: &StabilityRequest,
    response: ReadResponse<B>,
    trusted_now: u64,
    max_age_seconds: u64,
) -> Result<ReadOutcome, ReadError> {
    match response.status {
        200 => {}
        401 => return Err(ReadError::Unauthorized),
        403 => return Err(ReadError::Forbidden),
        300..=399 => return Err(ReadError::RedirectRejected),
        status => return Err(ReadError::HttpStatus(status)),
    }
    if response
        .decoded_length
        .is_some_and(|len| len > MAX_RESPONSE_BYTES as u64)
    {
        return Err(ReadError::TooLarge);
    }
    let mut bytes = Vec::new();
    response
        .body
        .take((MAX_RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                ReadError::Truncated
            } else if e.kind() == std::io::ErrorKind::TimedOut {
                ReadError::Timeout
            } else {
                ReadError::Transport
            }
        })?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(ReadError::TooLarge);
    }
    if response
        .decoded_length
        .is_some_and(|len| len != bytes.len() as u64)
    {
        return Err(ReadError::Truncated);
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(json_error)?;
    bounded_fields(&value, 0)?;
    if value.get("success").and_then(serde_json::Value::as_bool) == Some(false) {
        return Err(ReadError::RemoteRejected);
    }
    // 从原始字节解析，保留 serde 对已知字段重复键的拒绝，不经 Value 覆盖重复键。
    let envelope: Envelope = serde_json::from_slice(&bytes).map_err(json_error)?;
    if !envelope.success {
        return Err(ReadError::RemoteRejected);
    }
    let mut data = envelope.data.ok_or(ReadError::MissingData)?;
    if data.dimension != "group_channel_model" || data.page != 1 || data.page_size != 1 {
        return Err(ReadError::TargetMismatch);
    }
    if data.total > 1 || data.items.len() > 1 {
        return Err(ReadError::Ambiguous);
    }
    if data.total != data.items.len() as u64 {
        return Err(ReadError::MissingData);
    }
    if data.meta.bucket_level != request.bucket_level
        || data.meta.bucket_seconds != request.bucket_seconds
    {
        return Err(ReadError::WindowMismatch);
    }
    if data.meta.generated_at > trusted_now || trusted_now < request.end {
        return Err(ReadError::WindowMismatch);
    }
    if data.items.is_empty() {
        return Ok(ReadOutcome::NoMatchingRow {
            metadata: Box::new(data.meta),
        });
    }
    let mut item = data.items.remove(0);
    if item.channel_id != request.channel_id
        || item.group != request.group
        || item.model_hash != request.requested_hash
    {
        return Err(ReadError::TargetMismatch);
    }
    if item.windows.len() != 1 {
        return Err(ReadError::WindowMismatch);
    }
    let metrics = item.windows.remove(0);
    if metrics.start_timestamp != request.start
        || metrics.end_timestamp != request.end
        || metrics.window_seconds != request.end - request.start
    {
        return Err(ReadError::WindowMismatch);
    }
    validate_metrics(&metrics)?;
    let reasons = observation_reasons(&metrics, &data.meta, trusted_now, max_age_seconds);
    Ok(ReadOutcome::Observed(Box::new(Observation {
        metrics,
        coverage: crate::Coverage {
            complete: false,
            lost_events: data.meta.dropped_metric_event_count
                + data.meta.dropped_failure_event_count,
            invalid_samples: data.meta.invalid_sample_count,
            dimension_overflow: data.meta.dimension_overflow_count,
        },
        metadata: data.meta,
        reasons,
    })))
}

fn json_error(error: serde_json::Error) -> ReadError {
    if error.is_eof() {
        ReadError::Truncated
    } else if error.is_data() && error.to_string().starts_with("missing field") {
        ReadError::MissingData
    } else {
        ReadError::Malformed
    }
}

fn bounded_fields(value: &serde_json::Value, depth: usize) -> Result<(), ReadError> {
    use serde_json::Value;
    if depth > 12 {
        return Err(ReadError::Malformed);
    }
    match value {
        Value::String(s) if s.len() > MAX_FIELD_BYTES => return Err(ReadError::FieldTooLarge),
        Value::Array(items) => {
            if items.len() > 128 {
                return Err(ReadError::TooLarge);
            }
            for item in items {
                bounded_fields(item, depth + 1)?;
            }
        }
        Value::Object(fields) => {
            if fields.len() > 96 {
                return Err(ReadError::TooLarge);
            }
            for (key, value) in fields {
                if key.len() > 64 {
                    return Err(ReadError::FieldTooLarge);
                }
                bounded_fields(value, depth + 1)?;
            }
        }
        Value::Number(n) if n.as_u64().is_some_and(|n| n > i64::MAX as u64) => {
            return Err(ReadError::InvalidMetrics);
        }
        _ => {}
    }
    Ok(())
}

fn validate_metrics(m: &WindowMetrics) -> Result<(), ReadError> {
    let counts = crate::Counts {
        attempts: m.channel_attempt_count,
        attempt_successes: m.attempt_success_count,
        quality_eligible: m.quality_eligible_count,
        quality_successes: m.quality_success_count,
        upstream_calls: m.upstream_call_count,
        upstream_status_known: m.upstream_status_sample_count,
        upstream_429: m.upstream_429_count,
    };
    counts.validate().map_err(|_| ReadError::InvalidMetrics)?;
    let a = m.channel_attempt_count;
    if m.attempt_eligible_count > a
        || m.client_cancelled_count > a
        || m.attempt_eligible_count != a - m.client_cancelled_count
        || m.attempt_success_count > m.attempt_eligible_count
        || m.failure_count != m.attempt_eligible_count - m.attempt_success_count
        || m.upstream_429_count > m.upstream_4xx_count
        || m.upstream_4xx_count
            .checked_add(m.upstream_5xx_count)
            .is_none_or(|n| n > m.upstream_status_sample_count)
        || m.live_event_count
            .checked_add(m.legacy_event_count)
            .is_none_or(|n| n > a)
        || [
            m.retry_count,
            m.partial_response_count,
            m.latency_sample_count,
            m.ttft_sample_count,
            m.usage_sample_count,
            m.http_error_count,
            m.transport_error_count,
            m.protocol_error_count,
            m.stream_error_count,
            m.local_error_count,
            m.dispatch_error_count,
        ]
        .iter()
        .any(|&n| n > a)
        || m.input_tokens_total.checked_add(m.output_tokens) != Some(m.total_tokens)
        || m.sample_sufficient != (m.quality_eligible_count >= m.minimum_sample_count)
        || [m.avg_latency_ms, m.avg_ttft_ms]
            .into_iter()
            .flatten()
            .any(|n| !n.is_finite() || n < 0.0)
        || [
            m.quality_success_rate,
            m.attempt_success_rate,
            m.retry_rate,
            m.upstream_status_coverage_rate,
            m.live_event_rate,
            m.legacy_event_rate,
            m.usage_success_coverage_rate,
            m.cache_request_hit_rate,
            m.cache_token_hit_rate,
            m.latency_coverage_rate,
            m.ttft_coverage_rate,
        ]
        .into_iter()
        .flatten()
        .any(|n| !n.is_finite() || !(0.0..=1.0).contains(&n))
    {
        return Err(ReadError::InvalidMetrics);
    }
    Ok(())
}

fn observation_reasons(
    m: &WindowMetrics,
    meta: &Metadata,
    now: u64,
    max_age: u64,
) -> Vec<ObservationReason> {
    use ObservationReason::*;
    let mut reasons = vec![
        NonAtomicAggregates,
        NoTargetClosureWatermark,
        FiltersNotEchoed,
        UpstreamOriginNotReported,
    ];
    let a = m.channel_attempt_count;
    for (condition, reason) in [
        (reported_rate_mismatch(m), ReportedRateMismatch),
        (a == 0, NoSamples),
        (
            a > 0 && (!m.sample_sufficient || m.minimum_sample_count == 0),
            LowVolume,
        ),
        (
            m.upstream_call_count == 0 || m.upstream_status_sample_count < m.upstream_call_count,
            MissingStatus,
        ),
        (
            m.latency_sample_count < a
                || m.latency_sample_count == 0
                || m.avg_latency_ms.is_none()
                || m.p95_latency_ms.is_none(),
            MissingLatency,
        ),
        (
            m.usage_sample_count == 0 || m.usage_success_coverage_rate.is_none_or(|n| n < 1.0),
            MissingUsage,
        ),
        (
            m.live_event_count + m.legacy_event_count != a,
            UnknownSource,
        ),
        (m.legacy_event_count > 0, LegacyBackfill),
        (meta.partial, Partial),
        (
            meta.invalid_sample_count > 0
                || meta.dimension_overflow_count > 0
                || meta.dropped_metric_event_count > 0
                || meta.dropped_failure_event_count > 0
                || meta.dimension_hash_collision_count > 0,
            DataLoss,
        ),
        (
            !meta.detail_available
                || !meta.uncovered_channel_types.is_empty()
                || meta.reliable_from_ts == 0
                || meta.reliable_from_ts > m.start_timestamp
                || meta.data_start_ts == 0
                || meta.data_start_ts > m.start_timestamp
                || meta.data_end_ts < m.end_timestamp,
            CoverageInsufficient,
        ),
        (
            meta.last_flushed_at < m.end_timestamp || meta.data_end_ts < m.end_timestamp,
            WatermarkLag,
        ),
        (meta.runtime_pending_batch_count > 0, PendingFlush),
        (
            meta.runtime_flush_failure_count > 0 || meta.runtime_last_flush_error_at > 0,
            FlushFailure,
        ),
        (
            now.saturating_sub(m.end_timestamp) > max_age
                || now.saturating_sub(meta.generated_at) > max_age,
            Stale,
        ),
        (
            meta.generated_at < m.end_timestamp
                || meta.last_flushed_at > meta.generated_at
                || meta.data_end_ts > meta.generated_at
                || meta.data_start_ts > meta.data_end_ts,
            UnknownTimestamp,
        ),
    ] {
        if condition {
            reasons.push(reason);
        }
    }
    reasons
}

fn reported_rate_mismatch(m: &WindowMetrics) -> bool {
    [
        (
            m.quality_success_rate,
            m.quality_success_count,
            m.quality_eligible_count,
        ),
        (
            m.attempt_success_rate,
            m.attempt_success_count,
            m.attempt_eligible_count,
        ),
        (m.retry_rate, m.retry_count, m.channel_attempt_count),
        (
            m.upstream_status_coverage_rate,
            m.upstream_status_sample_count,
            m.upstream_call_count,
        ),
        (
            m.live_event_rate,
            m.live_event_count,
            m.channel_attempt_count,
        ),
        (
            m.legacy_event_rate,
            m.legacy_event_count,
            m.channel_attempt_count,
        ),
        (
            m.latency_coverage_rate,
            m.latency_sample_count,
            m.channel_attempt_count,
        ),
        (
            m.ttft_coverage_rate,
            m.ttft_sample_count,
            m.channel_attempt_count,
        ),
    ]
    .into_iter()
    .any(|(rate, numerator, denominator)| match (rate, denominator) {
        (None, 0) => false,
        (Some(value), d) if d > 0 => (value - numerator as f64 / d as f64).abs() > 1e-9,
        _ => true,
    })
}
