#[path = "support/synthetic_authorization.rs"]
mod synthetic_authorization;
use api_manger_downstream::application::{
    BindingAdapter, BindingStore, ChannelSnapshot, Page, SubmitError,
};
use api_manger_downstream::domain::{
    BindingKey, BindingState, ClaimMode, ExistingOwner, OperationClaim, OwnershipProof,
    Reservation, StateChange,
};
use api_manger_downstream::simulation::{DeterministicAdapter, Scenario};
use api_manger_downstream::{BindingError, BindingRequest, BindingResult, bind};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, Ordering},
};
use synthetic_authorization::SyntheticAuthorization;
use tokio::sync::Notify;

struct StoreRow {
    binding_id: String,
    request_snapshot: serde_json::Value,
    approval_ref: String,
    state: BindingState,
    remote: Option<String>,
    claim: Option<OperationClaim>,
    result: Option<BindingResult>,
    next: u32,
}
struct MemoryStore {
    row: Mutex<Option<StoreRow>>,
}
impl MemoryStore {
    fn new() -> Self {
        Self {
            row: Mutex::new(None),
        }
    }

    fn expire_for_recovery(&self) {
        let mut slot = self.row.lock().unwrap();
        let row = slot.as_mut().unwrap();
        row.state = BindingState::OutcomeUnknown;
        row.claim = None;
    }
}
impl BindingStore for MemoryStore {
    async fn reserve(&self, request: &BindingRequest) -> Result<Reservation, BindingError> {
        let mut slot = self.row.lock().unwrap();
        let snapshot = request.write_snapshot()?;
        let row = slot.get_or_insert_with(|| StoreRow {
            binding_id: "local-binding-1".into(),
            request_snapshot: snapshot.clone(),
            approval_ref: request.approval_ref.clone(),
            state: BindingState::RetryableNotSubmitted,
            remote: None,
            claim: None,
            result: None,
            next: 0,
        });
        if row.request_snapshot != snapshot || row.approval_ref != request.approval_ref {
            return Err(BindingError::Conflict);
        }
        if row.state == BindingState::Conflict {
            return Ok(Reservation::Existing(row.result.clone().unwrap()));
        }
        if let Some(active_claim) = &row.claim {
            return Ok(Reservation::InProgress {
                binding_id: row.binding_id.clone(),
                operation_id: active_claim.operation_id.clone(),
            });
        }
        row.next += 1;
        let mode = if row.state == BindingState::RetryableNotSubmitted {
            ClaimMode::Submit
        } else if matches!(row.state, BindingState::Confirmed | BindingState::Unchanged) {
            ClaimMode::Verify
        } else {
            ClaimMode::Readback
        };
        let claim = OperationClaim {
            binding_id: row.binding_id.clone(),
            operation_id: format!("op-{}", row.next),
            fencing_token: format!("fence-{}", row.next),
            mode,
            remote_channel_id: row.remote.clone(),
        };
        row.state = if mode == ClaimMode::Submit {
            BindingState::Submitting
        } else {
            BindingState::OutcomeUnknown
        };
        row.claim = Some(claim.clone());
        Ok(Reservation::Claimed(claim))
    }
    async fn transition(
        &self,
        claim: &OperationClaim,
        change: &StateChange,
    ) -> Result<(), BindingError> {
        let mut slot = self.row.lock().unwrap();
        let row = slot.as_mut().ok_or(BindingError::Unavailable)?;
        if row.claim.as_ref() != Some(claim) {
            return Err(BindingError::StaleClaim);
        }
        row.remote = change.remote_id.clone().or_else(|| row.remote.clone());
        row.state = change.state.clone();
        let result = BindingResult {
            state: change.state.clone(),
            binding_id: claim.binding_id.clone(),
            operation_id: Some(claim.operation_id.clone()),
            remote_channel_id: row.remote.clone(),
            reason: change.reason.clone(),
            simulated: change.simulated,
            evidence: change.evidence.clone(),
        };
        row.result = Some(result);
        if !change.keep_claim {
            row.claim = None
        }
        Ok(())
    }
}

