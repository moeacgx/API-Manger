use crate::domain::*;
use std::future::Future;

#[derive(Clone, Debug)]
pub struct CandidateRef {
    pub channel_id: String,
    pub page: u32,
}

#[derive(Clone, Debug)]
pub struct ChannelSnapshot {
    pub channel_id: String,
    pub managed_binding_ref: Option<String>,
    pub instance: String,
    pub group: String,
    pub models: Vec<String>,
    pub multiplier: String,
    pub enabled: bool,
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
}

pub trait BindingStore: Sync {
    fn reserve(
        &self,
        request: &BindingRequest,
    ) -> impl Future<Output = Result<(String, Option<BindingResult>), BindingError>> + Send;
    fn set_state(
        &self,
        binding_id: &str,
        state: BindingState,
        remote_id: Option<&str>,
        reason: Option<&str>,
        evidence: &[ReadbackEvidence],
        simulated: bool,
    ) -> impl Future<Output = Result<(), BindingError>> + Send;
}

pub trait BindingAdapter: Sync {
    /// 必须在调用写接口前用当前远端事实复核授权及单模型单分组范围。
    fn revalidate(
        &self,
        request: &BindingRequest,
    ) -> impl Future<Output = Result<(), SubmitError>> + Send;
    fn list_page(
        &self,
        request: &BindingRequest,
        page: u32,
    ) -> impl Future<Output = Result<Page, SubmitError>> + Send;
    fn read_channel(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<ChannelSnapshot, SubmitError>> + Send;
    fn create(
        &self,
        request: &BindingRequest,
        binding_id: &str,
    ) -> impl Future<Output = Result<Option<String>, SubmitError>> + Send;
    fn is_simulated(&self) -> bool;
}

/// 一次绑定流程。未知结果只读回，绝不在本次或下一次调用中盲目重发。
pub async fn bind(
    store: &impl BindingStore,
    adapter: &impl BindingAdapter,
    request: &BindingRequest,
) -> Result<BindingResult, BindingError> {
    request.validate()?;
    let (id, existing) = store.reserve(request).await?;
    if let Some(result) = existing {
        if result.state == BindingState::Confirmed {
            let Some(remote_id) = result.remote_channel_id.as_deref() else {
                return finish(
                    store,
                    &id,
                    BindingState::OutcomeUnknown,
                    None,
                    Some("confirmed_record_missing_remote_id"),
                    result.evidence,
                    adapter.is_simulated(),
                )
                .await;
            };
            return match adapter.read_channel(remote_id).await {
                Ok(channel) if exact_owned(&channel, request, &id) => {
                    finish(
                        store,
                        &id,
                        BindingState::Unchanged,
                        Some(remote_id),
                        None,
                        result.evidence,
                        adapter.is_simulated(),
                    )
                    .await
                }
                Ok(channel) => {
                    let evidence = ReadbackEvidence {
                        page: None,
                        candidate_count: 1,
                        exact_check: "id".into(),
                        config_matches: config_matches(&channel, request),
                        ownership_matches: channel.managed_binding_ref.as_deref() == Some(&id),
                        status_enabled: channel.enabled,
                    };
                    finish(
                        store,
                        &id,
                        BindingState::Conflict,
                        None,
                        Some("remote_state_changed"),
                        vec![evidence],
                        adapter.is_simulated(),
                    )
                    .await
                }
                Err(_) => {
                    finish(
                        store,
                        &id,
                        BindingState::OutcomeUnknown,
                        None,
                        Some("readback_unavailable"),
                        result.evidence,
                        adapter.is_simulated(),
                    )
                    .await
                }
            };
        }
        if result.state != BindingState::OutcomeUnknown {
            return Ok(result);
        }
        let (matches, evidence) = lookup_exact(store, adapter, request, &id).await?;
        if matches.len() > 1 {
            return finish(
                store,
                &id,
                BindingState::Conflict,
                None,
                Some("multiple_candidates"),
                evidence,
                adapter.is_simulated(),
            )
            .await;
        }
        if matches.is_empty() {
            return finish(
                store,
                &id,
                BindingState::OutcomeUnknown,
                None,
                Some("readback_not_conclusive"),
                evidence,
                adapter.is_simulated(),
            )
            .await;
        }
        let candidate = &matches[0];
        return match adapter.read_channel(&candidate.channel_id).await {
            Ok(channel) if exact_owned(&channel, request, &id) => {
                finish(
                    store,
                    &id,
                    BindingState::Confirmed,
                    Some(&channel.channel_id),
                    None,
                    evidence,
                    adapter.is_simulated(),
                )
                .await
            }
            Ok(_) => {
                finish(
                    store,
                    &id,
                    BindingState::Conflict,
                    None,
                    Some("readback_mismatch"),
                    evidence,
                    adapter.is_simulated(),
                )
                .await
            }
            Err(_) => {
                finish(
                    store,
                    &id,
                    BindingState::OutcomeUnknown,
                    None,
                    Some("readback_unavailable"),
                    evidence,
                    adapter.is_simulated(),
                )
                .await
            }
        };
    }

    if adapter.revalidate(request).await.is_err() {
        return finish(
            store,
            &id,
            BindingState::Conflict,
            None,
            Some("preflight_conflict"),
            vec![],
            adapter.is_simulated(),
        )
        .await;
    }

    // 写之前先分页查找，任何已有候选都须人工冲突处理，绝不按名字收编。
    let (found, mut evidence) = lookup_exact(store, adapter, request, &id).await?;
    if !found.is_empty() {
        return finish(
            store,
            &id,
            BindingState::Conflict,
            None,
            Some("preexisting_candidate"),
            evidence,
            adapter.is_simulated(),
        )
        .await;
    }

    store
        .set_state(
            &id,
            BindingState::Submitting,
            None,
            None,
            &evidence,
            adapter.is_simulated(),
        )
        .await?;
    match adapter.create(request, &id).await {
        Ok(remote_id) => {
            if let Some(ref remote_id) = remote_id {
                let snapshot = adapter.read_channel(remote_id).await;
                match snapshot {
                    Ok(channel) => {
                        let ok = exact_owned(&channel, request, &id);
                        evidence.push(ReadbackEvidence {
                            page: None,
                            candidate_count: 1,
                            exact_check: "id".into(),
                            config_matches: config_matches(&channel, request),
                            ownership_matches: channel.managed_binding_ref.as_deref() == Some(&id),
                            status_enabled: channel.enabled,
                        });
                        if ok {
                            finish(
                                store,
                                &id,
                                BindingState::Confirmed,
                                Some(remote_id),
                                None,
                                evidence,
                                adapter.is_simulated(),
                            )
                            .await
                        } else {
                            finish(
                                store,
                                &id,
                                BindingState::Conflict,
                                None,
                                Some("readback_mismatch"),
                                evidence,
                                adapter.is_simulated(),
                            )
                            .await
                        }
                    }
                    Err(_) => {
                        finish(
                            store,
                            &id,
                            BindingState::OutcomeUnknown,
                            None,
                            Some("readback_unavailable"),
                            evidence,
                            adapter.is_simulated(),
                        )
                        .await
                    }
                }
            } else {
                resolve_after_submit(store, adapter, request, &id, evidence).await
            }
        }
        Err(SubmitError::DefinitelyNotSubmitted) => {
            finish(
                store,
                &id,
                BindingState::RetryableNotSubmitted,
                None,
                Some("definitely_not_submitted"),
                evidence,
                adapter.is_simulated(),
            )
            .await
        }
        Err(SubmitError::PermissionDenied) => {
            finish(
                store,
                &id,
                BindingState::Conflict,
                None,
                Some("permission_denied"),
                evidence,
                adapter.is_simulated(),
            )
            .await
        }
        Err(SubmitError::RejectedConflict) => {
            finish(
                store,
                &id,
                BindingState::Conflict,
                None,
                Some("remote_conflict"),
                evidence,
                adapter.is_simulated(),
            )
            .await
        }
        Err(SubmitError::OutcomeUnknown) => {
            resolve_after_submit(store, adapter, request, &id, evidence).await
        }
    }
}

async fn resolve_after_submit(
    store: &impl BindingStore,
    adapter: &impl BindingAdapter,
    request: &BindingRequest,
    id: &str,
    mut evidence: Vec<ReadbackEvidence>,
) -> Result<BindingResult, BindingError> {
    let (matches, mut readback) = lookup_exact(store, adapter, request, id).await?;
    evidence.append(&mut readback);
    if matches.len() > 1 {
        return finish(
            store,
            id,
            BindingState::Conflict,
            None,
            Some("multiple_candidates"),
            evidence,
            adapter.is_simulated(),
        )
        .await;
    }
    if matches.is_empty() {
        return finish(
            store,
            id,
            BindingState::OutcomeUnknown,
            None,
            Some("readback_not_conclusive"),
            evidence,
            adapter.is_simulated(),
        )
        .await;
    }
    let candidate = &matches[0];
    match adapter.read_channel(&candidate.channel_id).await {
        Ok(channel) if exact_owned(&channel, request, id) => {
            evidence.push(ReadbackEvidence {
                page: Some(candidate.page),
                candidate_count: 1,
                exact_check: "id".into(),
                config_matches: true,
                ownership_matches: true,
                status_enabled: channel.enabled,
            });
            finish(
                store,
                id,
                BindingState::Confirmed,
                Some(&channel.channel_id),
                None,
                evidence,
                adapter.is_simulated(),
            )
            .await
        }
        Ok(channel) => {
            evidence.push(ReadbackEvidence {
                page: Some(candidate.page),
                candidate_count: 1,
                exact_check: "id".into(),
                config_matches: config_matches(&channel, request),
                ownership_matches: channel.managed_binding_ref.as_deref() == Some(id),
                status_enabled: channel.enabled,
            });
            finish(
                store,
                id,
                BindingState::Conflict,
                None,
                Some("readback_mismatch"),
                evidence,
                adapter.is_simulated(),
            )
            .await
        }
        Err(_) => {
            finish(
                store,
                id,
                BindingState::OutcomeUnknown,
                None,
                Some("readback_unavailable"),
                evidence,
                adapter.is_simulated(),
            )
            .await
        }
    }
}

async fn lookup_exact(
    store: &impl BindingStore,
    adapter: &impl BindingAdapter,
    request: &BindingRequest,
    _id: &str,
) -> Result<(Vec<CandidateRef>, Vec<ReadbackEvidence>), BindingError> {
    let mut found = Vec::new();
    let mut evidence = Vec::new();
    let mut page = 1;
    loop {
        let result = adapter
            .list_page(request, page)
            .await
            .map_err(|_| BindingError::Unavailable)?;
        evidence.push(ReadbackEvidence {
            page: Some(page),
            candidate_count: result.candidates.len() as u32,
            exact_check: "paged_identifier_search".into(),
            config_matches: false,
            ownership_matches: false,
            status_enabled: false,
        });
        found.extend(result.candidates);
        if !result.has_more {
            break;
        }
        page = page.checked_add(1).ok_or(BindingError::Unavailable)?;
        if page > 10_000 {
            return Err(BindingError::Unavailable);
        }
    }
    let _ = store;
    Ok((found, evidence))
}

fn config_matches(c: &ChannelSnapshot, r: &BindingRequest) -> bool {
    c.instance == r.key.downstream_instance
        && c.group == r.group
        && c.models == [r.model.clone()]
        && c.multiplier == r.multiplier
}
fn exact_owned(c: &ChannelSnapshot, r: &BindingRequest, id: &str) -> bool {
    config_matches(c, r) && c.managed_binding_ref.as_deref() == Some(id) && c.enabled
}

async fn finish(
    store: &impl BindingStore,
    id: &str,
    state: BindingState,
    remote: Option<&str>,
    reason: Option<&str>,
    evidence: Vec<ReadbackEvidence>,
    simulated: bool,
) -> Result<BindingResult, BindingError> {
    store
        .set_state(id, state.clone(), remote, reason, &evidence, simulated)
        .await?;
    Ok(BindingResult {
        state,
        binding_id: id.to_owned(),
        remote_channel_id: remote.map(str::to_owned),
        reason: reason.map(str::to_owned),
        simulated,
        evidence,
    })
}
