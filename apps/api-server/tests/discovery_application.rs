#![cfg(feature = "postgres-integration")]
//! 只在后端隔离 PostgreSQL CI 执行；不构造真实网络传输。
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
        .activate_fetch_sources(&[(revoked, revoked_grant.config_version(), true)])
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
    let http_grant = OriginalSiteGrant::new(
        config.clone(),
        "stable_origin".into(),
        "合成原站".into(),
        "https://origin.example.org",
        "https://docs.example.org/pricing".into(),
    )
    .unwrap()
    .with_icon("/assets/icon.png", "icon-grant-v1".into())
    .unwrap();
    let app = api_server::router_with_fixture_fetcher(
        pool.clone(),
        AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap(),
        vec![config.clone()],
        Fetcher::isolated_fixture(vec![http_grant]).unwrap(),
    );
    let post = |origin: Option<&str>, body: &str| {
        let mut req = Request::builder()
            .method("POST")
            .uri("/api/v1/discovery/sources/approved_origin/refresh")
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
    assert_eq!(
        app.clone()
            .oneshot(post(None, r#"{"operation_id":"refresh_http"}"#))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.clone()
            .oneshot(post(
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
                Some("https://localhost"),
                r#"{"operation_id":"refresh_http","origin":"https://127.0.0.1"}"#
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let fetched = app
        .clone()
        .oneshot(post(
            Some("https://localhost"),
            r#"{"operation_id":"refresh_real_route"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(fetched.status(), StatusCode::OK);
    let fetch_body: Value =
        serde_json::from_slice(&to_bytes(fetched.into_body(), 100_000).await.unwrap()).unwrap();
    assert_eq!(fetch_body["state"], "succeeded");
    let fetched_site = fetch_body["receipt"]["snapshots"][0]["site_id"]
        .as_str()
        .unwrap();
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
    let fetch_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE operation='discovery_fetch' AND resource_ref='approved_origin:refresh_real_route' AND result_code='committed'").fetch_one(&pool).await.unwrap();
    let icon_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE operation='discovery_icon' AND resource_ref LIKE 'icon:%' AND result_code='committed'").fetch_one(&pool).await.unwrap();
    assert_eq!(fetch_audit, 1);
    assert_eq!(icon_audit, 1);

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
        .audit_discovery_fetch(&config.id, "refresh_one", 2)
        .await
        .unwrap();
    discovery
        .activate_fetch_sources(&[(config.clone(), version.clone(), true)])
        .await
        .unwrap();
    catalog
        .store_site_icon(api_manger_catalog::StoreSiteIcon {
            site_id: &fallback.site_id,
            source_id: &config.id,
            stable_id: "stable_origin",
            config_version: &version,
            bytes: fixture_png,
            width: 1,
            height: 1,
        })
        .await
        .unwrap();
    let icon_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE actor_id=(SELECT id FROM access_users WHERE login='fetch_admin') AND operation='discovery_icon' AND resource_version=1 AND result_code='committed'").fetch_one(&pool).await.unwrap();
    let fetch_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE actor_id=(SELECT id FROM access_users WHERE login='fetch_admin') AND operation='discovery_fetch' AND resource_ref='approved_origin:refresh_one' AND resource_version=2 AND result_code='committed'").fetch_one(&pool).await.unwrap();
    assert_eq!(icon_audit, 1);
    assert_eq!(fetch_audit, 1);
    assert!(
        catalog
            .site_icon(&fallback.site_id)
            .await
            .unwrap()
            .is_some()
    );
    discovery
        .activate_fetch_sources(&[(
            source(false, "revoked-grant-v2"),
            revoked_grant.config_version(),
            false,
        )])
        .await
        .unwrap();
    assert!(
        catalog
            .site_icon(&fallback.site_id)
            .await
            .unwrap()
            .is_none()
    );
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

    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await
        .unwrap();
    root.close().await;
}
