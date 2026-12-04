#![cfg(feature = "postgres-integration")]
//! 全部数据为本测试自造；只在 CI 独立 PostgreSQL 数据库中运行，无下游连接。
use api_manger_access::{Access, Secret, postgres::PostgresStore};
use api_manger_traffic::{
    BindingProof, Id, ModelKey, Window,
    newapi::{ReadResponse, StabilityRequest},
};
use api_manger_traffic_store::{Error, ObservationStore, Registration, TrustedPorts};
use api_server::{
    auth::AuthConfig,
    traffic_history::{self, TrafficHistoryConfig},
};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::io::Cursor;
use tower::ServiceExt;

fn auth() -> AuthConfig {
    AuthConfig::parse(
        "https://localhost",
        false,
        "127.0.0.1:8080".parse().unwrap(),
    )
    .unwrap()
}
fn app(pool: PgPool, enabled: bool) -> Router {
    traffic_history::router(pool.clone(), auth(), TrafficHistoryConfig::new(enabled))
        .merge(api_server::auth::router(pool, auth()))
}
fn id(value: &str) -> Id {
    Id::new(value).unwrap()
}
struct Fixture {
    registration: Registration,
    body: Value,
    now: u64,
}
impl TrustedPorts for Fixture {
    type Subject = ();
    type Body = Cursor<Vec<u8>>;
    fn now(&self) -> u64 {
        self.now
    }
    async fn resolve(&self, _: &mut PgConnection, _: &(), _: &Id) -> Result<Registration, Error> {
        Ok(self.registration.clone())
    }
    async fn fetch(
        &self,
        _: &Registration,
        request: &StabilityRequest,
    ) -> Result<ReadResponse<Self::Body>, Error> {
        assert_eq!(request.method(), "GET");
        Ok(ReadResponse {
            status: 200,
            decoded_length: None,
            body: Cursor::new(serde_json::to_vec(&self.body).unwrap()),
        })
    }
}
fn registration(end: u64) -> Registration {
    Registration {
        proof: BindingProof {
            key: ModelKey {
                instance: id("history-ledger-a"),
                channel_id: 7,
                group_code: id("Paid+组"),
                requested_model: id("Model,A"),
                upstream_model: id("Up/Model?B"),
                binding_generation: 1,
            },
            source: id("history-fixture-source"),
            permitted: true,
            expires_at: u64::MAX,
        },
        revision: 1,
        window: Window {
            start: end - 300,
            end,
        },
        bucket_level: "5m".into(),
        bucket_seconds: 300,
        max_age_seconds: 600,
    }
}
async fn collect(pool: &PgPool, target: &str, end: u64, variant: u8) {
    let now = chrono::Utc::now().timestamp() as u64;
    let mut body: Value = serde_json::from_str(include_str!(
        "../../../crates/traffic/tests/fixtures/newapi-16e54faa-stability.json"
    ))
    .unwrap();
    let meta = &mut body["data"]["meta"];
    for (field, value) in [
        ("generated_at", now),
        ("reliable_from_ts", end - 600),
        ("data_start_ts", end - 300),
        ("data_end_ts", end),
        ("last_flushed_at", end),
    ] {
        meta[field] = value.into();
    }
    let metrics = &mut body["data"]["items"][0]["windows"][0];
    metrics["start_timestamp"] = (end - 300).into();
    metrics["end_timestamp"] = end.into();
    if variant == 1 {
        metrics["avg_latency_ms"] = 123.into();
    }
    if variant == 2 {
        for (key, value) in metrics.as_object_mut().unwrap().iter_mut() {
            if key.ends_with("_count") && key != "minimum_sample_count" {
                *value = 0.into();
            }
            if key.ends_with("_rate") || key.starts_with("avg_") || key.starts_with("p95_") {
                *value = Value::Null;
            }
        }
        metrics["sample_sufficient"] = false.into();
    }
    if variant == 3 {
        body["data"]["items"] = json!([]);
        body["data"]["total"] = 0.into();
    }
    ObservationStore::new(
        pool.clone(),
        Some(Fixture {
            registration: registration(end),
            body,
            now,
        }),
    )
    .collect(&(), &id(target))
    .await
    .unwrap();
}
async fn seed(pool: &PgPool) -> (i64, i64) {
    let access = Access::new(PostgresStore::new(pool.clone()));
    let actor = access
        .initialize(
            "traffic.reader",
            Secret::new("traffic-history-test-passphrase-only".into()),
        )
        .await
        .unwrap();
    sqlx::query("UPDATE access_users SET role='reader' WHERE id=$1")
        .bind(actor)
        .execute(pool)
        .await
        .unwrap();
    let instance: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('合成实例A') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let other: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('合成实例B') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(actor)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    for (target, owner) in [
        ("history-a", instance),
        ("empty", instance),
        ("zero", instance),
        ("missing", instance),
        ("old", instance),
        ("other", other),
        ("unregistered", instance),
    ] {
        sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
            .bind(target)
            .bind(owner)
            .execute(pool)
            .await
            .unwrap();
        if target == "unregistered" {
            continue;
        }
        sqlx::query("INSERT INTO traffic_history_targets(target_key,instance_id,ledger_instance_id,channel_id,group_code,requested_model,upstream_model,binding_generation,source_ref,registration_revision,bucket_level,bucket_seconds,max_age_seconds,enabled) VALUES($1,$2,'history-ledger-a',7,'Paid+组','Model,A','Up/Model?B',1,'history-fixture-source',1,'5m',300,600,true)")
            .bind(target).bind(owner).execute(pool).await.unwrap();
    }
    (actor, instance)
}
async fn login(app: &Router) -> String {
    let response=app.clone().oneshot(Request::builder().method("POST").uri("/api/v1/auth/login").header("origin","https://localhost").header("content-type","application/json").body(Body::from(json!({"login":"traffic.reader","password":"traffic-history-test-passphrase-only"}).to_string())).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()["set-cookie"].to_str().unwrap();
    assert!(cookie.contains("Secure; HttpOnly; SameSite=Strict"));
    cookie.split(';').next().unwrap().to_owned()
}
async fn call(
    app: &Router,
    target: &str,
    query: &str,
    cookie: Option<&str>,
    origin: Option<&str>,
    site: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .uri(format!("/api/v1/traffic/targets/{target}/history{query}"))
        .header("authorization", "Bearer fabricated-must-not-authorize")
        .header("x-role", "administrator")
        .header("x-instance-id", "history-ledger-a");
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    if let Some(origin) = origin {
        request = request.header("origin", origin);
    }
    if let Some(site) = site {
        request = request.header("sec-fetch-site", site);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let bytes = to_bytes(response.into_body(), 524288).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
async fn fingerprint(pool: &PgPool) -> Value {
    let mut values = vec![];
    for table in [
        "access_users",
        "access_sessions",
        "access_grants",
        "access_instance_targets",
        "traffic_history_targets",
        "traffic_observation_fences",
        "traffic_observation_samples",
        "access_business_audit",
        "access_audit",
        "access_login_budget",
    ] {
        let value:Value=sqlx::query_scalar(&format!("SELECT coalesce(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text),'[]'::jsonb) FROM {table} t")).fetch_one(pool).await.unwrap();
        values.push(value);
    }
    Value::Array(values)
}
fn cursor_query(value: &Value) -> String {
    format!(
        "?{}",
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("limit", "1")
            .append_pair("cursor", &value.to_string())
            .finish()
    )
}

#[sqlx::test(migrations = "../../migrations")]
async fn cookie_history_current_grant_keyset_scope_and_no_write_contract(pool: PgPool) {
    let (actor, instance) = seed(&pool).await;
    let enabled = app(pool.clone(), true);
    let cookie = login(&enabled).await;
    // 故意使 last_seen 早于一分钟，发现任何错误的 GET 续期。
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '2 minutes'")
        .execute(&pool)
        .await
        .unwrap();
    let end = chrono::Utc::now().timestamp() as u64 / 300 * 300;
    collect(&pool, "history-a", end, 0).await;
    collect(&pool, "history-a", end, 1).await;
    collect(&pool, "history-a", end - 300, 0).await;
    collect(&pool, "zero", end, 2).await;
    collect(&pool, "missing", end, 3).await;
    collect(&pool, "old", end - 3600, 0).await;
    let before = fingerprint(&pool).await;
    let (status, page) = call(
        &enabled,
        "history-a",
        "?limit=1",
        Some(&cookie),
        Some("https://localhost"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"][0]["metrics"]["attempts"], 20);
    assert_eq!(page["items"][0]["metrics"]["successes"], 20);
    assert_eq!(page["items"][0]["metrics"]["upstream_429"], 0);
    assert_eq!(page["items"][0]["metrics"]["avg_latency_ms"], 123.0);
    assert_eq!(page["items"][0]["source"], "history-fixture-source");
    assert_eq!(page["items"][0]["conflicting"], true);
    assert_eq!(page["complete"], false);
    assert_eq!(page["suitability"], "AggregateOnly");
    assert!(
        page["items"][0]["metrics"]
            .get("charged_micro_usd")
            .is_none()
    );
    let cursor = page["next"].clone();
    let (status, next) = call(
        &enabled,
        "history-a",
        &cursor_query(&cursor),
        Some(&cookie),
        None,
        Some("same-origin"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(next["items"][0]["id"], page["items"][0]["id"]);
    assert_eq!(next["items"][0]["metrics"]["avg_latency_ms"], 100.0);
    for (target, state, metrics_null) in [
        ("empty", "NeverObserved", true),
        ("zero", "NoSamples", false),
        ("missing", "NoMatchingRow", true),
        ("old", "Stale", false),
    ] {
        let (status, value) = call(
            &enabled,
            target,
            "",
            Some(&cookie),
            None,
            Some("same-origin"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["state"], state);
        if target == "empty" {
            assert_eq!(value["items"], json!([]));
        } else {
            assert_eq!(value["items"][0]["metrics"].is_null(), metrics_null);
        }
    }
    for (cookie_value, origin, site, want) in [
        (
            None,
            Some("https://localhost"),
            None,
            StatusCode::UNAUTHORIZED,
        ),
        (
            Some(cookie.as_str()),
            Some("https://other.test"),
            None,
            StatusCode::FORBIDDEN,
        ),
        (Some(cookie.as_str()), None, None, StatusCode::FORBIDDEN),
        (
            Some(cookie.as_str()),
            Some("https://localhost"),
            Some("cross-site"),
            StatusCode::FORBIDDEN,
        ),
    ] {
        assert_eq!(
            call(&enabled, "history-a", "", cookie_value, origin, site)
                .await
                .0,
            want
        );
    }
    for target in ["other", "unregistered", "unknown"] {
        assert_eq!(
            call(
                &enabled,
                target,
                "",
                Some(&cookie),
                Some("https://localhost"),
                None
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    for query in [
        "?instance_id=1",
        "?now=1",
        "?limit=0",
        "?limit=51",
        "?limit=1&limit=1",
        "?status=Observed",
        "?cursor=null",
        "?proof=true",
        "?endpoint=https://example.test",
    ] {
        assert_eq!(
            call(
                &enabled,
                "history-a",
                query,
                Some(&cookie),
                Some("https://localhost"),
                None
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        call(
            &enabled,
            "empty",
            &cursor_query(&cursor),
            Some(&cookie),
            Some("https://localhost"),
            None
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    for (key, value) in [
        ("scope", json!("wrong")),
        ("id", json!(-1)),
        ("ceiling", json!(0)),
        ("end", json!(i64::MAX)),
        ("target", json!("empty")),
        ("unexpected", json!(true)),
    ] {
        let mut wrong = cursor.clone();
        wrong[key] = value;
        assert_eq!(
            call(
                &enabled,
                "history-a",
                &cursor_query(&wrong),
                Some(&cookie),
                Some("https://localhost"),
                None
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    let default = api_server::router_with_auth(pool.clone(), auth());
    assert_eq!(
        call(
            &default,
            "history-a",
            "",
            Some(&cookie),
            Some("https://localhost"),
            None
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(
        fingerprint(&pool).await == before,
        "成功、拒绝和空页均不得修改任何已核对行"
    );
    // 当前授权每页重查，游标不保留撤销前的权限。
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2")
        .bind(actor)
        .bind(instance)
        .execute(&pool)
        .await
        .unwrap();
    let before = fingerprint(&pool).await;
    assert_eq!(
        call(
            &enabled,
            "history-a",
            &cursor_query(&cursor),
            Some(&cookie),
            Some("https://localhost"),
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert!(fingerprint(&pool).await == before);
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(actor)
        .bind(instance)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE access_instances SET enabled=false WHERE id=$1")
        .bind(instance)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        call(
            &enabled,
            "history-a",
            "",
            Some(&cookie),
            Some("https://localhost"),
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE access_instances SET enabled=true WHERE id=$1")
        .bind(instance)
        .execute(&pool)
        .await
        .unwrap();
    // 当前登记比账本新也不能由 GET 擅自修复 fence 或返回旧历史。
    sqlx::query("UPDATE traffic_history_targets SET registration_revision=2,binding_generation=2 WHERE target_key='history-a'").execute(&pool).await.unwrap();
    let before = fingerprint(&pool).await;
    let (status, value) = call(
        &enabled,
        "history-a",
        "",
        Some(&cookie),
        Some("https://localhost"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(value.get("items").is_none());
    assert_eq!(
        call(
            &enabled,
            "history-a",
            &cursor_query(&cursor),
            Some(&cookie),
            Some("https://localhost"),
            None
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert!(fingerprint(&pool).await == before);
    sqlx::query("UPDATE access_users SET session_version=session_version+1 WHERE id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    let before = fingerprint(&pool).await;
    assert_eq!(
        call(
            &enabled,
            "empty",
            "",
            Some(&cookie),
            Some("https://localhost"),
            None
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert!(fingerprint(&pool).await == before);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cookie_history_waits_for_current_grant_and_rejects_historical_fences(pool: PgPool) {
    let (actor, instance) = seed(&pool).await;
    let enabled = app(pool.clone(), true);
    let cookie = login(&enabled).await;
    let end = chrono::Utc::now().timestamp() as u64 / 300 * 300;
    collect(&pool, "history-a", end, 0).await;
    // 撤权事务先持有授权行锁；GET 必须等待，不能从旧的已提交快照放行。
    let mut revoke = pool.begin().await.unwrap();
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2")
        .bind(actor)
        .bind(instance)
        .execute(&mut *revoke)
        .await
        .unwrap();
    let request = call(
        &enabled,
        "history-a",
        "",
        Some(&cookie),
        Some("https://localhost"),
        None,
    );
    tokio::pin!(request);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(150), &mut request)
            .await
            .is_err()
    );
    revoke.commit().await.unwrap();
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(2), &mut request)
            .await
            .unwrap()
            .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(actor)
        .bind(instance)
        .execute(&pool)
        .await
        .unwrap();
    let original: Value = sqlx::query_scalar(
        "SELECT to_jsonb(f) FROM traffic_observation_fences f WHERE target_id='history-a'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for mutation in ["revision=2", "generation=2", "scope_hash=repeat('a',64)"] {
        sqlx::query(&format!(
            "UPDATE traffic_observation_fences SET {mutation} WHERE target_id='history-a'"
        ))
        .execute(&pool)
        .await
        .unwrap();
        let before = fingerprint(&pool).await;
        let (status, value) = call(
            &enabled,
            "history-a",
            "",
            Some(&cookie),
            Some("https://localhost"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(value.get("items").is_none());
        assert!(fingerprint(&pool).await == before);
        sqlx::query("UPDATE traffic_observation_fences SET revision=$1,generation=$2,scope_hash=$3 WHERE target_id='history-a'").bind(original["revision"].as_i64().unwrap()).bind(original["generation"].as_i64().unwrap()).bind(original["scope_hash"].as_str().unwrap()).execute(&pool).await.unwrap();
    }
    sqlx::query("UPDATE traffic_observation_samples SET scope_hash=repeat('b',64) WHERE target_id='history-a'").execute(&pool).await.unwrap();
    let before = fingerprint(&pool).await;
    let (status, value) = call(
        &enabled,
        "history-a",
        "",
        Some(&cookie),
        Some("https://localhost"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["items"], json!([]));
    assert!(fingerprint(&pool).await == before);
    sqlx::query("UPDATE traffic_history_targets SET source_ref='new-source',registration_revision=2 WHERE target_key='history-a'").execute(&pool).await.unwrap();
    let before = fingerprint(&pool).await;
    assert_eq!(
        call(
            &enabled,
            "history-a",
            "",
            Some(&cookie),
            Some("https://localhost"),
            None
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert!(fingerprint(&pool).await == before);
    sqlx::query("UPDATE traffic_history_targets SET enabled=false,registration_revision=3 WHERE target_key='history-a'").execute(&pool).await.unwrap();
    assert_eq!(
        call(
            &enabled,
            "history-a",
            "",
            Some(&cookie),
            Some("https://localhost"),
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '31 minutes'")
        .execute(&pool)
        .await
        .unwrap();
    let before = fingerprint(&pool).await;
    assert_eq!(
        call(
            &enabled,
            "empty",
            "",
            Some(&cookie),
            Some("https://localhost"),
            None
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert!(fingerprint(&pool).await == before);
}

async fn selector(
    app: &Router,
    query: &str,
    cookie: Option<&str>,
    origin: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .uri(format!("/api/v1/traffic/targets{query}"))
        .header("authorization", "Bearer fabricated-selector-token")
        .header("x-instance-id", "1");
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    if let Some(origin) = origin {
        request = request.header("origin", origin);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["vary"], "Cookie, Origin, Sec-Fetch-Site");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 131072).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
fn selector_cursor(after: &str) -> String {
    format!(
        "?{}",
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("limit", "1")
            .append_pair("cursor", &json!({"after":after}).to_string())
            .finish()
    )
}
#[sqlx::test(migrations = "../../migrations")]
async fn cookie_target_selector_filters_before_cursor_and_preserves_unobserved_rows(pool: PgPool) {
    let (actor, instance) = seed(&pool).await;
    let enabled = app(pool.clone(), true);
    let cookie = login(&enabled).await;
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '2 minutes'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE traffic_history_targets SET enabled=false,registration_revision=2 WHERE target_key='missing'").execute(&pool).await.unwrap();
    let other: i64 = sqlx::query_scalar(
        "SELECT instance_id FROM traffic_history_targets WHERE target_key='other'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // 两个相同实例标签必须仍可通过获准实例 ID 区分。
    sqlx::query("UPDATE access_instances SET display_name='同名实例'")
        .execute(&pool)
        .await
        .unwrap();
    let before = fingerprint(&pool).await;
    assert_eq!(
        selector(
            &api_server::router_with_auth(pool.clone(), auth()),
            "",
            Some(&cookie),
            Some("https://localhost")
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        selector(&enabled, "", None, Some("https://localhost"))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        selector(&enabled, "", Some(&cookie), Some("https://evil.test"))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        selector(&enabled, "", Some(&cookie), None).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, first) = selector(
        &enabled,
        "?limit=1",
        Some(&cookie),
        Some("https://localhost"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        first,
        json!({"items":[{"target":"empty","instance":{"id":instance.to_string(),"label":"同名实例"},"group":"Paid+组","requested_model":"Model,A"}],"next":{"after":"empty"}})
    );
    let mut seen = vec!["empty".to_owned()];
    let mut cursor = first["next"].clone();
    while !cursor.is_null() {
        let (status, page) = selector(
            &enabled,
            &selector_cursor(cursor["after"].as_str().unwrap()),
            Some(&cookie),
            Some("https://localhost"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        for item in page["items"].as_array().unwrap() {
            seen.push(item["target"].as_str().unwrap().to_owned());
        }
        if !page["next"].is_null() {
            assert_eq!(
                page["next"]["after"],
                page["items"].as_array().unwrap().last().unwrap()["target"]
            );
        }
        cursor = page["next"].clone();
        assert!(seen.len() <= 5);
    }
    assert_eq!(seen, vec!["empty", "history-a", "old", "zero"]);
    for hidden in ["other", "missing", "unregistered", "unknown"] {
        let (status, value) = selector(
            &enabled,
            &selector_cursor(hidden),
            Some(&cookie),
            Some("https://localhost"),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(!value.to_string().contains(hidden));
    }
    for query in [
        "?limit=51",
        "?instance=2",
        "?source=x",
        "?cursor=null",
        "?limit=1&limit=2",
        "?cursor=%7B%22after%22%3A%22empty%22%2C%22instance%22%3A2%7D",
    ] {
        assert_eq!(
            selector(&enabled, query, Some(&cookie), Some("https://localhost"))
                .await
                .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert!(fingerprint(&pool).await == before);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM traffic_observation_fences")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        call(
            &enabled,
            "empty",
            "",
            Some(&cookie),
            Some("https://localhost"),
            None
        )
        .await
        .1["state"],
        "NeverObserved"
    );
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(actor)
        .bind(other)
        .execute(&pool)
        .await
        .unwrap();
    let (_, page) = selector(
        &enabled,
        "?limit=50",
        Some(&cookie),
        Some("https://localhost"),
    )
    .await;
    let other_item = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["target"] == "other")
        .unwrap();
    assert_eq!(other_item["instance"]["id"], other.to_string());
    assert_eq!(other_item["instance"]["label"], "同名实例");
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2")
        .bind(actor)
        .bind(other)
        .execute(&pool)
        .await
        .unwrap();
    let before = fingerprint(&pool).await;
    assert_eq!(
        selector(
            &enabled,
            &selector_cursor("other"),
            Some(&cookie),
            Some("https://localhost")
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert!(fingerprint(&pool).await == before);
    sqlx::query("UPDATE access_instances SET enabled=false WHERE id=$1")
        .bind(instance)
        .execute(&pool)
        .await
        .unwrap();
    let before = fingerprint(&pool).await;
    assert_eq!(
        selector(&enabled, "", Some(&cookie), Some("https://localhost"))
            .await
            .1,
        json!({"items":[],"next":null})
    );
    assert!(fingerprint(&pool).await == before);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cookie_target_selector_waits_for_revocation_and_never_uses_cursor_as_grant(pool: PgPool) {
    let (actor, instance) = seed(&pool).await;
    let enabled = app(pool.clone(), true);
    let cookie = login(&enabled).await;
    let mut revoke = pool.begin().await.unwrap();
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2")
        .bind(actor)
        .bind(instance)
        .execute(&mut *revoke)
        .await
        .unwrap();
    let request = selector(
        &enabled,
        "?limit=1",
        Some(&cookie),
        Some("https://localhost"),
    );
    tokio::pin!(request);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(150), &mut request)
            .await
            .is_err()
    );
    revoke.commit().await.unwrap();
    let (status, page) = tokio::time::timeout(std::time::Duration::from_secs(2), &mut request)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page, json!({"items":[],"next":null}));
    let before = fingerprint(&pool).await;
    assert_eq!(
        selector(
            &enabled,
            &selector_cursor("empty"),
            Some(&cookie),
            Some("https://localhost")
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert!(fingerprint(&pool).await == before);
    sqlx::query("UPDATE access_users SET session_version=session_version+1 WHERE id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    let before = fingerprint(&pool).await;
    assert_eq!(
        selector(&enabled, "", Some(&cookie), Some("https://localhost"))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert!(fingerprint(&pool).await == before);
}

// 两个入口分别覆盖空闲与绝对期限；锁等待、到期判断均取数据库事实，不盲等。
async fn expires_during_locked_read(pool: PgPool, history: bool) {
    use std::time::{Duration, Instant};
    let (actor, _) = seed(&pool).await;
    let enabled = app(pool.clone(), true);
    let cookie = login(&enabled).await;
    let end = chrono::Utc::now().timestamp() as u64 / 300 * 300;
    collect(&pool, "history-a", end, 0).await;
    let uri = if history {
        "/api/v1/traffic/targets/history-a/history?limit=1".to_owned()
    } else {
        format!("/api/v1/traffic/targets{}", selector_cursor("empty"))
    };
    // 独立测试数据库内仅一个真实登录会话，同一 Cookie 先成功回读非空页。
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM access_sessions WHERE actor_id=$1")
            .bind(actor)
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    let request = || {
        Request::builder()
            .uri(&uri)
            .header("cookie", &cookie)
            .header("origin", "https://localhost")
            .body(Body::empty())
            .unwrap()
    };
    let before_control = fingerprint(&pool).await;
    let control = enabled.clone().oneshot(request()).await.unwrap();
    assert_eq!(control.status(), StatusCode::OK);
    assert_eq!(control.headers()["cache-control"], "no-store");
    assert_eq!(control.headers()["vary"], "Cookie, Origin, Sec-Fetch-Site");
    assert!(control.headers().get("set-cookie").is_none());
    let control: Value =
        serde_json::from_slice(&to_bytes(control.into_body(), 524288).await.unwrap()).unwrap();
    assert!(!control["items"].as_array().unwrap().is_empty());
    assert_eq!(fingerprint(&pool).await, before_control);

    // 精确行锁：历史卡在初次身份/登记核验之后的 fence，选择器卡在登记锚点。
    let mut blocker = pool.begin().await.unwrap();
    let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *blocker)
        .await
        .unwrap();
    let (lock_sql, query_fragment) = if history {
        (
            "SELECT target_id FROM traffic_observation_fences WHERE instance_id='history-ledger-a' AND target_id='history-a' FOR UPDATE",
            "traffic_observation_fences",
        )
    } else {
        (
            "SELECT target_key FROM traffic_history_targets WHERE target_key='empty' FOR UPDATE",
            "traffic_history_targets",
        )
    };
    let locked: String = sqlx::query_scalar(lock_sql)
        .fetch_one(&mut *blocker)
        .await
        .unwrap();
    assert_eq!(locked, if history { "history-a" } else { "empty" });
    // 监控连接提前取得，排除连接池排队占用子秒预算。
    let mut monitor = pool.acquire().await.unwrap();
    let started = Instant::now();
    let expiry_sql = if history {
        "UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '30 minutes'+interval '600 milliseconds' WHERE actor_id=$1 RETURNING last_seen_at+interval '30 minutes'"
    } else {
        "UPDATE access_sessions SET created_at=clock_timestamp()-interval '12 hours'+interval '600 milliseconds' WHERE actor_id=$1 RETURNING created_at+interval '12 hours'"
    };
    let expires_at: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(expiry_sql)
        .bind(actor)
        .fetch_one(&mut *monitor)
        .await
        .unwrap();
    let before = fingerprint(&pool).await;
    let mut pending = tokio::spawn(enabled.clone().oneshot(request()));
    let observed = tokio::time::timeout(Duration::from_millis(200), async {
        loop {
            // 只认本数据库、指定阻塞 PID 以及准确目标查询的真实锁等待。
            let waiter: Option<i32> = sqlx::query_scalar("SELECT pid FROM pg_stat_activity WHERE datname=current_database() AND $1=ANY(pg_blocking_pids(pid)) AND wait_event_type='Lock' AND position($2 in query)>0")
                .bind(blocker_pid).bind(query_fragment).fetch_optional(&mut *monitor).await.unwrap();
            if let Some(waiter) = waiter {
                let now: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
                    .fetch_one(&mut *monitor).await.unwrap();
                break (waiter, now);
            }
            tokio::task::yield_now().await;
        }
    }).await;
    // 即使时序未达标也先释放锁、收回请求，避免留下后台任务。
    let expired = if observed.is_ok() {
        tokio::time::timeout(Duration::from_millis(650), async {
            loop {
                let reached: bool = sqlx::query_scalar("SELECT clock_timestamp()>=$1")
                    .bind(expires_at)
                    .fetch_one(&mut *monitor)
                    .await
                    .unwrap();
                if reached {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .is_ok()
    } else {
        false
    };
    let held_for = started.elapsed();
    blocker.rollback().await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), &mut pending).await;
    if result.is_err() {
        pending.abort();
        let _ = pending.await;
        panic!("释放精确阻塞行后请求未在预算内返回");
    }
    let response = result.unwrap().unwrap().unwrap();
    let (_, wait_started_at) = observed.expect("必须在200ms内证实准确行锁等待");
    assert!(
        wait_started_at < expires_at,
        "会话必须在已证实等待之后自然到期"
    );
    assert!(expired, "必须由数据库实际时钟证实到期");
    assert!(
        held_for < Duration::from_millis(800),
        "600ms到期场景须保留距1秒锁上限至少200ms的余量"
    );
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "必须是过期401，不能以锁超时503充数"
    );
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["vary"], "Cookie, Origin, Sec-Fetch-Site");
    assert!(response.headers().get("set-cookie").is_none());
    let value: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 524288).await.unwrap()).unwrap();
    assert_eq!(value, json!({"status":"unauthenticated"}));
    for field in ["items", "next", "registration", "sample"] {
        assert!(value.get(field).is_none());
    }
    assert_eq!(
        fingerprint(&pool).await,
        before,
        "会话活动、登记、样本与审计逐行不变"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn cookie_history_rejects_idle_expiry_after_observation_fence_wait(pool: PgPool) {
    expires_during_locked_read(pool, true).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn cookie_targets_rejects_absolute_expiry_after_registration_wait(pool: PgPool) {
    expires_during_locked_read(pool, false).await;
}
