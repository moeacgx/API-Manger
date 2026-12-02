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