fn request() -> BindingRequest {
    BindingRequest {
        request_id: "request-1".into(),
        approval_ref: "approval-7".into(),
        approval_version: 3,
        rule_version: 4,
        plan_version: 2,
        quote_id: "quote-41".into(),
        key: BindingKey {
            downstream_instance: "instance-a".into(),
            target_group: "group-a".into(),
            upstream_line_id: "line-9".into(),
            model_id: "model-2".into(),
        },
        channel_name: "managed-model-2".into(),
        model: "vendor/model-2".into(),
        group: "group-a".into(),
        multiplier: "0.2".into(),
        confirmed_tags: vec!["codex_plus".into()],
        authorized: true,
        passed: true,
        listed: true,
        target_permission: true,
        single_model_single_group: true,
        existing_owner: ExistingOwner::None,
    }
}

struct BlockingAdapter {
    started: Notify,
    release: Notify,
    creates: AtomicU32,
    request: Mutex<Option<BindingRequest>>,
    owner: Mutex<Option<String>>,
}
impl BlockingAdapter {
    fn new() -> Self {
        Self {
            started: Notify::new(),
            release: Notify::new(),
            creates: AtomicU32::new(0),
            request: Mutex::new(None),
            owner: Mutex::new(None),
        }
    }
}
impl BindingAdapter for BlockingAdapter {
    async fn revalidate(&self, _: &BindingRequest) -> Result<(), SubmitError> {
        Ok(())
    }
    async fn list_page(&self, _: &BindingRequest, _: u32) -> Result<Page, SubmitError> {
        Ok(Page {
            candidates: vec![],
            has_more: false,
        })
    }
    async fn read_channel(
        &self,
        id: &str,
        expected_binding_id: &str,
    ) -> Result<ChannelSnapshot, SubmitError> {
        let r = self
            .request
            .lock()
            .unwrap()
            .clone()
            .ok_or(SubmitError::RejectedConflict)?;
        let multiplier = r.normalized_multiplier().unwrap();
        Ok(ChannelSnapshot {
            channel_id: id.into(),
            instance: r.key.downstream_instance,
            group: r.group,
            models: vec![r.model],
            upstream_line_id: r.key.upstream_line_id,
            channel_name: r.channel_name,
            multiplier,
            enabled: true,
            ownership: OwnershipProof::LocalBinding(
                self.owner
                    .lock()
                    .unwrap()
                    .clone()
                    .filter(|owner| owner == expected_binding_id)
                    .unwrap_or_default(),
            ),
        })
    }
    async fn create(
        &self,
        r: &BindingRequest,
        binding_id: &str,
    ) -> Result<Option<String>, SubmitError> {
        self.creates.fetch_add(1, Ordering::SeqCst);
        *self.request.lock().unwrap() = Some(r.clone());
        *self.owner.lock().unwrap() = Some(binding_id.into());
        self.started.notify_one();
        self.release.notified().await;
        Ok(Some("blocking-remote-id".into()))
    }
    fn is_simulated(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn second_producer_during_blocked_create_gets_in_progress_without_read_or_write() {
    let store = Arc::new(SyntheticAuthorization::new(MemoryStore::new()));
    let adapter = Arc::new(BlockingAdapter::new());
    let req = request();
    let started = adapter.started.notified();
    tokio::pin!(started);
    let first = {
        let store = store.clone();
        let adapter = adapter.clone();
        let req = req.clone();
        tokio::spawn(async move { bind(&*store, &*adapter, &req).await.unwrap() })
    };
    started.await;
    let second = bind(&*store, &*adapter, &req).await.unwrap();
    assert_eq!(second.state, BindingState::InProgress);
    let active_operation = store
        .row
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .claim
        .as_ref()
        .unwrap()
        .operation_id
        .clone();
    assert_eq!(
        second.operation_id.as_deref(),
        Some(active_operation.as_str())
    );
    assert_eq!(adapter.creates.load(Ordering::SeqCst), 1);
    adapter.release.notify_one();
    assert_eq!(first.await.unwrap().state, BindingState::Confirmed);
}

#[tokio::test]
async fn success_without_id_uses_paged_search_and_precise_readback_once() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::PagedReadback);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::Confirmed);
    assert!(result.simulated);
    assert_eq!(adapter.calls().creates, 1);
    assert_eq!(adapter.calls().point_reads, 1);
    assert_eq!(adapter.calls().pages, 3);
}

