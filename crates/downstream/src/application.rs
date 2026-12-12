use crate::domain::*;
use std::{future::Future, time::Duration};

pub const MAX_SEARCH_PAGES: u32 = 8;
pub const MAX_CANDIDATES: usize = 32;
pub const ADAPTER_CALL_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
pub struct CandidateRef {
    pub channel_id: String,
    pub page: u32,
    pub kind: CandidateKind,
    /// 只能来自可信本地映射或适配器内部受信索引。
    pub owner_binding_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ChannelSnapshot {
    pub channel_id: String,
    pub instance: String,
    pub group: String,
    pub models: Vec<String>,
    pub upstream_line_id: String,
    pub channel_name: String,
    pub multiplier: String,
    pub enabled: bool,
    pub ownership: OwnershipProof,
}

#[derive(Clone, Debug)]
pub struct Page {
    pub candidates: Vec<CandidateRef>,
    pub has_more: bool,
}

#[derive(Clone, Debug)]
pub enum SubmitError {
    DefinitelyNotSubmitted,
    OutcomeUnknown,
    PermissionDenied,
    RejectedConflict,
    TemporarilyUnavailable,
}

pub trait BindingStore: Sync {
    /// 集成层在短事务内核对当前许可及提交意图；事务结束后才调用适配器。
    /// 缺省拒绝提交；持久意图、请求布尔字段和适配器的模拟声明都不是审批许可。
    fn authorize_submit(
        &self,
        _claim: &OperationClaim,
        _request: &BindingRequest,
    ) -> impl Future<Output = Result<(), BindingError>> + Send {
        async { Err(BindingError::Conflict) }
    }
    fn reserve(
        &self,
        request: &BindingRequest,
    ) -> impl Future<Output = Result<Reservation, BindingError>> + Send;
    fn transition(
        &self,
        claim: &OperationClaim,
        change: &StateChange,
    ) -> impl Future<Output = Result<(), BindingError>> + Send;
}

pub trait BindingAdapter: Sync {
    /// 返回当前授权事实；错误不会携带或记录外部响应正文。
    fn revalidate(
        &self,
        request: &BindingRequest,
    ) -> impl Future<Output = Result<(), SubmitError>> + Send;
    /// 检索仅用于候选定位；同模型的其他上游线路必须标为 SameModelDifferentLine。
    /// 适配器必须限页至 `MAX_CANDIDATES`，且不得返回请求头或外部响应原文。
    fn list_page(
        &self,
        request: &BindingRequest,
        page: u32,
    ) -> impl Future<Output = Result<Page, SubmitError>> + Send;
    /// 返回 ID 必须由调用方与请求 ID 逐字核对；仅本地远端 ID→绑定 ID 映射可返回可信证明。
    /// 远端名称、备注、标签或可复制标记不得构造 LocalBinding 证明。
    fn read_channel(
        &self,
        id: &str,
        expected_binding_id: &str,
    ) -> impl Future<Output = Result<ChannelSnapshot, SubmitError>> + Send;
    fn create(
        &self,
        request: &BindingRequest,
        binding_id: &str,
    ) -> impl Future<Output = Result<Option<String>, SubmitError>> + Send;
    fn is_simulated(&self) -> bool;
}

pub async fn bind(
    store: &impl BindingStore,
    adapter: &impl BindingAdapter,
    request: &BindingRequest,
) -> Result<BindingResult, BindingError> {
    request.validate()?;
    match store.reserve(request).await? {
        Reservation::Existing(result) => Ok(result),
        Reservation::InProgress {
            binding_id,
            operation_id,
        } => Ok(BindingResult::in_progress(
            binding_id,
            operation_id,
            adapter.is_simulated(),
        )),
        Reservation::Claimed(claim) => bind_claim(store, adapter, request, claim).await,
    }
}

async fn bind_claim(
    store: &impl BindingStore,
    adapter: &impl BindingAdapter,
    request: &BindingRequest,
    claim: OperationClaim,
) -> Result<BindingResult, BindingError> {
    let simulated = adapter.is_simulated();
    let mut evidence = Vec::new();
    if claim.mode == ClaimMode::Submit {
        match tokio::time::timeout(ADAPTER_CALL_TIMEOUT, adapter.revalidate(request)).await {
            Ok(Ok(())) => {}
            Ok(Err(SubmitError::PermissionDenied | SubmitError::RejectedConflict)) => {
                return finish(
                    store,
                    &claim,
                    BindingState::Conflict,
                    None,
                    Some("preflight_conflict"),
                    evidence,
                    simulated,
                    false,
                )
                .await;
            }
            _ => {
                return finish(
                    store,
                    &claim,
                    BindingState::RetryableNotSubmitted,
                    None,
                    Some("preflight_unavailable"),
                    evidence,
                    simulated,
                    false,
                )
                .await;
            }
        }

        match search_candidates(adapter, request).await {
            Ok((candidates, search_evidence)) => {
                evidence.extend(search_evidence);
                let relevant: Vec<_> = candidates
                    .into_iter()
                    .filter(|c| c.kind != CandidateKind::SameModelDifferentLine)
                    .collect();
                if !relevant.is_empty() {
                    return resolve_candidates(
                        store, adapter, request, &claim, relevant, evidence, simulated, false,
                    )
                    .await;
                }
            }
            Err(failure) => {
                evidence.extend(failure.evidence);
                let state = if matches!(
                    &failure.error,
                    SubmitError::PermissionDenied | SubmitError::RejectedConflict
                ) {
                    BindingState::Conflict
                } else {
                    BindingState::RetryableNotSubmitted
                };
                let reason = if matches!(&failure.error, SubmitError::PermissionDenied) {
                    "preflight_permission_denied"
                } else if state == BindingState::Conflict {
                    "preflight_search_ambiguous_or_incomplete"
                } else {
                    "preflight_search_incomplete"
                };
                return finish(
                    store,
                    &claim,
                    state,
                    None,
                    Some(reason),
                    evidence,
                    simulated,
                    false,
                )
                .await;
            }
        }

        if store.authorize_submit(&claim, request).await.is_err() {
            return finish(
                store,
                &claim,
                BindingState::Conflict,
                None,
                Some("current_permission_or_intent_changed"),
                evidence,
                simulated,
                false,
            )
            .await;
        }
        let submit = tokio::time::timeout(
            ADAPTER_CALL_TIMEOUT,
            adapter.create(request, &claim.binding_id),
        )
        .await;
        match submit {
            Ok(Ok(Some(remote_id))) => {
                if !valid_remote_id(&remote_id) {
                    return finish(
                        store,
                        &claim,
                        BindingState::OutcomeUnknown,
                        None,
                        Some("invalid_remote_id"),
                        evidence,
                        simulated,
                        false,
                    )
                    .await;
                }
                finish(
                    store,
                    &claim,
                    BindingState::OutcomeUnknown,
                    Some(&remote_id),
                    Some("awaiting_exact_readback"),
                    evidence.clone(),
                    simulated,
                    true,
                )
                .await?;
                resolve_known_id(
                    store, adapter, request, &claim, &remote_id, false, evidence, simulated,
                )
                .await
            }
            Ok(Ok(None)) | Ok(Err(SubmitError::OutcomeUnknown)) | Err(_) => {
                finish(
                    store,
                    &claim,
                    BindingState::OutcomeUnknown,
                    None,
                    Some("submit_outcome_unknown"),
                    evidence.clone(),
                    simulated,
                    true,
                )
                .await?;
                resolve_after_submit(store, adapter, request, &claim, evidence, simulated).await
            }
            Ok(Err(SubmitError::DefinitelyNotSubmitted)) => {
                finish(
                    store,
                    &claim,
                    BindingState::RetryableNotSubmitted,
                    None,
                    Some("definitely_not_submitted"),
                    evidence,
                    simulated,
                    false,
                )
                .await
            }
            Ok(Err(SubmitError::PermissionDenied)) => {
                finish(
                    store,
                    &claim,
                    BindingState::Conflict,
                    None,
                    Some("permission_denied"),
                    evidence,
                    simulated,
                    false,
                )
                .await
            }
            Ok(Err(SubmitError::RejectedConflict)) => {
                finish(
                    store,
                    &claim,
                    BindingState::Conflict,
                    None,
                    Some("remote_conflict"),
                    evidence,
                    simulated,
                    false,
                )
                .await
            }
            Ok(Err(SubmitError::TemporarilyUnavailable)) => {
                finish(
                    store,
                    &claim,
                    BindingState::OutcomeUnknown,
                    None,
                    Some("submit_outcome_unknown"),
                    evidence.clone(),
                    simulated,
                    true,
                )
                .await?;
                resolve_after_submit(store, adapter, request, &claim, evidence, simulated).await
            }
        }
    } else if claim.mode == ClaimMode::Verify {
        if let Some(remote_id) = claim.remote_channel_id.as_deref() {
            resolve_known_id(
                store, adapter, request, &claim, remote_id, false, evidence, simulated,
            )
            .await
        } else {
            finish(
                store,
                &claim,
                BindingState::OutcomeUnknown,
                None,
                Some("confirmed_record_missing_remote_id"),
                evidence,
                simulated,
                false,
            )
            .await
        }
    } else {
        // 过期发送者只领取只读恢复权；不能执行 revalidate 后再次创建。
        if let Some(remote_id) = claim.remote_channel_id.as_deref() {
            return resolve_known_id(
                store, adapter, request, &claim, remote_id, false, evidence, simulated,
            )
            .await;
        }
        resolve_after_submit(store, adapter, request, &claim, evidence, simulated).await
    }
}

async fn resolve_after_submit(
    store: &impl BindingStore,
    adapter: &impl BindingAdapter,
    request: &BindingRequest,
    claim: &OperationClaim,
    mut evidence: Vec<ReadbackEvidence>,
    simulated: bool,
) -> Result<BindingResult, BindingError> {
    match search_candidates(adapter, request).await {
        Ok((candidates, search_evidence)) => {
            evidence.extend(search_evidence);
            let relevant: Vec<_> = candidates
                .into_iter()
                .filter(|c| c.kind != CandidateKind::SameModelDifferentLine)
                .collect();
            resolve_candidates(
                store, adapter, request, claim, relevant, evidence, simulated, true,
            )
            .await
        }
        Err(failure) => {
            evidence.extend(failure.evidence);
            let reason = if matches!(failure.error, SubmitError::PermissionDenied) {
                "readback_permission_denied"
            } else {
                "readback_incomplete"
            };
            finish(
                store,
                claim,
                BindingState::OutcomeUnknown,
                claim.remote_channel_id.as_deref(),
                Some(reason),
                evidence,
                simulated,
                false,
            )
            .await
        }
    }
}

#[allow(clippy::too_many_arguments)] // 查询状态、候选集与阶段标记共同决定可恢复结果。
async fn resolve_candidates(
    store: &impl BindingStore,
    adapter: &impl BindingAdapter,
    request: &BindingRequest,
    claim: &OperationClaim,
    candidates: Vec<CandidateRef>,
    evidence: Vec<ReadbackEvidence>,
    simulated: bool,
    submitted: bool,
) -> Result<BindingResult, BindingError> {
    if candidates.len() > 1 {
        return finish(
            store,
            claim,
            BindingState::Conflict,
            None,
            Some("multiple_ambiguous_candidates"),
            evidence,
            simulated,
            false,
        )
        .await;
    }
    let Some(candidate) = candidates.first() else {
        let state = if submitted {
            BindingState::OutcomeUnknown
        } else {
            BindingState::Conflict
        };
        let reason = if submitted {
            "readback_no_candidate"
        } else {
            "preexisting_candidate_not_owned"
        };
        return finish(
            store,
            claim,
            state,
            None,
            Some(reason),
            evidence,
            simulated,
            false,
        )
        .await;
    };
    if candidate.owner_binding_id.as_deref() != Some(&claim.binding_id) {
        return finish(
            store,
            claim,
            BindingState::Conflict,
            None,
            Some("candidate_ownership_unproven"),
            evidence,
            simulated,
            false,
        )
        .await;
    }
    resolve_known_id(
        store,
        adapter,
        request,
        claim,
        &candidate.channel_id,
        candidate.kind == CandidateKind::KnownRemoteId
            || (!submitted && candidate.owner_binding_id.as_deref() == Some(&claim.binding_id)),
        evidence,
        simulated,
    )
    .await
}

#[allow(clippy::too_many_arguments)] // 保留 ID、归属证据及恢复阶段，避免隐式状态。
async fn resolve_known_id(
    store: &impl BindingStore,
    adapter: &impl BindingAdapter,
    request: &BindingRequest,
    claim: &OperationClaim,
    remote_id: &str,
    already_owned: bool,
    mut evidence: Vec<ReadbackEvidence>,
    simulated: bool,
) -> Result<BindingResult, BindingError> {
    match tokio::time::timeout(
        ADAPTER_CALL_TIMEOUT,
        adapter.read_channel(remote_id, &claim.binding_id),
    )
    .await
    {
        Ok(Ok(channel)) => {
            let id_matches = channel.channel_id == remote_id;
            let config = config_matches(&channel, request);
            let ownership =
                channel.ownership == OwnershipProof::LocalBinding(claim.binding_id.clone());
            evidence.push(ReadbackEvidence {
                page: None,
                candidate_count: 1,
                candidate_ids: vec![safe_id(remote_id)],
                requested_id: Some(safe_id(remote_id)),
                returned_id: Some(safe_id(&channel.channel_id)),
                returned_id_matches: Some(id_matches),
                exact_check: "id_and_configuration".into(),
                config_matches: config,
                ownership_matches: ownership,
                status_enabled: channel.enabled,
            });
            if !id_matches {
                finish(
                    store,
                    claim,
                    BindingState::Conflict,
                    None,
                    Some("point_read_id_mismatch"),
                    evidence,
                    simulated,
                    false,
                )
                .await
            } else if !config || !ownership || !channel.enabled {
                finish(
                    store,
                    claim,
                    BindingState::Conflict,
                    None,
                    Some("readback_mismatch_or_unproven_owner"),
                    evidence,
                    simulated,
                    false,
                )
                .await
            } else {
                let state = if claim.mode == ClaimMode::Verify || already_owned {
                    BindingState::Unchanged
                } else {
                    BindingState::Confirmed
                };
                finish(
                    store,
                    claim,
                    state,
                    Some(remote_id),
                    None,
                    evidence,
                    simulated,
                    false,
                )
                .await
            }
        }
        Ok(Err(SubmitError::PermissionDenied)) => {
            evidence.push(ReadbackEvidence {
                page: None,
                candidate_count: 0,
                candidate_ids: vec![],
                requested_id: Some(safe_id(remote_id)),
                returned_id: None,
                returned_id_matches: None,
                exact_check: "point_read_permission_denied".into(),
                config_matches: false,
                ownership_matches: false,
                status_enabled: false,
            });
            finish(
                store,
                claim,
                BindingState::OutcomeUnknown,
                Some(remote_id),
                Some("readback_permission_denied"),
                evidence,
                simulated,
                false,
            )
            .await
        }
        _ => {
            evidence.push(ReadbackEvidence {
                page: None,
                candidate_count: 0,
                candidate_ids: vec![],
                requested_id: Some(safe_id(remote_id)),
                returned_id: None,
                returned_id_matches: None,
                exact_check: "point_read_unavailable".into(),
                config_matches: false,
                ownership_matches: false,
                status_enabled: false,
            });
            finish(
                store,
                claim,
                BindingState::OutcomeUnknown,
                Some(remote_id),
                Some("readback_unavailable"),
                evidence,
                simulated,
                false,
            )
            .await
        }
    }
}

struct SearchFailure {
    error: SubmitError,
    evidence: Vec<ReadbackEvidence>,
}

async fn search_candidates(
    adapter: &impl BindingAdapter,
    request: &BindingRequest,
) -> Result<(Vec<CandidateRef>, Vec<ReadbackEvidence>), SearchFailure> {
    let mut candidates = Vec::new();
    let mut evidence = Vec::new();
    for page in 1..=MAX_SEARCH_PAGES {
        let result = match tokio::time::timeout(
            ADAPTER_CALL_TIMEOUT,
            adapter.list_page(request, page),
        )
        .await
        {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => {
                evidence.push(ReadbackEvidence {
                    page: Some(page),
                    candidate_count: 0,
                    candidate_ids: vec![],
                    requested_id: None,
                    returned_id: None,
                    returned_id_matches: None,
                    exact_check: "page_unavailable".into(),
                    config_matches: false,
                    ownership_matches: false,
                    status_enabled: false,
                });
                return Err(SearchFailure { error, evidence });
            }
            Err(_) => {
                evidence.push(ReadbackEvidence {
                    page: Some(page),
                    candidate_count: 0,
                    candidate_ids: vec![],
                    requested_id: None,
                    returned_id: None,
                    returned_id_matches: None,
                    exact_check: "page_timeout".into(),
                    config_matches: false,
                    ownership_matches: false,
                    status_enabled: false,
                });
                return Err(SearchFailure {
                    error: SubmitError::TemporarilyUnavailable,
                    evidence,
                });
            }
        };
        if result.candidates.len() > MAX_CANDIDATES {
            evidence.push(ReadbackEvidence {
                page: Some(page),
                candidate_count: result.candidates.len().min(u32::MAX as usize) as u32,
                candidate_ids: vec![],
                requested_id: None,
                returned_id: None,
                returned_id_matches: None,
                exact_check: "candidate_page_overflow".into(),
                config_matches: false,
                ownership_matches: false,
                status_enabled: false,
            });
            return Err(SearchFailure {
                error: SubmitError::RejectedConflict,
                evidence,
            });
        }
        let remaining = MAX_CANDIDATES.saturating_sub(candidates.len());
        if result.candidates.len() > remaining {
            let ids = result
                .candidates
                .iter()
                .take(remaining)
                .filter(|c| valid_remote_id(&c.channel_id))
                .map(|c| safe_id(&c.channel_id))
                .collect();
            evidence.push(ReadbackEvidence {
                page: Some(page),
                candidate_count: result.candidates.len().min(u32::MAX as usize) as u32,
                candidate_ids: ids,
                requested_id: None,
                returned_id: None,
                returned_id_matches: None,
                exact_check: "candidate_search_limit".into(),
                config_matches: false,
                ownership_matches: false,
                status_enabled: false,
            });
            return Err(SearchFailure {
                error: SubmitError::RejectedConflict,
                evidence,
            });
        }
        let ids: Vec<_> = result
            .candidates
            .iter()
            .take(MAX_CANDIDATES)
            .filter(|c| valid_remote_id(&c.channel_id))
            .map(|c| safe_id(&c.channel_id))
            .collect();
        if ids.len() != result.candidates.len().min(MAX_CANDIDATES) {
            evidence.push(ReadbackEvidence {
                page: Some(page),
                candidate_count: result.candidates.len().min(u32::MAX as usize) as u32,
                candidate_ids: ids,
                requested_id: None,
                returned_id: None,
                returned_id_matches: None,
                exact_check: "invalid_candidate_id".into(),
                config_matches: false,
                ownership_matches: false,
                status_enabled: false,
            });
            return Err(SearchFailure {
                error: SubmitError::RejectedConflict,
                evidence,
            });
        }
        evidence.push(ReadbackEvidence {
            page: Some(page),
            candidate_count: result.candidates.len().min(u32::MAX as usize) as u32,
            candidate_ids: ids,
            requested_id: None,
            returned_id: None,
            returned_id_matches: None,
            exact_check: "bounded_candidate_search".into(),
            config_matches: false,
            ownership_matches: false,
            status_enabled: false,
        });
        for candidate in result.candidates {
            if candidates.len() == MAX_CANDIDATES {
                return Err(SearchFailure {
                    error: SubmitError::RejectedConflict,
                    evidence,
                });
            }
            if !candidates
                .iter()
                .any(|old: &CandidateRef| old.channel_id == candidate.channel_id)
            {
                candidates.push(candidate);
            }
        }
        if !result.has_more {
            return Ok((candidates, evidence));
        }
    }
    Err(SearchFailure {
        error: SubmitError::RejectedConflict,
        evidence,
    })
}

fn valid_remote_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 128
}
fn safe_id(id: &str) -> String {
    id.to_owned()
}

