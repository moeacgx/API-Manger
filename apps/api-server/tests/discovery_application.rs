#![cfg(feature = "postgres-integration")]
//! 只在后端隔离 PostgreSQL CI 执行；不构造真实网络传输。
use api_manger_access::{Access, Secret, authorization::RequestIdentity, postgres::PostgresStore};
use api_manger_catalog::{Catalog, Error};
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

fn source(id: &str, enabled: bool, reference: &str) -> SourceConfig {
    SourceConfig {
        id: id.into(),
        kind: SourceKind::OriginalNewApi,
        enabled,
        permission: Permission::ApprovedExport,
        permission_reference: reference.into(),
        permission_expires_at: None,
        acquisition: Acquisition::ServerFetch,
    }
}

fn grant(config: &SourceConfig) -> OriginalSiteGrant {
    OriginalSiteGrant::new(
        config.clone(),
        "stable_origin".into(),
        "合成原站".into(),
        "https://origin.example.org",
        "https://docs.example.org/pricing".into(),
    )
    .unwrap()
    .with_icon("/assets/icon.png", "icon-grant-v1".into())
    .unwrap()
}

async fn fingerprint(pool: &sqlx::PgPool) -> Value {
    sqlx::query_scalar(
        "SELECT jsonb_build_array(
            (SELECT count(*) FROM catalog_sites),
            (SELECT count(*) FROM catalog_snapshots),
            (SELECT count(*) FROM discovery_operations),
            (SELECT jsonb_agg(to_jsonb(o) ORDER BY source_id, operation_id) FROM discovery_fetch_operations o),
            (SELECT jsonb_agg(to_jsonb(a) ORDER BY id) FROM access_business_audit a),
            (SELECT jsonb_agg(jsonb_build_array(id, role, enabled, session_version) ORDER BY id) FROM access_users),
            (SELECT jsonb_agg(jsonb_build_array(actor_id, created_at, last_seen_at) ORDER BY actor_id) FROM access_sessions),
            (SELECT count(*) FROM catalog_site_icons),
            (SELECT count(*) FROM discovery_icon_cache)
        )",
    )
    .fetch_one(pool)
    .await
    .unwrap()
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
    let admin = access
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
    let config = source("approved_origin", true, "approved-grant-v1");
    let stale_grant = grant(&config);
    let version = stale_grant.config_version();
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
    let revoked = source(&config.id, false, "revoked-grant-v2");
    let revoked_version = grant(&revoked).config_version();
    // 成功路径使用独立来源，避免共用已撤权的版本和旧请求的频控状态。
    let http_config = source("http_success_origin", true, "http-grant-v1");
    let http_grant = grant(&http_config);
    discovery
        .activate_fetch_sources(&[
            (revoked.clone(), revoked_version.clone(), false),
            (http_config.clone(), http_grant.config_version(), true),
        ])
        .await
        .unwrap();
    let before_denied = fingerprint(&pool).await;
    assert!(matches!(
        discovery
            .fail_fetch(
                &config,
                "refresh_one",
                &version,
                api_manger_discovery::fetch::Failure::Network
            )
            .await,
        Err(Error::Forbidden)
    ));
    assert_eq!(fingerprint(&pool).await, before_denied);

    const ORIGIN: &str = "https://localhost";
    let app = api_server::router_with_fixture_fetcher(
        pool.clone(),
        AuthConfig::parse(ORIGIN, false, "127.0.0.1:8080".parse().unwrap()).unwrap(),
        vec![config.clone(), http_config.clone()],
        Fetcher::isolated_fixture(vec![stale_grant, http_grant]).unwrap(),
    );
    let post = |source_id: &str, origin: Option<&str>, session: Option<&str>, body: &str| {
        let mut req = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/discovery/sources/{source_id}/refresh"))
            .header("content-type", "application/json");
        if let Some(session) = session {
            req = req.header("cookie", format!("__Host-api_manger_session={session}"));
        }
        if let Some(origin) = origin {
            req = req.header("origin", origin);
        }
        req.body(Body::from(body.to_owned())).unwrap()
    };
    let session = Some(token.as_str());
    let refresh = r#"{"operation_id":"refresh_real_route"}"#;
    for (request, expected) in [
        (
            post(&config.id, Some(ORIGIN), session, refresh),
            StatusCode::FORBIDDEN,
        ),
        (
            post(&http_config.id, Some(ORIGIN), None, refresh),
            StatusCode::UNAUTHORIZED,
        ),
        (
            post(&http_config.id, None, session, refresh),
            StatusCode::FORBIDDEN,
        ),
        (
            post(
                &http_config.id,
                Some("https://other.example"),
                session,
                refresh,
            ),
            StatusCode::FORBIDDEN,
        ),
        (
            post(
                &http_config.id,
                Some(ORIGIN),
                session,
                r#"{"operation_id":"refresh_real_route","origin":"https://127.0.0.1"}"#,
            ),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        assert_eq!(
            app.clone().oneshot(request).await.unwrap().status(),
            expected
        );
        assert_eq!(fingerprint(&pool).await, before_denied);
    }
    let fetched = app
        .clone()
        .oneshot(post(&http_config.id, Some(ORIGIN), session, refresh))
        .await
        .unwrap();
    assert_eq!(fetched.status(), StatusCode::OK);
    let fetch_body: Value =
        serde_json::from_slice(&to_bytes(fetched.into_body(), 100_000).await.unwrap()).unwrap();
    assert_eq!(fetch_body["state"], "succeeded");
    assert_eq!(fetch_body["source_id"], http_config.id);
    assert_eq!(fetch_body["operation_id"], "refresh_real_route");
    assert_eq!(fetch_body["receipt"]["source_id"], http_config.id);
    let snapshots = fetch_body["receipt"]["snapshots"].as_array().unwrap();
    assert_eq!(snapshots.len(), 1);
    let fetched_site = snapshots[0]["site_id"].as_str().unwrap();
    let source_url: String = sqlx::query_scalar(
        "SELECT s.url FROM catalog_snapshots s JOIN catalog_sources c ON c.id=s.source_id
         WHERE s.id=$1 AND c.source=$2",
    )
    .bind(snapshots[0]["snapshot_id"].as_str().unwrap())
    .bind(format!("discovery:{}", http_config.id))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(source_url, "https://origin.example.org/api/pricing");
    let fetch_version = fetch_body["version"].as_i64().unwrap();
    let icon_request = || {
        Request::builder()
            .uri(format!("/api/v1/catalog/sites/{fetched_site}/icon"))
            .header(
                "cookie",
                format!("__Host-api_manger_session={}", token.as_str()),
            )
            .body(Body::empty())
            .unwrap()
    };
    let icon = app.clone().oneshot(icon_request()).await.unwrap();
    assert_eq!(icon.status(), StatusCode::OK);
    assert_eq!(icon.headers()["content-type"], "image/png");
    assert!(
        to_bytes(icon.into_body(), 100_000)
            .await
            .unwrap()
            .starts_with(b"\x89PNG\r\n\x1a\n")
    );
    let fetch_actors: Vec<i64> = sqlx::query_scalar(
        "SELECT actor_id FROM access_business_audit WHERE operation='discovery_fetch'
         AND resource_ref=$1 AND resource_version=$2 AND result_code='committed'",
    )
    .bind(format!("{}:refresh_real_route", http_config.id))
    .bind(fetch_version)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(fetch_actors, [admin]);
    let icon_actors: Vec<i64> = sqlx::query_scalar(
        "SELECT actor_id FROM access_business_audit WHERE operation='discovery_icon'
         AND resource_ref LIKE $1 AND result_code='committed'",
    )
    .bind(format!("icon:{fetched_site}:{}:%", http_config.id))
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(icon_actors, [admin]);

    let before_replay = fingerprint(&pool).await;
    let replay = app
        .clone()
        .oneshot(post(&http_config.id, Some(ORIGIN), session, refresh))
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    let replay_body: Value =
        serde_json::from_slice(&to_bytes(replay.into_body(), 100_000).await.unwrap()).unwrap();
    assert_eq!(replay_body, fetch_body);
    assert_eq!(fingerprint(&pool).await, before_replay);

    // 权限降级后，同一 Cookie 也不能通过写门禁重用成功的操作号。
    sqlx::query("UPDATE access_users SET role='reader' WHERE id=$1")
        .bind(admin)
        .execute(&pool)
        .await
        .unwrap();
    let before_downgraded = fingerprint(&pool).await;
    let downgraded = app
        .clone()
        .oneshot(post(&http_config.id, Some(ORIGIN), session, refresh))
        .await
        .unwrap();
    assert_eq!(downgraded.status(), StatusCode::FORBIDDEN);
    assert_eq!(fingerprint(&pool).await, before_downgraded);

    let http_revoked = source(&http_config.id, false, "http-revoked-v2");
    let http_revoked_version = grant(&http_revoked).config_version();
    discovery
        .activate_fetch_sources(&[
            (revoked, revoked_version, false),
            (http_revoked, http_revoked_version, false),
        ])
        .await
        .unwrap();
    let catalog = Catalog::authorized(pool.clone(), identity);
    assert!(catalog.site_icon(fetched_site).await.unwrap().is_none());
    let before_fallback = fingerprint(&pool).await;
    let icon_response = app.clone().oneshot(icon_request()).await.unwrap();
    assert_eq!(icon_response.status(), StatusCode::NOT_FOUND);
    let icon_body = to_bytes(icon_response.into_body(), 1024).await.unwrap();
    let icon_value: serde_json::Value = serde_json::from_slice(&icon_body).unwrap();
    assert_eq!(icon_value["fallback_initial"], "合");
    assert_eq!(fingerprint(&pool).await, before_fallback);

    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '31 minutes' WHERE actor_id=$1")
        .bind(admin)
        .execute(&pool)
        .await
        .unwrap();
    let before_expired = fingerprint(&pool).await;
    let expired = app
        .oneshot(post(&http_config.id, Some(ORIGIN), session, refresh))
        .await
        .unwrap();
    assert_eq!(expired.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(fingerprint(&pool).await, before_expired);

    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await
        .unwrap();
    root.close().await;
}