#[tokio::test]
async fn unknown_submit_never_blindly_retries() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::TimeoutAfterSubmit);
    let first = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(first.state, BindingState::Confirmed);
    let second = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(second.state, BindingState::Unchanged);
    assert_eq!(adapter.calls().creates, 1);
    assert_eq!(adapter.calls().point_reads, 2);
}

#[tokio::test]
async fn later_verification_detects_remote_change_and_does_not_rewrite() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::SuccessWithId);
    let req = request();
    let first = bind(&store, &adapter, &req).await.unwrap();
    assert_eq!(first.state, BindingState::Confirmed);
    adapter.change_model(
        first.remote_channel_id.as_deref().unwrap(),
        "manual/changed",
    );
    let second = bind(&store, &adapter, &req).await.unwrap();
    assert_eq!(second.state, BindingState::Conflict);
    assert_eq!(adapter.calls().creates, 1);
}

#[tokio::test]
async fn verification_compares_numeric_multiplier_by_normalized_value() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::SuccessWithId);
    let req = request();
    let first = bind(&store, &adapter, &req).await.unwrap();
    adapter.change_multiplier(first.remote_channel_id.as_deref().unwrap(), "0.2000");
    let second = bind(&store, &adapter, &req).await.unwrap();
    assert_eq!(second.state, BindingState::Unchanged);
    assert_eq!(adapter.calls().creates, 1);
}

#[tokio::test]
async fn confirmed_only_after_exact_owned_configuration_is_read() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::RemoteChanged);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::Conflict);
    assert_eq!(adapter.calls().creates, 1);
    assert_eq!(adapter.calls().point_reads, 1);
}

#[tokio::test]
async fn invalid_approval_or_existing_manual_owner_stops_before_external_calls() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::SuccessWithId);
    let mut req = request();
    req.existing_owner = ExistingOwner::Manual;
    assert_eq!(
        bind(&store, &adapter, &req).await.unwrap_err(),
        BindingError::Conflict
    );
    assert_eq!(adapter.calls().creates, 0);
    assert_eq!(adapter.calls().revalidate, 0);
}

#[tokio::test]
async fn confirmed_state_has_one_write_and_distinguishes_permission_denial() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::PermissionDenied);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::Conflict);
    assert_eq!(result.reason.as_deref(), Some("permission_denied"));
    assert_eq!(adapter.calls().creates, 1);
}

#[tokio::test]
async fn one_empty_readback_after_possible_submit_stays_unknown_and_never_retries() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::TimeoutAfterSubmitInvisible);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::OutcomeUnknown);
    let second = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(second.state, BindingState::OutcomeUnknown);
    assert_eq!(adapter.calls().creates, 1);
}

#[tokio::test]
async fn definite_pre_submit_timeout_does_not_read_or_guess_remote_state() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::TimeoutBeforeSubmit);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::RetryableNotSubmitted);
    assert_eq!(adapter.calls().creates, 1);
    assert_eq!(adapter.calls().point_reads, 0);
}

#[tokio::test]
async fn multiple_remote_candidates_are_an_explicit_conflict() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::MultipleCandidates);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::Conflict);
    assert_eq!(
        result.reason.as_deref(),
        Some("multiple_ambiguous_candidates")
    );
    assert_eq!(adapter.calls().creates, 1);
}

#[test]
fn approval_without_confirmed_tags_is_rejected() {
    let mut request = request();
    request.confirmed_tags.clear();
    assert_eq!(request.validate(), Err(BindingError::InvalidRequest));
}

#[tokio::test]
async fn preflight_page_failure_is_retryable_not_submitted_with_safe_evidence() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::PreflightPageTimeout);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::RetryableNotSubmitted);
    assert_eq!(adapter.calls().creates, 0);
    assert_eq!(
        result.evidence.last().map(|e| e.exact_check.as_str()),
        Some("page_unavailable")
    );
}

