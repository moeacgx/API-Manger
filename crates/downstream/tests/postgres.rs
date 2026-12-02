#![cfg(feature = "postgres-integration")]
use api_manger_downstream::application::{
    BindingAdapter, BindingStore, ChannelSnapshot, Page, SubmitError,
};
use api_manger_downstream::domain::{
    BindingKey, ClaimMode, ExistingOwner, OwnershipProof, Reservation, StateChange,
};
use api_manger_downstream::simulation::{DeterministicAdapter, Scenario};
use api_manger_downstream::{
    BindingError, BindingRequest, BindingState, bind, postgres::PostgresBindingStore,
};
use api_manger_runtime::DatabaseConfig;
use chrono::Utc;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use tokio::sync::Notify;

fn request(suffix: &str) -> BindingRequest {
    BindingRequest {
        request_id: format!("request-{suffix}"),
        approval_ref: format!("approval-{suffix}"),
        approval_version: 1,
        rule_version: 1,
        plan_version: 1,
        quote_id: format!("quote-{suffix}"),
        key: BindingKey {
            downstream_instance: "isolated-instance".into(),
            target_group: "isolated-group".into(),
            upstream_line_id: format!("line-{suffix}"),
            model_id: "model-a".into(),
        },
        channel_name: "managed-model-a".into(),
        model: "vendor/model-a".into(),
        group: "isolated-group".into(),
        multiplier: "0.2".into(),
        confirmed_tags: vec!["confirmed_tag".into()],
        authorized: true,
        passed: true,
        listed: true,
        target_permission: true,
        single_model_single_group: true,
        existing_owner: ExistingOwner::None,
    }
}

struct BlockedCreate {
    entered: Notify,
    release: Notify,
    count: AtomicU32,
    request: tokio::sync::Mutex<Option<BindingRequest>>,
    owner: tokio::sync::Mutex<Option<String>>,
}
impl BlockedCreate {
    fn new() -> Self {
        Self {
            entered: Notify::new(),
            release: Notify::new(),
            count: AtomicU32::new(0),
            request: tokio::sync::Mutex::new(None),
            owner: tokio::sync::Mutex::new(None),
        }
    }
}
impl BindingAdapter for BlockedCreate {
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
        let req = self
            .request
            .lock()
            .await
            .clone()
            .ok_or(SubmitError::RejectedConflict)?;
        let multiplier = req.normalized_multiplier().unwrap();
        Ok(ChannelSnapshot {
            channel_id: id.into(),
            instance: req.key.downstream_instance,
            group: req.group,
            models: vec![req.model],
            upstream_line_id: req.key.upstream_line_id,
            channel_name: req.channel_name,
            multiplier,
            enabled: true,
            ownership: OwnershipProof::LocalBinding(
                self.owner
                    .lock()
                    .await
                    .clone()
                    .filter(|owner| owner == expected_binding_id)
                    .unwrap_or_default(),
            ),
        })
    }
    async fn create(
        &self,
        req: &BindingRequest,
        binding_id: &str,
    ) -> Result<Option<String>, SubmitError> {
        self.count.fetch_add(1, Ordering::SeqCst);
        *self.request.lock().await = Some(req.clone());
        *self.owner.lock().await = Some(binding_id.into());
        self.entered.notify_one();
        self.release.notified().await;
        Ok(Some("fixture-remote-id".into()))
    }
    fn is_simulated(&self) -> bool {
        true
    }
}

