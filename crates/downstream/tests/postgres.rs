#![cfg(feature = "postgres-integration")]
use api_manger_downstream::application::BindingStore;
use api_manger_downstream::domain::{BindingKey, ExistingOwner};
use api_manger_downstream::{BindingRequest, BindingState, postgres::PostgresBindingStore};
use api_manger_runtime::DatabaseConfig;
use chrono::Utc;

fn request(suffix: &str) -> BindingRequest {
    BindingRequest {
        request_id: format!("request-{suffix}"),
        approval_ref: format!("approval-{suffix}"),
        approval_version: 1,
        rule_version: 1,
        plan_version: 1,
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

#[tokio::test]
async fn isolated_postgres_reserves_once_and_persists_terminal_result() {
    let pool = DatabaseConfig::from_env()
        .expect("必须由 CI 提供隔离 PostgreSQL")
        .pool();
    let store = PostgresBindingStore::new(pool.clone());
    let suffix = Utc::now().timestamp_nanos_opt().unwrap().to_string();
    let req = request(&suffix);
    let (id, first) = store.reserve(&req).await.unwrap();
    assert!(first.is_none());
    let (same_id, duplicate) = store.reserve(&req).await.unwrap();
    assert_eq!(same_id, id);
    assert_eq!(duplicate.unwrap().state, BindingState::OutcomeUnknown);
    store
        .set_state(
            &id,
            BindingState::Confirmed,
            Some("fixture-remote-id"),
            None,
            &[],
            true,
        )
        .await
        .unwrap();
    let (_, replay) = store.reserve(&req).await.unwrap();
    let replay = replay.unwrap();
    assert_eq!(replay.state, BindingState::Confirmed);
    assert_eq!(
        replay.remote_channel_id.as_deref(),
        Some("fixture-remote-id")
    );
    sqlx::query("DELETE FROM downstream_binding_audit WHERE binding_id=$1")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM downstream_binding_intents WHERE id=$1")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
}
