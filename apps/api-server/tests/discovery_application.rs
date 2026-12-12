#![cfg(feature = "postgres-integration")]
//! 只在后端隔离 PostgreSQL CI 执行；不构造真实网络传输。
#[path = "support/catalog_manual_create.rs"]
mod catalog_manual_create;
#[path = "support/catalog_metadata.rs"]
mod catalog_metadata;
#[path = "support/discovery_fetch_read.rs"]
mod discovery_fetch_read;
use api_manger_access::{Access, Secret, authorization::RequestIdentity, postgres::PostgresStore};
use api_manger_catalog::{Catalog, Snapshot};
use api_manger_discovery::{
    Acquisition, Discovery, FetchState, Permission, SourceConfig, SourceKind,
    fetch::{Fetcher, OriginalSiteGrant},
};
use api_manger_runtime::DatabaseConfig;
use api_server::auth::AuthConfig;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::Value;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

fn source(enabled: bool, reference: &str) -> SourceConfig {
    SourceConfig {
        id: "approved_origin".into(),
        kind: SourceKind::OriginalNewApi,
        enabled,
        permission: if reference.is_empty() {
            Permission::Missing
        } else {
            Permission::ApprovedExport
        },
        permission_reference: reference.into(),
        permission_expires_at: None,
        acquisition: Acquisition::ServerFetch,
    }
}

