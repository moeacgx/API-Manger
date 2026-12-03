//! 合成隔离库回归；随 discovery_application 被现有 CI 精确选中。
use api_manger_access::{Access, Secret, authorization::RequestIdentity, postgres::PostgresStore};
use api_manger_catalog::{Catalog, MetadataIcon, MetadataKind, Snapshot};
use api_manger_runtime::DatabaseConfig;
use api_server::auth::AuthConfig;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
const ORIGIN: &str = "https://localhost";

pub(super) async fn discovered_icon_override_roundtrip(
    app: &Router,
    catalog: &Catalog,
    cookie: &str,
    site_id: &str,
) {
    let metadata_path = format!("/api/v1/catalog/sites/{site_id}/metadata");
    let icon_path = format!("/api/v1/catalog/sites/{site_id}/icon");
    let (_, original) = call(
        app,
        "GET",
        &metadata_path,
        Some(cookie),
        Some(ORIGIN),
        Value::Null,
    )
    .await;
    let version = original["version"].as_i64().unwrap();
    let automatic = catalog.site_icon(site_id).await.unwrap().unwrap();
    assert_eq!(
        call(
            app,
            "PUT",
            &metadata_path,
            Some(cookie),
            Some(ORIGIN),
            custom(version, "手选覆盖来源")
        )
        .await
        .0,
        StatusCode::OK
    );
    let manual = catalog.manual_site_icon(site_id).await.unwrap().unwrap();
    // 来源图标刷新仍写原表，不能覆盖独立的管理员图标。
    catalog
        .store_site_icon(api_manger_catalog::StoreSiteIcon {
            site_id,
            source_id: &automatic.source_id,
            stable_id: &automatic.stable_id,
            config_version: &automatic.config_version,
            bytes: &automatic.bytes,
            width: automatic.width as u32,
            height: automatic.height as u32,
        })
        .await
        .unwrap();
    let request = || {
        Request::builder()
            .uri(&icon_path)
            .header("cookie", cookie)
            .body(Body::empty())
            .unwrap()
    };
    let response = app.clone().oneshot(request()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        to_bytes(response.into_body(), 262_144)
            .await
            .unwrap()
            .as_ref(),
        manual
    );
    assert_eq!(
        call(
            app,
            "GET",
            &metadata_path,
            Some(cookie),
            Some(ORIGIN),
            Value::Null
        )
        .await
        .1["version"],
        version + 1
    );
    let (status,restored)=call(app,"PUT",&metadata_path,Some(cookie),Some(ORIGIN),json!({"expected_version":version+1,"display_name":"手选覆盖来源","icon":{"mode":"automatic"}})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(restored["icon_mode"], "automatic");
    let response = app.clone().oneshot(request()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        to_bytes(response.into_body(), 262_144)
            .await
            .unwrap()
            .as_ref(),
        automatic.bytes
    );
}

struct Fixture {
    root: PgPool,
    pool: PgPool,
    schema: String,
    app: Router,
    cookie: String,
    reader: String,
    catalog: Catalog,
}

impl Fixture {
    async fn new() -> Self {
        let root = DatabaseConfig::from_env()
            .expect("仅批准的隔离数据库可执行")
            .pool();
        let schema = format!(
            "m2_metadata_{}",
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
            .max_connections(8)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
        let access = Access::new(PostgresStore::new(pool.clone()));
        let admin = access
            .initialize(
                "metadata_admin",
                Secret::new("synthetic-metadata-only-passphrase".into()),
            )
            .await
            .unwrap();
        sqlx::query("INSERT INTO access_users(login,password_hash,role) SELECT 'metadata_reader',password_hash,'reader' FROM access_users WHERE id=$1")
            .bind(admin).execute(&pool).await.unwrap();
        let app = api_server::router_with_auth(
            pool.clone(),
            AuthConfig::parse(ORIGIN, false, "127.0.0.1:8080".parse().unwrap()).unwrap(),
        );
        let cookie = login(&app, "metadata_admin").await;
        let reader = login(&app, "metadata_reader").await;
        let identity = RequestIdentity::from_cookie(cookie.split_once('=').unwrap().1).unwrap();
        let catalog = Catalog::authorized(pool.clone(), identity);
        // 两个相同显示名称、不同稳定键的层级，检验路径不会按名称猜对象。
        for suffix in ["a", "b"] {
            sqlx::query("INSERT INTO catalog_sites(id,name,entry_url) VALUES($1,'初始站点',$2)")
                .bind(format!("site_{suffix}"))
                .bind(format!("https://{suffix}.example.invalid"))
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO catalog_groups(id,site_id,upstream_key,name) VALUES($1,$2,'same-group','初始分组')")
                .bind(format!("group_{suffix}")).bind(format!("site_{suffix}")).execute(&pool).await.unwrap();
            sqlx::query("INSERT INTO catalog_lines(id,group_id,model_key,model_name) VALUES($1,$2,'same-model','初始线路')")
                .bind(format!("line_{suffix}")).bind(format!("group_{suffix}")).execute(&pool).await.unwrap();
        }
        Self {
            root,
            pool,
            schema,
            app,
            cookie,
            reader,
            catalog,
        }
    }
    async fn close(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.root)
            .await
            .unwrap();
        self.root.close().await;
    }
    async fn call(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        call(
            &self.app,
            method,
            path,
            Some(&self.cookie),
            Some(ORIGIN),
            body,
        )
        .await
    }
    async fn age_sessions(&self) {
        sqlx::query(
            "UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '2 minutes'",
        )
        .execute(&self.pool)
        .await
        .unwrap();
    }
}

async fn login(app: &Router, name: &str) -> String {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", ORIGIN)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"login":name,"password":"synthetic-metadata-only-passphrase"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}
async fn call(
    app: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    origin: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", "Bearer cannot-grant-write");
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    if let Some(origin) = origin {
        request = request.header("origin", origin);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 500_000).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn fingerprint(pool: &PgPool) -> Value {
    // 包括会话活动和业务表全文，拒绝／无变化／回滚不得留下任何副作用。
    let tables = [
        "catalog_sites",
        "catalog_groups",
        "catalog_lines",
        "catalog_manual_icons",
        "catalog_site_icons",
        "catalog_group_tags",
        "catalog_quotes",
        "catalog_snapshots",
        "access_users",
        "access_grants",
        "access_sessions",
        "access_business_audit",
        "intake_jobs",
        "intake_executions",
        "intake_plans",
        "intake_approval_versions",
        "intake_binding_tasks",
        "downstream_binding_intents",
    ];
    let mut result = serde_json::Map::new();
    for table in tables {
        let value: Value=sqlx::query_scalar(&format!("SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text),'[]'::jsonb) FROM {table} t")).fetch_one(pool).await.unwrap();
        result.insert(table.into(), value);
    }
    Value::Object(result)
}
fn custom(version: i64, name: &str) -> Value {
    json!({"expected_version":version,"display_name":name,"icon":{"mode":"custom","media_type":"image/png","content_base64":PNG}})
}

#[tokio::test]
async fn metadata_cookie_origin_cas_atomic_audit_and_no_business_side_effects() {
    let f = Fixture::new().await;
    let path = "/api/v1/catalog/sites/site_a/metadata";
    f.age_sessions().await;
    let before = fingerprint(&f.pool).await;
    for method in ["GET", "PUT"] {
        for header in ["origin", "sec-fetch-site"] {
            let mut request = Request::builder()
                .method(method)
                .uri(path)
                .header("cookie", &f.cookie)
                .header("origin", ORIGIN)
                .header("content-type", "application/json");
            request = if header == "origin" {
                request.header("origin", ORIGIN)
            } else {
                request
                    .header("sec-fetch-site", "same-origin")
                    .header("sec-fetch-site", "cross-site")
            };
            let response = f
                .app
                .clone()
                .oneshot(
                    request
                        .body(Body::from(custom(1, "重复头").to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert_eq!(fingerprint(&f.pool).await, before);
        }
    }
    let read = f
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri(path)
                .header("cookie", &f.cookie)
                .header("sec-fetch-site", "same-origin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(read.status(), StatusCode::OK);
    assert_eq!(fingerprint(&f.pool).await, before);
    for (method, cookie, origin, status) in [
        ("PUT", None, Some(ORIGIN), StatusCode::UNAUTHORIZED),
        (
            "PUT",
            Some(f.reader.as_str()),
            Some(ORIGIN),
            StatusCode::FORBIDDEN,
        ),
        (
            "GET",
            Some(f.reader.as_str()),
            Some(ORIGIN),
            StatusCode::FORBIDDEN,
        ),
        ("PUT", Some(f.cookie.as_str()), None, StatusCode::FORBIDDEN),
        (
            "PUT",
            Some(f.cookie.as_str()),
            Some("https://cross.example.invalid"),
            StatusCode::FORBIDDEN,
        ),
        ("GET", Some(f.cookie.as_str()), None, StatusCode::FORBIDDEN),
    ] {
        let (actual, body) = call(&f.app, method, path, cookie, origin, custom(1, "改变")).await;
        assert_eq!(actual, status);
        assert!(body["error"]["code"].is_string());
        assert_eq!(fingerprint(&f.pool).await, before);
    }
    for input in [
        json!({"expected_version":1,"display_name":"  \n名称"}),
        json!({"expected_version":1,"display_name":"字".repeat(81)}),
        json!({"expected_version":0,"display_name":"名称"}),
        json!({"expected_version":9007199254740992_i64,"display_name":"名称"}),
        json!({"expected_version":1,"display_name":"名称","listed":true}),
        json!({"expected_version":1,"display_name":"名称","icon":null}),
        json!({"expected_version":1,"display_name":"名称","icon":{"mode":"automatic","extra":1}}),
        json!({"expected_version":1,"display_name":"名称","icon":{"mode":"custom","media_type":"image/svg+xml","content_base64":PNG}}),
        json!({"expected_version":1,"display_name":"名称","icon":{"mode":"custom","media_type":"image/png","content_base64":"AAAA"}}),
        json!({"expected_version":1,"display_name":"名称","icon":{"mode":"custom","media_type":"image/png","content_base64":"A".repeat(400_000)}}),
    ] {
        assert_eq!(
            f.call("PUT", path, input).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(fingerprint(&f.pool).await, before);
    }
    assert_eq!(
        f.call(
            "PUT",
            "/api/v1/catalog/groups/site_a/metadata",
            json!({"expected_version":1,"display_name":"跨类型"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        f.call(
            "PUT",
            "/api/v1/catalog/groups/group_a/metadata",
            custom(1, "分组")
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(fingerprint(&f.pool).await, before);

    for (kind, id, name) in [
        ("site", "site_a", "站点改名"),
        ("group", "group_a", "分组改名"),
        ("line", "line_a", "线路改名"),
    ] {
        let plural = match kind {
            "site" => "sites",
            "group" => "groups",
            _ => "lines",
        };
        let route = format!("/api/v1/catalog/{plural}/{id}/metadata");
        let (status, first) = f.call("GET", &route, Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(first["version"], 1);
        assert_eq!(first["id"], id);
        assert_eq!(first["kind"], kind);
        if kind != "site" {
            assert!(first.get("icon_mode").is_none());
        }
        let (status, saved) = f
            .call(
                "PUT",
                &route,
                json!({"expected_version":1,"display_name":format!(" {name} ")}),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(saved["version"], 2);
        assert_eq!(saved["display_name"], name);
        assert_eq!(saved["id"], id);
        assert_eq!(saved["kind"], kind);
        assert_eq!(f.call("GET", &route, Value::Null).await.1, saved);
        let refreshed: bool = sqlx::query_scalar("SELECT last_seen_at>clock_timestamp()-interval '1 minute' FROM access_sessions WHERE actor_id=(SELECT id FROM access_users WHERE login='metadata_admin')").fetch_one(&f.pool).await.unwrap();
        assert!(refreshed, "仅成功业务变更刷新活动");
        f.age_sessions().await;
        let unchanged = fingerprint(&f.pool).await;
        assert_eq!(
            f.call(
                "PUT",
                &route,
                json!({"expected_version":2,"display_name":name})
            )
            .await
            .1,
            saved
        );
        assert_eq!(
            f.call(
                "PUT",
                &route,
                json!({"expected_version":1,"display_name":"陈旧修改"})
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
        assert_eq!(fingerprint(&f.pool).await, unchanged);
    }
    let after = fingerprint(&f.pool).await;
    for (table, old) in before.as_object().unwrap() {
        if ![
            "catalog_sites",
            "catalog_groups",
            "catalog_lines",
            "access_business_audit",
            "access_sessions",
        ]
        .contains(&table.as_str())
        {
            assert_eq!(&after[table], old, "{table}");
        }
    }
    for table in ["catalog_sites", "catalog_groups", "catalog_lines"] {
        for old in before[table].as_array().unwrap() {
            let current = after[table]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == old["id"])
                .unwrap();
            if old["id"].as_str().unwrap().ends_with("_b") {
                assert_eq!(current, old, "另一对象必须不变");
            } else {
                let mut old = old.as_object().unwrap().clone();
                let mut current = current.as_object().unwrap().clone();
                for field in ["name", "model_name", "version"] {
                    old.remove(field);
                    current.remove(field);
                }
                assert_eq!(old, current, "模型键、所属关系、授权及上架等字段必须不变");
            }
        }
    }
    let audit = &after["access_business_audit"];
    assert_eq!(audit.as_array().unwrap().len(), 3);
    for row in audit.as_array().unwrap() {
        assert_eq!(row["operation"], "catalog_write");
        assert_eq!(row["resource_version"], 2);
        assert_eq!(row["result_code"], "committed");
        assert!(!row.to_string().contains("改名"));
    }
    // 审计失败必须回滚图标、名称、版本与活动，不能返回成功。
    sqlx::query("CREATE FUNCTION reject_metadata_audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'synthetic audit failure'; END $$").execute(&f.pool).await.unwrap();
    sqlx::query("CREATE TRIGGER reject_metadata_audit BEFORE INSERT ON access_business_audit FOR EACH ROW EXECUTE FUNCTION reject_metadata_audit()").execute(&f.pool).await.unwrap();
    let before_rollback = fingerprint(&f.pool).await;
    assert_eq!(
        f.call("PUT", path, custom(2, "应该回滚")).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(fingerprint(&f.pool).await, before_rollback);
    assert_eq!(
        f.catalog.set_line_state("line_a", 1, true, true).await,
        Err(api_manger_catalog::Error::Conflict)
    );
    assert_eq!(
        fingerprint(&f.pool).await,
        before_rollback,
        "已有业务必须继续拒绝旧分组版本"
    );
    // 已构造的领域身份也必须重新读取角色，不能信任 HTTP 先前判定。
    sqlx::query("UPDATE access_users SET role='reader' WHERE login='metadata_admin'")
        .execute(&f.pool)
        .await
        .unwrap();
    let revoked = fingerprint(&f.pool).await;
    assert_eq!(
        f.catalog
            .update_metadata(
                MetadataKind::Site,
                "site_a",
                2,
                "撤权后",
                MetadataIcon::Preserve
            )
            .await
            .unwrap_err(),
        api_manger_catalog::Error::Forbidden
    );
    assert_eq!(
        f.call("PUT", path, custom(2, "撤权后")).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(fingerprint(&f.pool).await, revoked);
    f.close().await;
}

#[tokio::test]
async fn metadata_manual_icon_refresh_preserve_restore_digest_and_capacity_race() {
    let f = Fixture::new().await;
    let path = "/api/v1/catalog/sites/site_a/metadata";
    let icon_path = "/api/v1/catalog/sites/site_a/icon";
    assert_eq!(
        f.call("PUT", path, custom(1, "人工名")).await.1["icon_mode"],
        "custom"
    );
    let icon_bytes = |cookie: String| {
        Request::builder()
            .uri(icon_path)
            .header("cookie", cookie)
            .body(Body::empty())
            .unwrap()
    };
    let response = f
        .app
        .clone()
        .oneshot(icon_bytes(f.cookie.clone()))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    let bytes = to_bytes(response.into_body(), 262_144).await.unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(
        f.call(
            "PUT",
            path,
            json!({"expected_version":2,"display_name":"人工名二"})
        )
        .await
        .1["icon_mode"],
        "custom"
    );
    let before = fingerprint(&f.pool).await;
    assert_eq!(
        f.call("PUT", path, custom(3, "人工名二")).await.1["version"],
        3
    );
    assert_eq!(fingerprint(&f.pool).await, before);
    sqlx::query("INSERT INTO catalog_identities(entry_url,site_id,confirmed_by) VALUES('https://a.example.invalid','site_a','entry')").execute(&f.pool).await.unwrap();
    Catalog::new(f.pool.clone())
        .record_snapshot(Snapshot {
            source: "metadata_fixture".into(),
            stable_id: "stable".into(),
            revision_key: "new".into(),
            name: "来源新名".into(),
            entry_url: "https://a.example.invalid".into(),
            source_url: "https://source.example.invalid/pricing".into(),
            captured_at: chrono::Utc::now(),
            ambiguous: false,
            payload: json!({}),
        })
        .await
        .unwrap();
    let current = f.call("GET", path, Value::Null).await.1;
    assert_eq!(current["display_name"], "人工名二");
    assert_eq!(current["version"], 3);
    assert_eq!(current["icon_mode"], "custom");
    let response = f
        .app
        .clone()
        .oneshot(icon_bytes(f.cookie.clone()))
        .await
        .unwrap();
    assert_eq!(
        to_bytes(response.into_body(), 262_144).await.unwrap(),
        bytes
    );
    // 摘要损坏不允许返回任意存储内容；恢复自动无来源许可则按当前人工名首字回退。
    sqlx::query("UPDATE catalog_manual_icons SET sha256=repeat('0',64) WHERE site_id='site_a'")
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(
        f.call("GET", icon_path, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        f.call(
            "PUT",
            path,
            json!({"expected_version":3,"display_name":"人工名二","icon":{"mode":"automatic"}})
        )
        .await
        .1["version"],
        4
    );
    assert_eq!(
        f.call("GET", icon_path, Value::Null).await.1["fallback_initial"],
        "人"
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_manual_icons")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);

    // 预填 127 个槽位；两个不同站点及独立会话竞争最后一格。
    let (normalized, width, height) =
        api_manger_discovery::fetch::decode_uploaded_icon(PNG, "image/png").unwrap();
    let digest = api_manger_discovery::fetch::icon_digest(&normalized);
    sqlx::query("INSERT INTO catalog_sites(id,name,entry_url) SELECT 'capacity_'||s,'容量测试','https://capacity.example.invalid/'||s FROM generate_series(1,127) s").execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO catalog_manual_icons(site_id,slot,sha256,bytes,width,height) SELECT 'capacity_'||s,s,$1,$2,$3,$4 FROM generate_series(1,127) s")
        .bind(&digest).bind(&normalized).bind(width as i32).bind(height as i32).execute(&f.pool).await.unwrap();
    let cookie2 = login(&f.app, "metadata_admin").await;
    let c2 = Catalog::authorized(
        f.pool.clone(),
        RequestIdentity::from_cookie(cookie2.split_once('=').unwrap().1).unwrap(),
    );
    let icon = || MetadataIcon::Custom {
        bytes: normalized.clone(),
        width,
        height,
    };
    let (a, b) = tokio::join!(
        f.catalog
            .update_metadata(MetadataKind::Site, "site_a", 4, "人工名二", icon()),
        c2.update_metadata(MetadataKind::Site, "site_b", 1, "初始站点", icon())
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    assert!(
        a.as_ref()
            .err()
            .or(b.as_ref().err())
            .is_some_and(|e| *e == api_manger_catalog::Error::Conflict)
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_manual_icons")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(count, 128);
    // 槽位 CHECK/UNIQUE 不能在直接并发写入时被绕过。
    assert!(sqlx::query("INSERT INTO catalog_manual_icons(site_id,slot,sha256,bytes,width,height) VALUES('site_b',129,$1,$2,1,1)").bind(digest).bind(normalized).execute(&f.pool).await.is_err());
    f.close().await;
}
