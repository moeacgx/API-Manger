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

#[tokio::test]
async fn receipt_order_follows_serialized_writes_not_transaction_start_or_observation_time() {
    let pool = sqlx::PgPool::connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let service = Discovery::new(pool.clone());
    let cfg = config("receipt_order_fixture", "price_ai");
    // 模拟先启动、最后取得导入锁的事务，旧 now() 默认值会让它排在前次写入之前。
    let mut early = pool.begin().await.unwrap();
    let early_start: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT now()")
        .fetch_one(&mut *early)
        .await
        .unwrap();
    let mut first_request = request("z_first", price_record());
    first_request.captured_at += chrono::Duration::days(30);
    let first = service.import(&cfg, first_request).await.unwrap();
    let first_recorded: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT recorded_at FROM discovery_operations WHERE source_id=$1 AND operation_id='z_first'").bind(&cfg.id).fetch_one(&pool).await.unwrap();
    assert!(early_start < first_recorded);
    sqlx::query("SELECT pg_advisory_xact_lock(20003)")
        .execute(&mut *early)
        .await
        .unwrap();
    let mut second = serde_json::to_value(&first).unwrap();
    second["operation_id"] = json!("a_second");
    second["captured_at"] = json!("2025-01-01T00:00:00Z");
    // 只在隔离夹具中控制事务开始时间；使用真实表默认值模拟晚取得写锁的服务提交。
    sqlx::query("INSERT INTO discovery_operations(source_id,operation_id,request_hash,status,receipt) VALUES($1,'a_second','fixture','success',$2)")
        .bind(&cfg.id).bind(&second).execute(&mut *early).await.unwrap();
    early.commit().await.unwrap();
    let receipts = service.receipts(&cfg.id).await.unwrap();
    assert_eq!(
        receipts["latest"], second,
        "晚取得导入锁并提交的操作必须排在前面"
    );
    assert_eq!(receipts["last_success"], second);
    // 墙上时钟倒退或相同审计时间不能覆盖已确定的导入顺序。
    sqlx::query(
        "UPDATE discovery_operations SET recorded_at='2100-01-01T00:00:00Z' WHERE source_id=$1",
    )
    .bind(&cfg.id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(service.receipts(&cfg.id).await.unwrap()["latest"], second);
    let failure = ImportRequest {
        operation_id: "a_failed".into(),
        captured_at: "2024-01-01T00:00:00Z".parse().unwrap(),
        status: Status::Forbidden,
        items: vec![],
    };
    service.import(&cfg, failure).await.unwrap();
    let receipts = service.receipts(&cfg.id).await.unwrap();
    assert_eq!(receipts["latest"]["operation_id"], "a_failed");
    assert_eq!(receipts["last_success"], second);
    let replay = service
        .import(&cfg, request("z_first", price_record()))
        .await
        .unwrap();
    assert_eq!(replay.captured_at, first.captured_at);
    assert_eq!(service.receipts(&cfg.id).await.unwrap(), receipts);
    pool.close().await;
}

#[tokio::test]
async fn concurrent_receipt_reads_never_mix_two_committed_snapshots() {
    let pool = sqlx::PgPool::connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let service = Discovery::new(pool.clone());
    let cfg = config("receipt_snapshot_fixture", "price_ai");
    service
        .import(&cfg, request("seed", price_record()))
        .await
        .unwrap();
    let writer = async {
        for n in 0..30 {
            service
                .import(&cfg, request(&format!("operation_{n}"), price_record()))
                .await
                .unwrap();
        }
    };
    let reader = async {
        for _ in 0..60 {
            let receipts = service.receipts(&cfg.id).await.unwrap();
            assert_eq!(
                receipts["latest"], receipts["last_success"],
                "只有成功写入时两个字段必须来自同一可见数据库快照"
            );
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        tokio::join!(writer, reader);
    })
    .await
    .unwrap();
    pool.close().await;
}
