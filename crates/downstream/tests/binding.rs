use api_manger_downstream::application::BindingStore;
use api_manger_downstream::domain::{BindingKey, ExistingOwner, ReadbackEvidence};
use api_manger_downstream::simulation::{DeterministicAdapter, Scenario};
use api_manger_downstream::{BindingError, BindingRequest, BindingResult, BindingState, bind};
use std::sync::Mutex;

struct MemoryStore {
    row: Mutex<Option<BindingResult>>,
}
impl MemoryStore {
    fn new() -> Self {
        Self {
            row: Mutex::new(None),
        }
    }
}
impl BindingStore for MemoryStore {
    async fn reserve(
        &self,
        _: &BindingRequest,
    ) -> Result<(String, Option<BindingResult>), BindingError> {
        let mut row = self.row.lock().unwrap();
        if let Some(existing) = row.as_ref() {
            return Ok((existing.binding_id.clone(), Some(existing.clone())));
        }
        let id = "local-binding-1".to_owned();
        *row = Some(BindingResult {
            state: BindingState::IntentRecorded,
            binding_id: id.clone(),
            remote_channel_id: None,
            reason: None,
            simulated: true,
            evidence: vec![],
        });
        Ok((id, None))
    }
    async fn set_state(
        &self,
        id: &str,
        state: BindingState,
        remote: Option<&str>,
        reason: Option<&str>,
        evidence: &[ReadbackEvidence],
        simulated: bool,
    ) -> Result<(), BindingError> {
        *self.row.lock().unwrap() = Some(BindingResult {
            state,
            binding_id: id.into(),
            remote_channel_id: remote.map(str::to_owned),
            reason: reason.map(str::to_owned),
            simulated,
            evidence: evidence.to_vec(),
        });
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

#[tokio::test]
async fn success_without_id_uses_paged_search_and_precise_readback_once() {
    let store = MemoryStore::new();
    let adapter = DeterministicAdapter::new(Scenario::PagedReadback);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::Confirmed);
    assert!(result.simulated);
    assert_eq!(adapter.calls().creates, 1);
    assert_eq!(adapter.calls().point_reads, 1);
    assert_eq!(adapter.calls().pages, 4);
}

#[tokio::test]
async fn unknown_submit_never_blindly_retries() {
    let store = MemoryStore::new();
    let adapter = DeterministicAdapter::new(Scenario::TimeoutAfterSubmit);
    let first = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(first.state, BindingState::Confirmed);
    let second = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(second.state, BindingState::Unchanged);
    assert_eq!(adapter.calls().creates, 1);
    assert_eq!(adapter.calls().point_reads, 2);
}

#[tokio::test]
async fn confirmed_only_after_exact_owned_configuration_is_read() {
    let store = MemoryStore::new();
    let adapter = DeterministicAdapter::new(Scenario::RemoteChanged);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::Conflict);
    assert_eq!(adapter.calls().creates, 1);
    assert_eq!(adapter.calls().point_reads, 1);
}

#[tokio::test]
async fn invalid_approval_or_existing_manual_owner_stops_before_external_calls() {
    let store = MemoryStore::new();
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
    let store = MemoryStore::new();
    let adapter = DeterministicAdapter::new(Scenario::PermissionDenied);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::Conflict);
    assert_eq!(result.reason.as_deref(), Some("permission_denied"));
    assert_eq!(adapter.calls().creates, 1);
}

#[tokio::test]
async fn one_empty_readback_after_possible_submit_stays_unknown_and_never_retries() {
    let store = MemoryStore::new();
    let adapter = DeterministicAdapter::new(Scenario::TimeoutAfterSubmitInvisible);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::OutcomeUnknown);
    let second = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(second.state, BindingState::OutcomeUnknown);
    assert_eq!(adapter.calls().creates, 1);
}

#[tokio::test]
async fn definite_pre_submit_timeout_does_not_read_or_guess_remote_state() {
    let store = MemoryStore::new();
    let adapter = DeterministicAdapter::new(Scenario::TimeoutBeforeSubmit);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::RetryableNotSubmitted);
    assert_eq!(adapter.calls().creates, 1);
    assert_eq!(adapter.calls().point_reads, 0);
}

#[tokio::test]
async fn multiple_remote_candidates_are_an_explicit_conflict() {
    let store = MemoryStore::new();
    let adapter = DeterministicAdapter::new(Scenario::MultipleCandidates);
    let result = bind(&store, &adapter, &request()).await.unwrap();
    assert_eq!(result.state, BindingState::Conflict);
    assert_eq!(result.reason.as_deref(), Some("multiple_candidates"));
    assert_eq!(adapter.calls().creates, 1);
}
