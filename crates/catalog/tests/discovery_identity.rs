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
    assert!(catalog.collect_site(&one.site_id).await.is_err());
    let account: String = sqlx::query_scalar(
        "INSERT INTO catalog_upstream_accounts(site_id,display_name) VALUES($1,'fixture account') RETURNING id",
    )
    .bind(&one.site_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO catalog_site_api_connections(site_id,account_id,envelope_scope,version,api_base_url,method,sealed,verified_at) VALUES($1,$2,'account',1,'https://connected.example.test','key',decode(repeat('ab',33),'hex'),clock_timestamp())")
        .bind(&one.site_id).bind(&account).execute(&pool).await.unwrap();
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

#[tokio::test]
async fn source_history_pagination_is_bounded_and_ignores_later_snapshots() {
    let pool = sqlx::PgPool::connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let catalog = Catalog::new(pool.clone());
    let name = format!("history-{}", Utc::now().timestamp_nanos_opt().unwrap());
    let mut tx = pool.begin().await.unwrap();
    let mut site_id = None;
    for index in 0..300 {
        let receipt = Catalog::record_snapshot_in(
            &mut tx,
            Snapshot {
                source: "discovery:synthetic_source".into(),
                stable_id: "stable_history_site".into(),
                revision_key: format!("revision_{index}"),
                name: name.clone(),
                entry_url: "https://history.example.test".into(),
                source_url: "https://feed.example.test/history".into(),
                captured_at: Utc::now() + Duration::seconds(index),
                ambiguous: false,
                payload: json!({"index":index}),
            },
        )
        .await
        .unwrap();
        site_id = Some(receipt.site_id);
    }
    tx.commit().await.unwrap();
    let site_id = site_id.unwrap();
    let png = b"\x89PNG\r\n\x1a\nfixture";
    sqlx::query("INSERT INTO discovery_source_authorizations(source_id,config_version,enabled,permission_valid,icon_valid) VALUES('history_source',$1,true,true,true)")
        .bind("a".repeat(64)).execute(&pool).await.unwrap();
    let icon_hash = catalog
        .store_site_icon(api_manger_catalog::StoreSiteIcon {
            site_id: &site_id,
            source_id: "history_source",
            stable_id: "stable_history_site",
            config_version: &"a".repeat(64),
            bytes: png,
            width: 1,
            height: 1,
        })
        .await
        .unwrap();
    let icon = catalog.site_icon(&site_id).await.unwrap().unwrap();
    assert_eq!(icon.sha256, icon_hash);
    assert_eq!(icon.bytes, png);
    let reopened = Catalog::new(pool.clone())
        .site_icon(&site_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        reopened.bytes, png,
        "缓存必须从数据库重新读取，不依赖采集器进程内存"
    );
    let first = catalog
        .source_history(&site_id, None, None, 10)
        .await
        .unwrap();
    assert_eq!(first["total"], 300);
    assert_eq!(first["items"].as_array().unwrap().len(), 10);
    let cursor = first["cursor"].as_str().unwrap().to_owned();
    catalog
        .record_snapshot(Snapshot {
            source: "discovery:synthetic_source".into(),
            stable_id: "stable_history_site".into(),
            revision_key: "after_first_page".into(),
            name: name.clone(),
            entry_url: "https://history.example.test".into(),
            source_url: "https://feed.example.test/history".into(),
            captured_at: Utc::now() + Duration::days(1),
            ambiguous: false,
            payload: json!({"fields":{"category":{"state":"available","value":"concurrent"}}}),
        })
        .await
        .unwrap();
    let mut collected = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["snapshot_id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let mut next = Some(cursor);
    while let Some(cursor) = next {
        let page = catalog
            .source_history(&site_id, None, Some(&cursor), 10)
            .await
            .unwrap();
        assert_eq!(page["total"], 300);
        collected.extend(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["snapshot_id"].as_str().unwrap().to_owned()),
        );
        next = page["cursor"].as_str().map(str::to_owned);
    }
    let unique = collected.iter().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(collected.len(), 300);
    assert_eq!(unique.len(), 300);
    let detail = catalog.site_detail(&site_id).await.unwrap();
    assert_eq!(detail["source_history_count"], 301);
    assert_eq!(detail["sources"].as_array().unwrap().len(), 1);
    assert_eq!(detail["sources"][0]["history_count"], 301);
    assert_eq!(
        detail["sources"][0]["raw_snapshot"]["projection"],
        "catalog.source.v1"
    );
    assert!(detail["sources"][0]["raw_snapshot"]["fields"]["index"].is_null());
    pool.close().await;
}