#[tokio::test]
async fn post_submit_page_failure_persists_unknown_and_never_resends() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::PostSubmitPageTimeout);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::OutcomeUnknown);
    assert_eq!(adapter.calls().creates, 1);
    assert!(
        result
            .evidence
            .iter()
            .any(|e| e.exact_check == "page_unavailable")
    );
    let second = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(second.state, BindingState::OutcomeUnknown);
    assert_eq!(adapter.calls().creates, 1);
}

#[tokio::test]
async fn point_read_must_match_id_and_trusted_owner() {
    for scenario in [
        Scenario::WrongPointReadId,
        Scenario::UnprovenOwnership,
        Scenario::RemoteDisabled,
    ] {
        let result = bind(
            &SyntheticAuthorization::new(MemoryStore::new()),
            &DeterministicAdapter::new(scenario),
            &request(),
        )
        .await
        .unwrap();
        assert_eq!(result.state, BindingState::Conflict, "{scenario:?}");
    }
}

#[tokio::test]
async fn same_model_on_another_upstream_line_does_not_block_binding() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::SuccessWithId);
    let req = request();
    adapter.seed_other_line("other-line-channel", &req);
    let result = bind(&store, &adapter, &req).await.unwrap();
    assert_eq!(result.state, BindingState::Confirmed);
    assert_eq!(adapter.calls().creates, 1);
}

#[tokio::test]
async fn same_name_manual_channel_is_preserved_and_conflicted() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::ManualSameName);
    let req = request();
    adapter.seed_manual_channel("manual-channel", &req);
    let result = bind(&store, &adapter, &req).await.unwrap();
    assert_eq!(result.state, BindingState::Conflict);
    assert_eq!(adapter.calls().creates, 0);
}

#[tokio::test]
async fn manually_disabled_same_name_channel_is_never_enabled_or_rewritten() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::ManualSameName);
    let req = request();
    adapter.seed_manual_channel_state("manual-disabled", &req, false);
    let result = bind(&store, &adapter, &req).await.unwrap();
    assert_eq!(result.state, BindingState::Conflict);
    assert_eq!(adapter.calls().creates, 0);
}

#[test]
fn multiplier_snapshot_is_canonical_and_write_parameters_are_immutable() {
    let mut original = request();
    original.multiplier = "0.20000000000000".into();
    let snapshot = original.write_snapshot().unwrap();
    assert_eq!(snapshot["multiplier"], "0.2");
    let mut changed = original.clone();
    changed.channel_name = "different-name".into();
    assert_ne!(snapshot, changed.write_snapshot().unwrap());
    let mut changed_quote = original.clone();
    changed_quote.quote_id = "quote-next".into();
    assert_ne!(snapshot, changed_quote.write_snapshot().unwrap());
}

#[tokio::test]
async fn changed_approval_parameters_cannot_reuse_a_retryable_intent() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let original = request();
    let Reservation::Claimed(claim) = store.reserve(&original).await.unwrap() else {
        panic!("expected claim")
    };
    store
        .transition(
            &claim,
            &StateChange {
                state: BindingState::RetryableNotSubmitted,
                remote_id: None,
                reason: Some("preflight".into()),
                evidence: vec![],
                simulated: true,
                keep_claim: false,
            },
        )
        .await
        .unwrap();
    let mut changed = original;
    changed.channel_name = "changed-channel".into();
    assert_eq!(
        store.reserve(&changed).await.unwrap_err(),
        BindingError::Conflict
    );
}

