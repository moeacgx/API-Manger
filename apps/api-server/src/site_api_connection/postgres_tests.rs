use super::*;
use axum::{body::to_bytes, http::Request};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

const ADDRESS: &str = "https://api.example.org/";
const SITE: &str = "/api/v1/catalog/sites/exact-a/api-connection";
const ORIGIN: &str = "https://localhost";

async fn call(
    app: &Router,
    cookie: Option<&str>,
    method: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 16384).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

async fn cookie(app: &Router, login: &str) -> String {
    let response = app
        .clone()
        .oneshot(
            Request::post("/api/v1/auth/login")
                .header(header::ORIGIN, ORIGIN)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"login":login,"password":"offline-site-connection-synthetic"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

fn grant() -> InstallGrant {
    InstallGrant {
        site_id: "exact-a".into(),
        account_id: None,
        api_base_url: ADDRESS.into(),
        platform: Platform::Sub2api,
        method: MethodKind::Account,
        expected_user_id: None,
        proof_token_id: None,
        read_catalog: false,
        read_tokens: false,
        permission_reference: "synthetic-contract-only".into(),
        expires_at: Utc::now() + chrono::Duration::minutes(10),
    }
}

fn draft(version: i64, secret: &str) -> Value {
    json!({"account_id":null,"expected_version":version,"api_base_url":ADDRESS,"method":"account","account":"synthetic@example.org","secret":secret})
}

#[tokio::test]
#[ignore = "需要明确批准的隔离 PostgreSQL；上游完全由固定应答替代"]
async fn site_api_connection_preserves_ciphertext_catalog_identity_and_scope() {
    tokio::time::timeout(std::time::Duration::from_secs(45), async {
        let root = api_manger_runtime::DatabaseConfig::from_env().expect("仅批准的隔离数据库可执行").pool();
        let schema = format!("site_api_connection_{}_{}", std::process::id(), Utc::now().timestamp_nanos_opt().unwrap());
        sqlx::query(&format!("CREATE SCHEMA {schema}")).execute(&root).await.unwrap();
        let options = root.connect_options().as_ref().clone().options([("search_path", schema.as_str())]);
        let pool = PgPoolOptions::new().max_connections(4).connect_with(options).await.unwrap();
        let exercise = async {
            sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
            let access = api_manger_access::Access::new(api_manger_access::postgres::PostgresStore::new(pool.clone()));
            let admin = access.initialize("site_connection_admin", Secret::new("offline-site-connection-synthetic".into())).await.unwrap();
            sqlx::query("INSERT INTO access_users(login,password_hash,role) SELECT 'site_connection_reader',password_hash,'reader' FROM access_users WHERE id=$1").bind(admin).execute(&pool).await.unwrap();
            sqlx::raw_sql("INSERT INTO catalog_sites(id,name,entry_url,collected,authorization_state) VALUES ('exact-a','same display','https://original-a.invalid',true,'authorized'),('exact-b','same display','https://original-b.invalid',false,'unconfigured'); INSERT INTO catalog_identities(entry_url,site_id,confirmed_by) VALUES ('https://original-a.invalid','exact-a','entry');").execute(&pool).await.unwrap();
            let snapshot = || sqlx::query_as::<_, (String, i64, bool, String, String)>("SELECT s.entry_url,s.version,s.collected,s.authorization_state,i.entry_url FROM catalog_sites s JOIN catalog_identities i ON i.site_id=s.id WHERE s.id='exact-a'").fetch_one(&pool);
            let original = snapshot().await.unwrap();
            let auth = auth::AuthConfig::parse(ORIGIN, false, "127.0.0.1:8080".parse().unwrap()).unwrap();
            let app = Service { pool: pool.clone(), auth: auth.clone(), keys: Some(Arc::new(KeyRing::from_test_config(Secret::new(format!("1;1:{}", "09".repeat(32)))).unwrap())),
                attempts: Arc::new(tokio::sync::Semaphore::new(1)), fixture: Some(|draft, protocol| match draft.secret.as_str() {
                    "synthetic-allowed" => protocol.classify(200, br#"{"code":0,"data":{"access_token":"not-returned"}}"#),
                    "synthetic-challenged" => protocol.classify(400, br#"{"reason":"TURNSTILE_VERIFICATION_FAILED"}"#),
                    _ => protocol.classify(401, &[]),
                }) }.router().merge(auth::router(pool.clone(), auth));
            let admin = cookie(&app, "site_connection_admin").await;
            let reader = cookie(&app, "site_connection_reader").await;
            assert_eq!(call(&app, Some(&reader), "GET", SITE, Value::Null).await.0, StatusCode::FORBIDDEN);
            assert_eq!(call(&app, Some(&admin), "GET", "/api/v1/catalog/sites/same%20display/api-connection", Value::Null).await.0, StatusCode::NOT_FOUND);
            assert_eq!(call(&app, Some(&admin), "GET", SITE, Value::Null).await.1["availability"], "unconfigured");
            install_grant(&pool, grant()).await.unwrap();
            let test_path = format!("{SITE}/test");
            let mut first = draft(0, "synthetic-allowed");
            let (status, tested) = call(&app, Some(&admin), "POST", &test_path, first.clone()).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!tested.to_string().contains("not-returned"));
            first["proof"] = tested["proof"].clone();
            let (status, saved) = call(&app, Some(&admin), "PUT", SITE, first.clone()).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(saved["version"], 1);
            assert_eq!(saved["connection"]["verified_at"], tested["expires_at"].as_str().map(|expiry| (DateTime::parse_from_rfc3339(expiry).unwrap() - chrono::Duration::seconds(PROOF_SECONDS)).to_utc()).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
            let current = || sqlx::query_as::<_, (i64, Vec<u8>)>("SELECT version,sealed FROM catalog_site_api_connections WHERE site_id='exact-a'").fetch_one(&pool);
            let before = current().await.unwrap();
            assert_eq!(call(&app, Some(&admin), "PUT", SITE, first).await.1["error"]["code"], "version_conflict");
            assert_eq!(call(&app, Some(&admin), "POST", &test_path, draft(1, "synthetic-challenged")).await.1["error"]["code"], "upstream_verification_required");
            assert_eq!(call(&app, Some(&admin), "POST", &test_path, draft(1, "synthetic-rejected")).await.1["error"]["code"], "credential_rejected");
            let mut next = draft(1, "synthetic-allowed");
            next["proof"] = call(&app, Some(&admin), "POST", &test_path, next.clone()).await.1["proof"].clone();
            let mut edited = next.clone();
            edited["secret"] = json!("synthetic-rejected");
            assert_eq!(call(&app, Some(&admin), "PUT", SITE, edited).await.1["error"]["code"], "test_required");
            install_grant(&pool, grant()).await.unwrap();
            assert_eq!(call(&app, Some(&admin), "PUT", SITE, next.clone()).await.1["error"]["code"], "test_required");
            revoke_grant(&pool, "exact-a", None, ADDRESS, MethodKind::Account).await.unwrap();
            assert_eq!(call(&app, Some(&admin), "PUT", SITE, next).await.1["error"]["code"], "connection_unavailable");
            let after = call(&app, Some(&admin), "GET", SITE, Value::Null).await.1;
            assert_eq!(after["availability"], "unconfigured");
            assert_eq!(after["connection"], saved["connection"]);
            assert_eq!(current().await.unwrap(), before);
            assert_eq!(snapshot().await.unwrap(), original);
            assert_eq!(call(&app, Some(&admin), "GET", "/api/v1/catalog/sites/exact-b/api-connection", Value::Null).await.1["version"], 0);
        };
        use futures_util::FutureExt;
        let result = std::panic::AssertUnwindSafe(exercise).catch_unwind().await;
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE")).execute(&root).await.unwrap();
        root.close().await;
        if let Err(error) = result { std::panic::resume_unwind(error); }
    }).await.expect("隔离合同未在时限内结束");
}
