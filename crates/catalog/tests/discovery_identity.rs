#![cfg(feature = "postgres-integration")]
use api_manger_catalog::{Catalog, Snapshot};
use chrono::{Duration, Utc};
use serde_json::json;

#[tokio::test]
async fn stable_source_replay_never_leaves_orphan_candidates() {
    let pool = sqlx::PgPool::connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let catalog = Catalog::new(pool.clone());
    let name = "identity-replay-regression";
    let mut first = None;
    for (index, entry, ambiguous) in [
        (0, "https://replay.example.test", false),
        (1, "https://changed.example.test", false),
        (2, "https://replay.example.test", true),
        (3, "https://changed.example.test", true),
    ] {
        let receipt = catalog
            .record_snapshot(Snapshot {
                source: "identity_regression".into(),
                stable_id: "stable".into(),
                revision_key: index.to_string(),
                name: name.into(),
                entry_url: entry.into(),
                source_url: "https://feed.example.test/item".into(),
                captured_at: Utc::now() + Duration::seconds(index),
                ambiguous,
                payload: json!({"index": index}),
            })
            .await
            .unwrap();
        if let Some(id) = &first {
            assert_eq!(&receipt.site_id, id);
        } else {
            first = Some(receipt.site_id);
        }
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_sites WHERE name=$1")
        .bind(name)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1, "同一来源重放不能留下没有来源的候选");
    pool.close().await;
}

#[tokio::test]
async fn confirmed_homepage_merges_sources_but_names_and_api_gateways_do_not() {
    let pool = sqlx::PgPool::connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let catalog = Catalog::new(pool.clone());
    let input = |source: &str, stable: &str, entry: &str, ambiguous| Snapshot {
        source: source.into(),
        stable_id: stable.into(),
        revision_key: "one".into(),
        name: "共享名称 identity".into(),
        entry_url: entry.into(),
        source_url: "https://evidence.example.test".into(),
        captured_at: Utc::now(),
        ambiguous,
        payload: json!({"api_url":"https://shared-gateway.example.test/v1"}),
    };
    let one = catalog
        .record_snapshot(input("merge_a", "1", "https://merge-a.example.test", false))
        .await
        .unwrap();
    let same = catalog
        .record_snapshot(input(
            "merge_b",
            "1",
            "https://MERGE-A.example.test:443/",
            false,
        ))
        .await
        .unwrap();
    let other = catalog
        .record_snapshot(input("merge_b", "2", "https://merge-b.example.test", false))
        .await
        .unwrap();
    let other_source = catalog
        .record_snapshot(input("merge_c", "2", "https://merge-b.example.test", false))
        .await
        .unwrap();
    let ambiguous = catalog
        .record_snapshot(input("merge_c", "3", "https://merge-a.example.test", true))
        .await
        .unwrap();
    assert_eq!(one.site_id, same.site_id);
    assert_ne!(one.site_id, other.site_id);
    assert_eq!(other.site_id, other_source.site_id);
    assert_ne!(one.site_id, ambiguous.site_id);
    assert!(
        catalog
            .set_authorization(&ambiguous.site_id, "authorized")
            .await
            .is_err()
    );
    let mut replay = input("merge_a", "1", "https://merge-a.example.test", false);
    replay.revision_key = "another-version-same-content".into();
    replay.captured_at += Duration::days(1);
    assert_eq!(
        catalog.record_snapshot(replay).await.unwrap().snapshot_id,
        one.snapshot_id
    );
    let original = catalog.collect_site(&one.site_id).await.unwrap();
    catalog
        .set_authorization(&one.site_id, "authorized")
        .await
        .unwrap();
    let before = catalog.site(&one.site_id).await.unwrap();
    let changed = catalog
        .record_snapshot(input(
            "merge_a",
            "1",
            "https://conflicting.example.test",
            false,
        ))
        .await
        .unwrap();
    assert!(changed.review_required);
    let after = catalog.site(&one.site_id).await.unwrap();
    assert_eq!(after.entry_url, original.entry_url);
    assert_eq!(before.name, after.name);
    assert_eq!(before.version, after.version);
    assert_eq!(after.authorization_state, "authorized");
    assert_eq!(after.collection_state, "collected");
    let detail = catalog.site_detail(&one.site_id).await.unwrap();
    assert!(
        detail["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["raw_snapshot"]["claimed_entry_url"] == "https://conflicting.example.test")
    );
    pool.close().await;
}
