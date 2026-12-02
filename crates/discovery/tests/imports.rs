#![cfg(feature = "postgres-integration")]
use api_manger_catalog::Catalog;
use api_manger_discovery::{Discovery, ImportRequest, SourceConfig, Status};
use serde_json::{Value, json};

fn config(id: &str, kind: &str) -> SourceConfig {
    serde_json::from_value(json!({"id":id,"kind":kind,"enabled":true,"permission":"approved_export","permission_reference":"fictional-grant","acquisition":"administrator_import"})).unwrap()
}
fn request(operation: &str, record: Value) -> ImportRequest {
    serde_json::from_value(json!({"operation_id":operation,"captured_at":"2026-12-01T00:00:00Z","status":"success","items":[{"stable_id":"site_one","detail_url":"https://feed.example.test/one","record":record}]})).unwrap()
}
fn price_record() -> Value {
    json!({"kind":"price_ai","name":"虚构导入站点","website_url":"https://import.example.test","facts":{"declared_models":[{"name":"fiction-model","price":"0.1","billing_unit":"request"}]}})
}

#[tokio::test]
async fn receipts_replay_atomically_keep_last_success_and_never_create_operational_data() {
    let pool = sqlx::PgPool::connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let service = Discovery::new(pool.clone());
    let cfg = config("price_fixture", "price_ai");
    let (a, b) = tokio::join!(
        service.import(&cfg, request("first", price_record())),
        service.import(&cfg, request("first", price_record()))
    );
    let first = a.unwrap();
    assert_eq!(first.status, Status::Success);
    assert_eq!(
        first.snapshots[0].snapshot_id,
        b.unwrap().snapshots[0].snapshot_id
    );
    let mut replay = request("second", price_record());
    replay.captured_at += chrono::Duration::hours(1);
    let second = service.import(&cfg, replay).await.unwrap();
    assert_eq!(
        first.snapshots[0].snapshot_id,
        second.snapshots[0].snapshot_id
    );
    let mut changed = price_record();
    changed["website_url"] = json!("https://changed-import.example.test");
    assert!(
        service
            .import(&cfg, request("first", changed.clone()))
            .await
            .is_err()
    );
    let changed = service
        .import(&cfg, request("third", changed))
        .await
        .unwrap();
    assert_eq!(first.snapshots[0].site_id, changed.snapshots[0].site_id);
    assert!(changed.snapshots[0].review_required);
    let cfg2 = config("veridrop_fixture", "veridrop");
    let detected = json!({"kind":"veridrop","label":"虚构检测站点","homepage":"https://import.example.test/","endpoint":"https://import.example.test/v1","detected_models":["detected-only"]});
    let other = service
        .import(&cfg2, request("one", detected))
        .await
        .unwrap();
    assert_eq!(first.snapshots[0].site_id, other.snapshots[0].site_id);
    let catalog = Catalog::new(pool.clone());
    let site = catalog.site(&first.snapshots[0].site_id).await.unwrap();
    assert_eq!(site.authorization_state, "unconfigured");
    assert_eq!(site.collection_state, "uncollected");
    assert_eq!(site.group_count, 0);
    for (operation, status) in [
        ("forbidden", Status::Forbidden),
        ("throttled", Status::RateLimited),
        ("failed", Status::Failed),
    ] {
        let failed = ImportRequest {
            operation_id: operation.into(),
            captured_at: chrono::Utc::now(),
            status: status.clone(),
            items: Vec::new(),
        };
        assert_eq!(service.import(&cfg, failed).await.unwrap().status, status);
        assert_eq!(
            service.receipts(&cfg.id).await.unwrap()["last_success"]["operation_id"],
            "third"
        );
    }
    let mut missing = cfg.clone();
    missing.permission_reference.clear();
    assert_eq!(
        service
            .import(&missing, request("no_permission", price_record()))
            .await
            .unwrap()
            .status,
        Status::MissingPermission
    );
    let mut disabled = cfg.clone();
    disabled.enabled = false;
    assert_eq!(
        service
            .import(&disabled, request("disabled", price_record()))
            .await
            .unwrap()
            .status,
        Status::Disabled
    );
    let mut malformed = price_record();
    malformed["facts"]["declared_models"][0]["price"] = json!("not-a-price");
    assert_eq!(
        service
            .import(&cfg, request("invalid", malformed))
            .await
            .unwrap()
            .status,
        Status::InvalidData
    );
    assert_eq!(
        service.receipts(&cfg.id).await.unwrap()["last_success"]["operation_id"],
        "third"
    );
    let after = catalog.site(&site.id).await.unwrap();
    assert_eq!(after.version, site.version);
    assert_eq!(after.authorization_state, site.authorization_state);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM catalog_sites WHERE name='虚构导入站点'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
    let detail = catalog.site_detail(&site.id).await.unwrap();
    let sources = detail["sources"].as_array().unwrap();
    assert!(sources.iter().any(
        |s| s["raw_snapshot"]["fields"]["detected_models"]["value"][0] == "detected-only"
            && s["raw_snapshot"]["fields"]["declared_models"]["state"] == "not_published"
    ));
    pool.close().await;
}

#[tokio::test]
async fn endpoint_only_stays_unconfirmed_and_invalid_batch_has_no_partial_writes() {
    let pool = sqlx::PgPool::connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let service = Discovery::new(pool.clone());
    let cfg = config("endpoint_fixture", "veridrop");
    let record = json!({"kind":"veridrop","label":"仅端点样本","endpoint":"https://shared-endpoint.example.test/v1"});
    let first = service
        .import(&cfg, request("one", record.clone()))
        .await
        .unwrap();
    assert!(first.snapshots[0].review_required);
    let second = service
        .import(&cfg, request("two", record.clone()))
        .await
        .unwrap();
    assert_eq!(first.snapshots[0].site_id, second.snapshots[0].site_id);
    let mut batch = request("invalid_batch", record.clone());
    batch.items[0].stable_id = "new_item".into();
    let mut bad = request("unused", record);
    bad.items[0].stable_id = "bad_item".into();
    bad.items[0].detail_url = "javascript:bad".into();
    batch.items.extend(bad.items);
    assert_eq!(
        service.import(&cfg, batch).await.unwrap().status,
        Status::InvalidData
    );
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM catalog_sources WHERE source='discovery:endpoint_fixture'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
    pool.close().await;
}