#[tokio::test]
async fn expired_claim_gets_new_fence_and_old_holder_cannot_write() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let req = request();
    let Reservation::Claimed(old) = store.reserve(&req).await.unwrap() else {
        panic!("expected first claim")
    };
    store.expire_for_recovery();
    let Reservation::Claimed(current) = store.reserve(&req).await.unwrap() else {
        panic!("expected recovery claim")
    };
    assert_eq!(current.mode, ClaimMode::Readback);
    assert_ne!(old.fencing_token, current.fencing_token);
    assert_eq!(
        store
            .transition(
                &old,
                &StateChange {
                    state: BindingState::Confirmed,
                    remote_id: Some("stale-id".into()),
                    reason: None,
                    evidence: vec![],
                    simulated: true,
                    keep_claim: false
                }
            )
            .await
            .unwrap_err(),
        BindingError::StaleClaim
    );
    store
        .transition(
            &current,
            &StateChange {
                state: BindingState::OutcomeUnknown,
                remote_id: None,
                reason: Some("no-result".into()),
                evidence: vec![],
                simulated: true,
                keep_claim: false,
            },
        )
        .await
        .unwrap();
    let row = store.row.lock().unwrap();
    assert_eq!(row.as_ref().unwrap().state, BindingState::OutcomeUnknown);
}

#[tokio::test]
async fn default_submit_authorization_denies_after_successful_preflight() {
    let store = MemoryStore::new();
    let adapter = DeterministicAdapter::new(Scenario::SuccessWithId);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(adapter.calls().revalidate, 1);
    assert_eq!(adapter.calls().pages, 1);
    assert_eq!(adapter.calls().creates, 0);
    assert_eq!(adapter.calls().point_reads, 0);
    assert_eq!(result.state, BindingState::Conflict);
    assert_eq!(
        result.reason.as_deref(),
        Some("current_permission_or_intent_changed")
    );
    let row = store.row.lock().unwrap();
    assert_eq!(row.as_ref().unwrap().state, BindingState::Conflict);
    assert!(row.as_ref().unwrap().claim.is_none());
    assert_eq!(
        row.as_ref().unwrap().result.as_ref().unwrap().reason,
        result.reason
    );
}

#[tokio::test]
async fn explicit_submit_denial_preserves_fixed_conflict_without_create() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    store.allowed.store(false, Ordering::SeqCst);
    let adapter = DeterministicAdapter::new(Scenario::SuccessWithId);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(adapter.calls().revalidate, 1);
    assert_eq!(adapter.calls().pages, 1);
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
    assert_eq!(adapter.calls().creates, 0);
    assert_eq!(result.state, BindingState::Conflict);
    assert_eq!(
        result.reason.as_deref(),
        Some("current_permission_or_intent_changed")
    );
}

#[tokio::test]
async fn explicit_fixture_permission_does_not_gate_confirmed_readback() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::SuccessWithId);
    assert_eq!(
        bind(&store, &adapter, &request()).await.unwrap().state,
        BindingState::Confirmed
    );
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
    // 裸存储缺省拒绝创建，但已确认状态仍可精确回查。
    assert_eq!(
        bind(&store.inner, &adapter, &request())
            .await
            .unwrap()
            .state,
        BindingState::Unchanged
    );
    store.allowed.store(false, Ordering::SeqCst);
    assert_eq!(
        bind(&store, &adapter, &request()).await.unwrap().state,
        BindingState::Unchanged
    );
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
    assert_eq!(adapter.calls().creates, 1);
    assert_eq!(adapter.calls().point_reads, 3);
}

#[tokio::test]
async fn unknown_readback_never_requests_submit_permission_or_recreates() {
    let store = SyntheticAuthorization::new(MemoryStore::new());
    let adapter = DeterministicAdapter::new(Scenario::TimeoutAfterSubmitInvisible);
    assert_eq!(
        bind(&store, &adapter, &request()).await.unwrap().state,
        BindingState::OutcomeUnknown
    );
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
    let before = adapter.calls();
    assert_eq!(
        bind(&store.inner, &adapter, &request())
            .await
            .unwrap()
            .state,
        BindingState::OutcomeUnknown
    );
    store.allowed.store(false, Ordering::SeqCst);
    assert_eq!(
        bind(&store, &adapter, &request()).await.unwrap().state,
        BindingState::OutcomeUnknown
    );
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
    assert_eq!(adapter.calls().creates, 1);
    assert!(adapter.calls().pages > before.pages);
}
