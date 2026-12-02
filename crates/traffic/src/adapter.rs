//! NewAPI-Mao `/channel-analytics/stability` 的精简适配契约。
//! 接口本身不返回运行实例或绑定代数；调用方必须提供可信、已许可且
//! 已关联到该读取源的绑定证明，绝不从 URL、名称或同值的其他实例猜测。
//! 本模块不执行 HTTP、日志回填或下游写入。

use crate::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingProof {
    pub key: ModelKey,
    pub source: Id,
    pub permitted: bool,
    pub expires_at: u64,
}

/// 去标识化的 stability-window 字段。data_origin 必须由查询和响应 meta
/// 双重证明为 live-only；若响应混有 legacy 或来源不明，则 origin 设为 Mixed。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StabilityRow {
    pub source: Id,
    pub requested_model: Option<Id>,
    pub upstream_model: Option<Id>,
    /// 查询必须把缺席的模型维度作为精确 equality filter 发送并核验。
    pub requested_model_filter: Option<Id>,
    pub upstream_model_filter: Option<Id>,
    pub channel_id: Option<u64>,
    pub group_code: Option<Id>,
    pub window: Window,
    pub generated_at: u64,
    pub origin: Origin,
    /// 来自显式 traffic_source 查询约束，不能把 probe/playground 映射为生产。
    pub traffic_kind: TrafficKind,
    pub selected_model_dimension: bool,
    pub attempts: u64,
    pub successes: u64,
    pub eligible: u64,
    pub quality_successes: u64,
    pub upstream_calls: u64,
    pub upstream_status_samples: u64,
    pub upstream_429: u64,
    pub minimum_sample_count: u64,
    pub live_event_count: u64,
    pub legacy_event_count: u64,
    pub partial: bool,
    pub detail_available: bool,
    pub invalid_samples: u64,
    pub dropped_events: u64,
    pub dimension_overflow: u64,
    pub dimension_hash_collisions: u64,
    pub pending_batches: u64,
    pub uncovered_channel: bool,
    pub reliable_from: u64,
    pub last_flushed_at: u64,
}

pub fn adapt_stability_row(
    proof: &BindingProof,
    row: StabilityRow,
    scope: Scope,
    now: u64,
) -> Result<Evidence, Reason> {
    if !proof.permitted || now >= proof.expires_at || proof.source != row.source {
        return Err(Reason::Unlicensed);
    }
    proof.key.validate()?;
    if row
        .requested_model_filter
        .as_ref()
        .is_some_and(|m| m != &proof.key.requested_model)
        || row
            .upstream_model_filter
            .as_ref()
            .is_some_and(|m| m != &proof.key.upstream_model)
    {
        return Err(Reason::Conflict);
    }
    let requested = row
        .requested_model
        .as_ref()
        .or(row.requested_model_filter.as_ref());
    let upstream = row
        .upstream_model
        .as_ref()
        .or(row.upstream_model_filter.as_ref());
    if !row.selected_model_dimension
        || (row.requested_model.is_none() && row.upstream_model.is_none())
        || row.channel_id != Some(proof.key.channel_id)
        || row.group_code.as_ref() != Some(&proof.key.group_code)
        || requested != Some(&proof.key.requested_model)
        || upstream != Some(&proof.key.upstream_model)
    {
        return Err(Reason::MissingDimension);
    }
    if row.origin != Origin::NativeLive || row.legacy_event_count > 0 {
        return Err(Reason::LegacyBackfill);
    }
    if row.live_event_count != row.attempts || row.live_event_count > Counts::MAX {
        return Err(Reason::InvalidCounts);
    }
    if row.dimension_hash_collisions > 0
        || row.dimension_overflow > 0
        || row.dropped_events > 0
        || row.invalid_samples > 0
    {
        return Err(Reason::DataLoss);
    }
    if row.partial
        || !row.detail_available
        || row.pending_batches > 0
        || row.uncovered_channel
        || row.reliable_from == 0
        || row.reliable_from > row.window.start
        || row.last_flushed_at < row.window.end
        || row.last_flushed_at > row.generated_at
    {
        return Err(Reason::MissingCoverage);
    }
    row.window.validate(row.generated_at, now, u64::MAX)?;
    let counts = Counts {
        attempts: row.attempts,
        attempt_successes: row.successes,
        quality_eligible: row.eligible,
        quality_successes: row.quality_successes,
        upstream_calls: row.upstream_calls,
        upstream_status_known: row.upstream_status_samples,
        upstream_429: row.upstream_429,
    };
    counts.validate()?;
    if row.minimum_sample_count == 0
        || row.minimum_sample_count > counts.attempts
        || row.minimum_sample_count > counts.quality_eligible
    {
        return Err(Reason::InsufficientSamples);
    }
    Ok(Evidence {
        key: proof.key.clone(),
        source: row.source,
        origin: row.origin,
        kind: row.traffic_kind,
        scope,
        representation: Representation::ExactWindowSnapshot,
        stats_basis: StatsBasis::WindowDelta,
        window: row.window,
        server_observed_at: row.generated_at,
        coverage: Coverage {
            complete: !row.partial && row.detail_available,
            lost_events: row.dropped_events,
            invalid_samples: row.invalid_samples,
            dimension_overflow: row.dimension_overflow,
        },
        counts,
    })
}