async fn cleanup(pool: &sqlx::PgPool, id: &str) {
    sqlx::query("DELETE FROM downstream_binding_audit WHERE binding_id=$1")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM downstream_binding_intents WHERE id=$1")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn isolated_postgres_fences_concurrent_and_expired_producers() {
    let pool = DatabaseConfig::from_env()
        .expect("CI 必须提供隔离 PostgreSQL")
        .pool();
    let store = Arc::new(PostgresBindingStore::new(pool.clone()));
    let suffix = Utc::now().timestamp_nanos_opt().unwrap().to_string();
    let req = request(&suffix);
    let adapter = Arc::new(BlockedCreate::new());
    let entered = adapter.entered.notified();
    tokio::pin!(entered);
    let first = {
        let store = store.clone();
        let adapter = adapter.clone();
        let req = req.clone();
        tokio::spawn(async move { bind(&*store, &*adapter, &req).await.unwrap() })
    };
    entered.await;
    let duplicate = bind(&*store, &*adapter, &req).await.unwrap();
    assert_eq!(duplicate.state, BindingState::InProgress);
    let current_operation: String = sqlx::query_scalar(
        "SELECT current_operation_id FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&req.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        duplicate.operation_id.as_deref(),
        Some(current_operation.as_str())
    );
    assert_eq!(adapter.count.load(Ordering::SeqCst), 1);
    adapter.release.notify_one();
    let first_result = first.await.unwrap();
    assert_eq!(first_result.state, BindingState::Confirmed);
    assert_eq!(adapter.count.load(Ordering::SeqCst), 1);
    let transition_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM downstream_binding_audit WHERE operation_id=$1")
            .bind(first_result.operation_id.unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(transition_count >= 4);
    let id = sqlx::query_scalar::<_, String>(
        "SELECT id FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&req.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();

    let Reservation::Claimed(old) = store.reserve(&req).await.unwrap() else {
        panic!("confirmed binding must be re-read under a new claim")
    };
    assert_eq!(old.mode, ClaimMode::Verify);
    sqlx::query(
        "UPDATE downstream_binding_intents SET claim_until=now()-interval '1 second' WHERE id=$1",
    )
    .bind(&id)
    .execute(&pool)
    .await
    .unwrap();
    let Reservation::Claimed(current) = store.reserve(&req).await.unwrap() else {
        panic!("expired verifier must be fenced and reclaimed")
    };
    assert_ne!(old.operation_id, current.operation_id);
    assert_eq!(current.mode, ClaimMode::Readback);
    assert_eq!(
        store
            .transition(
                &old,
                &StateChange {
                    state: BindingState::Conflict,
                    remote_id: None,
                    reason: Some("late".into()),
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
                reason: Some("recovery_pending".into()),
                evidence: vec![],
                simulated: true,
                keep_claim: false,
            },
        )
        .await
        .unwrap();
    let state =
        sqlx::query_scalar::<_, String>("SELECT state FROM downstream_binding_intents WHERE id=$1")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "outcome_unknown");
    let mut changed = req.clone();
    changed.channel_name = "different-write".into();
    assert_eq!(
        store.reserve(&changed).await.unwrap_err(),
        BindingError::Conflict
    );
    cleanup(&pool, &id).await;
    pool.close().await;
}

#[tokio::test]
async fn isolated_postgres_distinguishes_preflight_and_post_submit_page_failures() {
    let pool = DatabaseConfig::from_env()
        .expect("CI 必须提供隔离 PostgreSQL")
        .pool();
    let store = PostgresBindingStore::new(pool.clone());
    let suffix = Utc::now().timestamp_nanos_opt().unwrap().to_string();
    let pre = request(&format!("pre-{suffix}"));
    let pre_result = bind(
        &store,
        &DeterministicAdapter::new(Scenario::PreflightPageTimeout),
        &pre,
    )
    .await
    .unwrap();
    assert_eq!(pre_result.state, BindingState::RetryableNotSubmitted);
    let pre_state = sqlx::query_scalar::<_, String>(
        "SELECT state FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&pre.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pre_state, "retryable_not_submitted");
    let pre_id = sqlx::query_scalar::<_, String>(
        "SELECT id FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&pre.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    let pre_evidence: serde_json::Value =
        sqlx::query_scalar("SELECT result->'evidence' FROM downstream_binding_intents WHERE id=$1")
            .bind(&pre_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        pre_evidence
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["exact_check"] == "page_unavailable")
    );
    cleanup(&pool, &pre_id).await;

    let post = request(&format!("post-{suffix}"));
    let post_adapter = DeterministicAdapter::new(Scenario::PostSubmitPageTimeout);
    let post_result = bind(&store, &post_adapter, &post).await.unwrap();
    assert_eq!(post_result.state, BindingState::OutcomeUnknown);
    assert_eq!(post_adapter.calls().creates, 1);
    let post_state = sqlx::query_scalar::<_, String>(
        "SELECT state FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&post.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(post_state, "outcome_unknown");
    let post_id = sqlx::query_scalar::<_, String>(
        "SELECT id FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&post.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    let post_evidence: serde_json::Value =
        sqlx::query_scalar("SELECT result->'evidence' FROM downstream_binding_intents WHERE id=$1")
            .bind(&post_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        post_evidence
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["exact_check"] == "page_unavailable")
    );
    let Reservation::Claimed(recovery) = store.reserve(&post).await.unwrap() else {
        panic!("post-submit unknown must enter read-only recovery")
    };
    assert_eq!(recovery.mode, ClaimMode::Readback);
    assert_eq!(post_adapter.calls().creates, 1);
    cleanup(&pool, &recovery.binding_id).await;
    pool.close().await;
}