async fn fingerprint(pool: &sqlx::PgPool) -> Value {
    sqlx::query_scalar("SELECT jsonb_build_array((SELECT count(*) FROM catalog_sites),(SELECT count(*) FROM catalog_snapshots),(SELECT count(*) FROM discovery_operations),(SELECT jsonb_agg(to_jsonb(o) ORDER BY source_id,operation_id) FROM discovery_fetch_operations o),(SELECT count(*) FROM access_business_audit),(SELECT count(*) FROM catalog_site_icons),(SELECT count(*) FROM discovery_icon_cache))")
        .fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn refresh_reservation_is_single_use_revocation_fenced_and_same_origin_protected() {
    let root = DatabaseConfig::from_env()
        .expect("CI 隔离数据库必须配置")
        .pool();
    let schema = format!(
        "m2_discovery_app_{}",
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    );
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&root)
        .await
        .unwrap();
    let options = root
        .connect_options()
        .as_ref()
        .clone()
        .options([("search_path", schema.as_str())]);
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .unwrap();
    sqlx::migrate!("../../migrations").run(&pool).await.unwrap();

    let access = Access::new(PostgresStore::new(pool.clone()));
    access
        .initialize(
            "fetch_admin",
            Secret::new("synthetic-ci-passphrase-only".into()),
        )
        .await
        .unwrap();
    let token = access
        .login(
            "fetch_admin",
            Secret::new("synthetic-ci-passphrase-only".into()),
        )
        .await
        .unwrap();
    let identity = RequestIdentity::from_cookie(token.as_str()).unwrap();
    let config = source(true, "approved-grant-v1");
    let grant = OriginalSiteGrant::new(
        config.clone(),
        "stable_origin".into(),
        "合成原站".into(),
        "https://origin.example.org",
        "https://docs.example.org/pricing".into(),
    )
    .unwrap()
    .with_icon("/assets/icon.png", "icon-grant-v1".into())
    .unwrap();
    let version = grant.config_version();
    let discovery = Discovery::authorized(pool.clone(), identity.clone());
    discovery
        .activate_fetch_sources(&[(config.clone(), version.clone(), true)])
        .await
        .unwrap();

    let first = discovery
        .reserve_fetch(&config, "refresh_one", &version)
        .await
        .unwrap();
    assert_eq!(first.state, FetchState::Reserved);
    assert!(first.should_execute());
    let replay = discovery
        .reserve_fetch(&config, "refresh_one", &version)
        .await
        .unwrap();
    assert_eq!(replay.state, FetchState::Reserved);
    assert!(
        discovery
            .start_fetch(&config, "refresh_one", &version)
            .await
            .unwrap()
    );
    assert!(
        !discovery
            .start_fetch(&config, "refresh_one", &version)
            .await
            .unwrap()
    );
    assert_eq!(
        discovery
            .fetch_operation(&config.id, "refresh_one")
            .await
            .unwrap()
            .state,
        FetchState::Unknown
    );
    assert_eq!(
        discovery
            .reserve_fetch(&config, "refresh_two", &version)
            .await
            .unwrap()
            .state,
        FetchState::BlockedUnknown
    );
    let operation_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM discovery_fetch_operations WHERE source_id=$1")
            .bind(&config.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(operation_count, 2);

    // 配置撤权切换授权版本后，旧请求不能把结果落进目录。
    let revoked = source(false, "revoked-grant-v2");
    let revoked_grant = OriginalSiteGrant::new(
        revoked.clone(),
        "stable_origin".into(),
        "合成原站".into(),
        "https://origin.example.org",
        "https://docs.example.org/pricing".into(),
    )
    .unwrap()
    .with_icon("/assets/icon.png", "icon-grant-v1".into())
    .unwrap();
    discovery
        .activate_fetch_sources(&[(revoked.clone(), revoked_grant.config_version(), true)])
        .await
        .unwrap();
    let sites_before: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_sites")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        discovery
            .fail_fetch(
                &config,
                "refresh_one",
                &version,
                api_manger_discovery::fetch::Failure::Network
            )
            .await
            .is_err()
    );
    let sites_after: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_sites")
        .fetch_one(&pool)
        .await
        .unwrap();
    let receipts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM discovery_operations WHERE source_id=$1")
            .bind(&config.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(sites_after, sites_before);
    assert_eq!(receipts, 0);

    // 正式会话写端点拒绝缺失/跨域 Origin；传入 URL 被严格 DTO 拒绝。
    // 合法刷新使用独立来源，不复用旧来源的未知操作、频控或撤权状态。
    let mut http_config = source(true, "http-grant-v1");
    http_config.id = "http_success_origin".into();
    let http_grant = OriginalSiteGrant::new(
        http_config.clone(),
        "http_origin".into(),
        "合成原站".into(),
        "https://origin.example.org",
        "https://docs.example.org/pricing".into(),
    )
    .unwrap()
    .with_icon("/assets/icon.png", "icon-grant-v1".into())
    .unwrap();
    let http_version = http_grant.config_version();
    discovery
        .activate_fetch_sources(&[
            (revoked.clone(), revoked_grant.config_version(), true),
            (http_config.clone(), http_version.clone(), true),
        ])
        .await
        .unwrap();
    let app = api_server::router_with_fixture_fetcher(
        pool.clone(),
        AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap(),
        vec![config.clone(), http_config.clone()],
        Fetcher::isolated_fixture(vec![grant, http_grant]).unwrap(),
    );
    let post = |source_id: &str, origin: Option<&str>, body: &str| {
        let mut req = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/discovery/sources/{source_id}/refresh"))
            .header(
                "cookie",
                format!("__Host-api_manger_session={}", token.as_str()),
            )
            .header("content-type", "application/json");
        if let Some(origin) = origin {
            req = req.header("origin", origin);
        }
        req.body(Body::from(body.to_owned())).unwrap()
    };
    // 旧配置在精确同源 Cookie 请求下仍被拒绝，既有操作和目录都不能改变。
    let before_denied = fingerprint(&pool).await;
    assert_eq!(
        app.clone()
            .oneshot(post(
                &config.id,
                Some("https://localhost"),
                r#"{"operation_id":"refresh_revoked_http"}"#
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(fingerprint(&pool).await, before_denied);
    assert_eq!(
        discovery
            .fetch_operation(&config.id, "refresh_one")
            .await
            .unwrap()
            .state,
        FetchState::Unknown
    );
    assert_eq!(
        app.clone()
            .oneshot(post(
                &http_config.id,
                None,
                r#"{"operation_id":"refresh_http"}"#
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.clone()
            .oneshot(post(
                &http_config.id,
                Some("https://attacker.example"),
                r#"{"operation_id":"refresh_http"}"#
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.clone()
            .oneshot(post(
                &http_config.id,
                Some("https://localhost"),
                r#"{"operation_id":"refresh_http","origin":"https://127.0.0.1"}"#
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(fingerprint(&pool).await, before_denied);
    let fetched = app
        .clone()
        .oneshot(post(
            &http_config.id,
            Some("https://localhost"),
            r#"{"operation_id":"refresh_real_route"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(fetched.status(), StatusCode::OK);
    let fetch_body: Value =
        serde_json::from_slice(&to_bytes(fetched.into_body(), 100_000).await.unwrap()).unwrap();
    assert_eq!(fetch_body["state"], "succeeded");
    assert_eq!(fetch_body["source_id"], http_config.id);
    assert_eq!(fetch_body["operation_id"], "refresh_real_route");
    assert_eq!(fetch_body["receipt"]["source_id"], http_config.id);
    let fetch_version = fetch_body["version"].as_i64().unwrap();
    let fetched_site = fetch_body["receipt"]["snapshots"][0]["site_id"]
        .as_str()
        .unwrap();
    let source_url: String = sqlx::query_scalar("SELECT s.url FROM catalog_snapshots s JOIN catalog_sources c ON c.id=s.source_id WHERE s.id=$1 AND c.source=$2")
        .bind(fetch_body["receipt"]["snapshots"][0]["snapshot_id"].as_str().unwrap())
        .bind(format!("discovery:{}", http_config.id)).fetch_one(&pool).await.unwrap();
    assert_eq!(source_url, "https://origin.example.org/api/pricing");
    let icon = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/catalog/sites/{fetched_site}/icon"))
                .header(
                    "cookie",
                    format!("__Host-api_manger_session={}", token.as_str()),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(icon.status(), StatusCode::OK);
    assert_eq!(icon.headers()["content-type"], "image/png");
    assert!(
        to_bytes(icon.into_body(), 100_000)
            .await
            .unwrap()
            .starts_with(b"\x89PNG\r\n\x1a\n")
    );
    let fetch_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE operation='discovery_fetch' AND resource_ref=$1 AND resource_version=$2 AND result_code='committed'").bind(format!("{}:refresh_real_route", http_config.id)).bind(fetch_version).fetch_one(&pool).await.unwrap();
    let icon_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE operation='discovery_icon' AND resource_ref LIKE $1 AND result_code='committed'").bind(format!("icon:{fetched_site}:{}:%", http_config.id)).fetch_one(&pool).await.unwrap();
    assert_eq!(fetch_audit, 1);
    assert_eq!(icon_audit, 1);

    catalog_metadata::discovered_icon_override_roundtrip(
        &app,
        &Catalog::authorized(pool.clone(), identity.clone()),
        &format!("__Host-api_manger_session={}", token.as_str()),
        fetched_site,
    )
    .await;

    let before_replay = fingerprint(&pool).await;
    let replay = app
        .clone()
        .oneshot(post(
            &http_config.id,
            Some("https://localhost"),
            r#"{"operation_id":"refresh_real_route"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    let replay_body: Value =
        serde_json::from_slice(&to_bytes(replay.into_body(), 100_000).await.unwrap()).unwrap();
    assert_eq!(replay_body, fetch_body);
    assert_eq!(fingerprint(&pool).await, before_replay);

    let fallback = Catalog::new(pool.clone())
        .record_snapshot(Snapshot {
            source: "fallback_fixture".into(),
            stable_id: "fallback_site".into(),
            revision_key: "one".into(),
            name: "无图标候选".into(),
            entry_url: "https://fallback.example.test".into(),
            source_url: "https://feed.example.test/fallback".into(),
            captured_at: chrono::Utc::now(),
            ambiguous: false,
            payload: serde_json::json!({}),
        })
        .await
        .unwrap();
    let fixture_png = b"\x89PNG\r\n\x1a\nfixture";
    let catalog = Catalog::authorized(pool.clone(), identity.clone());
    catalog
        .store_site_icon(api_manger_catalog::StoreSiteIcon {
            site_id: &fallback.site_id,
            source_id: &http_config.id,
            stable_id: "http_origin",
            config_version: &http_version,
            bytes: fixture_png,
            width: 1,
            height: 1,
        })
        .await
        .unwrap();
    let icon_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE actor_id=(SELECT id FROM access_users WHERE login='fetch_admin') AND operation='discovery_icon' AND resource_ref LIKE $1 AND resource_version=1 AND result_code='committed'").bind(format!("icon:{}:{}:%", fallback.site_id, http_config.id)).fetch_one(&pool).await.unwrap();
    let fetch_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE actor_id=(SELECT id FROM access_users WHERE login='fetch_admin') AND operation='discovery_fetch' AND resource_ref=$1 AND resource_version=$2 AND result_code='committed'").bind(format!("{}:refresh_real_route", http_config.id)).bind(fetch_version).fetch_one(&pool).await.unwrap();
    assert_eq!(icon_audit, 1);
    assert_eq!(fetch_audit, 1);
    assert!(
        catalog
            .site_icon(&fallback.site_id)
            .await
            .unwrap()
            .is_some()
    );
    let mut http_revoked = http_config.clone();
    http_revoked.enabled = false;
    http_revoked.permission_reference = "http-revoked-v2".into();
    let http_revoked_grant = OriginalSiteGrant::new(
        http_revoked.clone(),
        "http_origin".into(),
        "合成原站".into(),
        "https://origin.example.org",
        "https://docs.example.org/pricing".into(),
    )
    .unwrap()
    .with_icon("/assets/icon.png", "icon-grant-v1".into())
    .unwrap();
    discovery
        .activate_fetch_sources(&[
            (revoked, revoked_grant.config_version(), false),
            (http_revoked, http_revoked_grant.config_version(), false),
        ])
        .await
        .unwrap();
    assert!(
        catalog
            .site_icon(&fallback.site_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(catalog.site_icon(fetched_site).await.unwrap().is_none());
    let before_fallback = fingerprint(&pool).await;
    let icon_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/catalog/sites/{}/icon", fallback.site_id))
                .header(
                    "cookie",
                    format!("__Host-api_manger_session={}", token.as_str()),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(icon_response.status(), StatusCode::NOT_FOUND);
    let icon_body = to_bytes(icon_response.into_body(), 1024).await.unwrap();
    let icon_value: serde_json::Value = serde_json::from_slice(&icon_body).unwrap();
    assert_eq!(icon_value["fallback_initial"], "无");
    assert_eq!(fingerprint(&pool).await, before_fallback);

    discovery_fetch_read::snapshot_contract(&pool, token.as_str()).await;

    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await
        .unwrap();
    root.close().await;
}