fn config_matches(c: &ChannelSnapshot, r: &BindingRequest) -> bool {
    c.instance == r.key.downstream_instance
        && c.group == r.group
        && c.models == [r.model.clone()]
        && c.upstream_line_id == r.key.upstream_line_id
        && c.channel_name == r.channel_name
        && normalize_multiplier(&c.multiplier).ok() == r.normalized_multiplier().ok()
}

fn normalize_multiplier(value: &str) -> Result<String, BindingError> {
    let decimal =
        rust_decimal::Decimal::from_str_exact(value).map_err(|_| BindingError::InvalidRequest)?;
    let normalized = decimal.normalize();
    if normalized <= rust_decimal::Decimal::ZERO || normalized.scale() > 12 {
        return Err(BindingError::InvalidRequest);
    }
    Ok(normalized.to_string())
}

#[allow(clippy::too_many_arguments)] // 单处统一持久化完整状态转换与 fencing 结果。
async fn finish(
    store: &impl BindingStore,
    claim: &OperationClaim,
    state: BindingState,
    remote: Option<&str>,
    reason: Option<&str>,
    evidence: Vec<ReadbackEvidence>,
    simulated: bool,
    keep_claim: bool,
) -> Result<BindingResult, BindingError> {
    let change = StateChange {
        state: state.clone(),
        remote_id: remote.map(str::to_owned),
        reason: reason.map(str::to_owned),
        evidence: evidence.clone(),
        simulated,
        keep_claim,
    };
    store.transition(claim, &change).await?;
    Ok(BindingResult {
        state,
        binding_id: claim.binding_id.clone(),
        operation_id: Some(claim.operation_id.clone()),
        remote_channel_id: remote.or(claim.remote_channel_id.as_deref()).map(safe_id),
        reason: reason.map(str::to_owned),
        simulated,
        evidence,
    })
}
