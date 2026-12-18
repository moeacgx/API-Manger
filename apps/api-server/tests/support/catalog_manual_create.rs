//! 合成数据库回归：仅由 discovery_application 的隔离 PostgreSQL matrix 执行。
use api_manger_access::{Access, Secret, authorization::RequestIdentity, postgres::PostgresStore};
use api_manger_catalog::{Catalog, ManualCreate, ManualKind};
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
const ORIGIN: &str = "https://localhost";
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
            "m2_manual_create_{}",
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
                "manual_create_admin",
                Secret::new("synthetic-metadata-only-passphrase".into()),
            )
            .await
            .unwrap();
        sqlx::query("INSERT INTO access_users(login,password_hash,role) SELECT 'manual_create_reader',password_hash,'reader' FROM access_users WHERE id=$1")
            .bind(admin).execute(&pool).await.unwrap();
        let app = api_server::router_with_auth(
            pool.clone(),
            AuthConfig::parse(ORIGIN, false, "127.0.0.1:8080".parse().unwrap()).unwrap(),
        );
        let cookie = login(&app, "manual_create_admin").await;
        let reader = login(&app, "manual_create_reader").await;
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
    if method == "POST" {
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    let status = response.status();
    let body = to_bytes(response.into_body(), 500_000).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

// 全部当前 schema 的业务表均参加比对，新增副作用表也不能静默漏测。
async fn fingerprint(pool: &PgPool) -> Value {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT tablename FROM pg_tables WHERE schemaname=current_schema() ORDER BY tablename",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut result = serde_json::Map::new();
    for table in tables {
        let quoted = table.replace('"', "\"\"");
        let value: Value = sqlx::query_scalar(&format!("SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text),'[]'::jsonb) FROM \"{quoted}\" t"))
            .fetch_one(pool).await.unwrap();
        result.insert(table, value);
    }
    Value::Object(result)
}
fn input(version: i64, key: &str, name: &str) -> Value {
    json!({"expected_parent_version":version,"stable_key":key,"display_name":name})
}
fn domain_input(version: i64, key: &str) -> ManualCreate {
    serde_json::from_value(input(version, key, "同名资料")).unwrap()
}
fn only_changes(before: &Value, after: &Value, allowed: &[&str]) {
    for (table, value) in before.as_object().unwrap() {
        if !allowed.contains(&table.as_str()) {
            assert_eq!(&after[table], value, "禁止额外副作用：{table}");
        }
    }
}

#[tokio::test]
async fn manual_create_cookie_origin_reader_dto_parent_version_and_revocation_are_atomic() {
    let f = Fixture::new().await;
    f.age_sessions().await;
    let before = fingerprint(&f.pool).await;
    for path in [
        "/api/v1/catalog/sites/site_a/groups/manual",
        "/api/v1/catalog/groups/group_a/lines/manual",
    ] {
        for (cookie, origin, status, code) in [
            (
                None,
                Some(ORIGIN),
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
            ),
            (
                Some(f.reader.as_str()),
                Some(ORIGIN),
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
            (
                Some(f.cookie.as_str()),
                None,
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
            (
                Some(f.cookie.as_str()),
                Some("https://evil.invalid"),
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
        ] {
            let (actual, body) = call(
                &f.app,
                "POST",
                path,
                cookie,
                origin,
                input(1, "Vendor/model-v2", "名称"),
            )
            .await;
            assert_eq!(actual, status);
            assert_eq!(body["error"]["code"], code);
        }
        for method in ["GET", "PUT", "PATCH", "DELETE"] {
            assert_eq!(
                f.call(method, path, input(1, "key", "名称")).await.0,
                StatusCode::METHOD_NOT_ALLOWED
            );
        }
        for invalid in [
            input(0, "key", "名称"),
            input(-1, "key", "名称"),
            input(9_007_199_254_740_992, "key", "名称"),
            input(1, "", "名称"),
            input(1, " key", "名称"),
            input(1, "key\u{2003}", "名称"),
            input(1, "a\nb", "名称"),
            input(1, &"中".repeat(67), "名称"),
            input(1, "key", ""),
            input(1, "key", "\n名称"),
            input(1, "key", &"字".repeat(81)),
            json!({"expected_parent_version":1,"stable_key":"key","display_name":"名称","description":""}),
            json!({"expected_parent_version":1,"stable_key":"key","display_name":"名称","listed":true}),
            json!({"expected_parent_version":1.5,"stable_key":"key","display_name":"名称"}),
            json!({"expected_parent_version":"1","stable_key":"key","display_name":"名称"}),
            json!({"expected_parent_version":null,"stable_key":"key","display_name":"名称"}),
            input(1, "key", &"x".repeat(5000)),
        ] {
            let (status, body) = f.call("POST", path, invalid).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(body["error"]["code"], "invalid_input");
        }
        let (status, body) = f.call("POST", path, input(2, "key", "过期版本")).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"]["code"], "conflict");
    }
    for path in [
        "/api/v1/catalog/sites/group_a/groups/manual",
        "/api/v1/catalog/groups/site_a/lines/manual",
    ] {
        let (status, body) = f.call("POST", path, input(1, "key", "不存在")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"]["code"], "not_found");
    }
    assert_eq!(fingerprint(&f.pool).await, before);
    // HTTP 门禁通过后构造的身份仍须在写事务重新核验角色。
    sqlx::query("UPDATE access_users SET role='reader' WHERE login='manual_create_admin'")
        .execute(&f.pool)
        .await
        .unwrap();
    let revoked = fingerprint(&f.pool).await;
    for (kind, parent, path) in [
        (
            ManualKind::Group,
            "site_a",
            "/api/v1/catalog/sites/site_a/groups/manual",
        ),
        (
            ManualKind::Line,
            "group_a",
            "/api/v1/catalog/groups/group_a/lines/manual",
        ),
    ] {
        assert_eq!(
            f.catalog
                .create_manual(kind, parent, &domain_input(1, "key"))
                .await
                .unwrap_err(),
            api_manger_catalog::Error::Forbidden
        );
        assert_eq!(
            f.call("POST", path, input(1, "key", "撤权")).await.0,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(fingerprint(&f.pool).await, revoked);
    sqlx::query("UPDATE access_users SET role='administrator' WHERE login='manual_create_admin'")
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '31 minutes'")
        .execute(&f.pool)
        .await
        .unwrap();
    let expired = fingerprint(&f.pool).await;
    for (kind, parent, path) in [
        (
            ManualKind::Group,
            "site_a",
            "/api/v1/catalog/sites/site_a/groups/manual",
        ),
        (
            ManualKind::Line,
            "group_a",
            "/api/v1/catalog/groups/group_a/lines/manual",
        ),
    ] {
        assert_eq!(
            f.catalog
                .create_manual(kind, parent, &domain_input(1, "key"))
                .await
                .unwrap_err(),
            api_manger_catalog::Error::Unauthenticated
        );
        assert_eq!(
            f.call("POST", path, input(1, "key", "expired")).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(fingerprint(&f.pool).await, expired);
    f.close().await;
}

#[tokio::test]
async fn manual_create_exact_keys_cross_parent_same_name_and_no_automatic_effects() {
    let f = Fixture::new().await;
    for (kind, plural, parent, table, key_column, name_column, parent_column) in [
        (
            "group",
            "sites",
            "site_a",
            "catalog_groups",
            "upstream_key",
            "name",
            "site_id",
        ),
        (
            "line",
            "groups",
            "group_a",
            "catalog_lines",
            "model_key",
            "model_name",
            "group_id",
        ),
    ] {
        let child_plural = if kind == "group" { "groups" } else { "lines" };
        let path = format!("/api/v1/catalog/{plural}/{parent}/{child_plural}/manual");
        // 键保持所有内部字节、大小写、命名空间；名称沿用 metadata_name 的 trim。
        let key = "Vendor/模型  v2";
        f.age_sessions().await;
        let before = fingerprint(&f.pool).await;
        let (status, created) = f.call("POST", &path, input(1, key, "  同名资料  ")).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(created.as_object().unwrap().len(), 8);
        let id = created["id"].as_str().unwrap();
        assert!(!id.is_empty());
        assert_eq!(
            created,
            json!({"id":id,"kind":kind,"parent_id":parent,"parent_version":1,"stable_key":key,"display_name":"同名资料","version":1,"listed":false})
        );
        let row: Value =
            sqlx::query_scalar(&format!("SELECT to_jsonb(t) FROM {table} t WHERE id=$1"))
                .bind(id)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        assert_eq!(row[key_column], key);
        assert_eq!(row[name_column], "同名资料");
        assert_eq!(row[parent_column], parent);
        assert_eq!(row["version"], 1);
        assert_eq!(row["listed"], false);
        if kind == "group" {
            assert_eq!(row["description"], "");
            assert!(row["category_key"].is_null());
        } else {
            assert!(row["current_quote_id"].is_null());
        }
        let after = fingerprint(&f.pool).await;
        only_changes(
            &before,
            &after,
            &[
                table,
                "access_business_audit",
                "access_sessions",
                "catalog_publication_events",
            ],
        );
        assert_ne!(before["access_sessions"], after["access_sessions"]);
        assert_eq!(
            after["access_business_audit"].as_array().unwrap().len(),
            before["access_business_audit"].as_array().unwrap().len() + 1
        );
        let audits = after["access_business_audit"].as_array().unwrap();
        let audit = audits.iter().find(|a| a["resource_ref"] == id).unwrap();
        assert_eq!(audit["operation"], "catalog_write");
        assert_eq!(audit["resource_version"], 1);
        assert_eq!(audit["result_code"], "committed");
        assert!(audit["instance_id"].is_null());
        assert!(
            after["access_users"]
                .as_array()
                .unwrap()
                .iter()
                .any(|u| u["id"] == audit["actor_id"] && u["login"] == "manual_create_admin")
        );
        assert!(!audit.to_string().contains(key));
        assert!(!audit.to_string().contains("同名资料"));
        if kind == "group" {
            let events: Vec<_> = after["catalog_publication_events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["group_id"] == id)
                .collect();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0]["kind"], "tracking_started");
            assert_eq!(events[0]["after_listed"], false);
            assert_eq!(events[0]["generation"], 0);
            assert_eq!(events[0]["site_id"], parent);
        } else {
            assert_eq!(
                after["catalog_publication_events"],
                before["catalog_publication_events"]
            );
            let eligibility = f.catalog.eligibility(id, None).await.unwrap();
            assert!(!eligibility.eligible);
            for reason in ["site_unauthorized", "group_unlisted", "line_unlisted"] {
                assert!(eligibility.reasons.contains(&reason));
            }
        }
        // 重放只拒绝，不能用不同名称覆盖已有对象或刷新会话。
        f.age_sessions().await;
        let before_duplicate = fingerprint(&f.pool).await;
        assert_eq!(
            f.call("POST", &path, input(1, key, "不准覆盖")).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(fingerprint(&f.pool).await, before_duplicate);
        let other_path = path.replace(parent, &parent.replace("_a", "_b"));
        let (status, other) = f.call("POST", &other_path, input(1, key, "同名资料")).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_ne!(other["id"], created["id"]);
        assert_eq!(other["parent_id"], parent.replace("_a", "_b"));
        for distinct_key in ["vendor/模型  v2", "vendor/model-v2"] {
            let (status, same_name) = f
                .call("POST", &path, input(1, distinct_key, "同名资料"))
                .await;
            assert_eq!(status, StatusCode::CREATED);
            assert_ne!(same_name["id"], created["id"]);
        }
    }
    f.close().await;
}

#[tokio::test]
async fn manual_create_unique_parent_key_race_and_audit_failure_roll_back_tracking() {
    let f = Fixture::new().await;
    let cookie2 = login(&f.app, "manual_create_admin").await;
    let other = Catalog::authorized(
        f.pool.clone(),
        RequestIdentity::from_cookie(cookie2.split_once('=').unwrap().1).unwrap(),
    );
    for (kind, parent, table, column) in [
        (
            ManualKind::Group,
            "site_a",
            "catalog_groups",
            "upstream_key",
        ),
        (ManualKind::Line, "group_a", "catalog_lines", "model_key"),
    ] {
        let before = fingerprint(&f.pool).await;
        let request = domain_input(1, "race/model");
        let (a, b) = tokio::join!(
            f.catalog.create_manual(kind, parent, &request),
            other.create_manual(kind, parent, &request)
        );
        assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
        assert_eq!(
            a.as_ref().err().or(b.as_ref().err()),
            Some(&api_manger_catalog::Error::Conflict)
        );
        let count: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {table} WHERE {column}='race/model'"
        ))
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(count, 1);
        let after = fingerprint(&f.pool).await;
        assert_eq!(
            after["access_business_audit"].as_array().unwrap().len(),
            before["access_business_audit"].as_array().unwrap().len() + 1
        );
        only_changes(
            &before,
            &after,
            &[
                table,
                "access_business_audit",
                "access_sessions",
                "catalog_publication_events",
            ],
        );
    }
    f.age_sessions().await;
    sqlx::query("CREATE FUNCTION reject_manual_audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'synthetic audit failure'; END $$")
        .execute(&f.pool).await.unwrap();
    sqlx::query("CREATE TRIGGER reject_manual_audit BEFORE INSERT ON access_business_audit FOR EACH ROW EXECUTE FUNCTION reject_manual_audit()")
        .execute(&f.pool).await.unwrap();
    let before = fingerprint(&f.pool).await;
    for path in [
        "/api/v1/catalog/sites/site_a/groups/manual",
        "/api/v1/catalog/groups/group_a/lines/manual",
    ] {
        let (status, body) = f
            .call("POST", path, input(1, "must-rollback", "不留对象"))
            .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body["error"]["code"], "unavailable");
        assert_eq!(fingerprint(&f.pool).await, before);
    }
    f.close().await;
}

// 等待明确的行锁阻塞后才提交变更；不用猜测异步任务是否已经读过父级。
async fn wait_for_parent_lock(pool: &PgPool, blocker: i32) {
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            let waiting: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE $1=ANY(pg_blocking_pids(pid)) AND query LIKE 'SELECT id,version,%FROM catalog_%FOR UPDATE')")
                .bind(blocker).fetch_one(pool).await.unwrap();
            if waiting { break; }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }).await.expect("新增必须在当前父级行锁处等待");
}

#[tokio::test]
async fn manual_create_rechecks_parent_scope_and_version_after_lock_wait() {
    let f = Fixture::new().await;
    // 只在本用例腾出目标站点的键，让迁移事务只改变待测分组的归属。
    sqlx::query("UPDATE catalog_groups SET upstream_key='target-group' WHERE id='group_b'")
        .execute(&f.pool)
        .await
        .unwrap();
    f.age_sessions().await;
    // 线路创建先读旧归属；父组锁释放后必须复核，不能写入已转移的组。
    let mut tx = f.pool.begin().await.unwrap();
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE catalog_groups SET site_id='site_b' WHERE id='group_a'")
        .execute(&mut *tx)
        .await
        .unwrap();
    let catalog = f.catalog.clone();
    let pending = tokio::spawn(async move {
        catalog
            .create_manual(ManualKind::Line, "group_a", &domain_input(1, "wrong-scope"))
            .await
    });
    wait_for_parent_lock(&f.pool, blocker).await;
    tx.commit().await.unwrap();
    assert_eq!(
        pending.await.unwrap().unwrap_err(),
        api_manger_catalog::Error::NotFound
    );
    let before = fingerprint(&f.pool).await;
    assert!(
        before["catalog_lines"]
            .as_array()
            .unwrap()
            .iter()
            .all(|l| l["model_key"] != "wrong-scope")
    );
    assert_eq!(before["access_business_audit"], json!([]));
    // 即使等待前版本有效，等待期间被更新后也必须拒绝。
    let mut tx = f.pool.begin().await.unwrap();
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE catalog_sites SET version=2 WHERE id='site_a'")
        .execute(&mut *tx)
        .await
        .unwrap();
    let catalog = f.catalog.clone();
    let pending = tokio::spawn(async move {
        catalog
            .create_manual(
                ManualKind::Group,
                "site_a",
                &domain_input(1, "stale-after-wait"),
            )
            .await
    });
    wait_for_parent_lock(&f.pool, blocker).await;
    tx.commit().await.unwrap();
    assert_eq!(
        pending.await.unwrap().unwrap_err(),
        api_manger_catalog::Error::Conflict
    );
    let after = fingerprint(&f.pool).await;
    only_changes(&before, &after, &["catalog_sites"]);
    // 当前父版本恰好为安全整数上限仍可新增；它不会被 +1。
    sqlx::query("UPDATE catalog_sites SET version=9007199254740991 WHERE id='site_a'")
        .execute(&f.pool)
        .await
        .unwrap();
    let created = f
        .catalog
        .create_manual(
            ManualKind::Group,
            "site_a",
            &domain_input(9_007_199_254_740_991, "max-parent"),
        )
        .await
        .unwrap();
    assert_eq!(created.parent_version, 9_007_199_254_740_991);
    let version: i64 = sqlx::query_scalar("SELECT version FROM catalog_sites WHERE id='site_a'")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(version, 9_007_199_254_740_991);
    f.close().await;
}

#[tokio::test]
async fn index_exclusions_precede_pagination_and_model_minimum_and_allow_recovery() {
    let f = Fixture::new().await;
    let settings = "/api/v1/catalog/index-settings";
    let preview = "/api/v1/catalog/index-settings/preview";
    let models = "/api/v1/catalog/models?sort=multiplier&q=same-model";
    let ranking = "/api/v1/catalog/groups/ranking?sort=multiplier&limit=1";
    let current = f.call("GET", settings, Value::Null).await.1;
    assert_eq!(
        current,
        json!({"version":0,"match_field":"group","keywords":[]})
    );
    for (method, path) in [("GET", settings), ("PUT", settings), ("POST", preview)] {
        let response = call(
            &f.app,
            method,
            path,
            Some(&f.reader),
            Some(ORIGIN),
            Value::Null,
        )
        .await;
        assert_eq!(response.0, StatusCode::FORBIDDEN);
    }
    sqlx::query("UPDATE catalog_groups SET name='Claude-测试通道' WHERE id='group_a'")
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO catalog_upstream_accounts(id,site_id,display_name) VALUES('acct','site_a','Dev%渠道')")
        .execute(&f.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO catalog_account_groups VALUES('site_a','acct','group_a','same-group')",
    )
    .execute(&f.pool)
    .await
    .unwrap();
    for (site, rate) in [("site_a", "0.5"), ("site_b", "2")] {
        sqlx::query(
            "INSERT INTO catalog_sources(id,source,stable_id,site_id) VALUES($1,'fixture',$1,$1)",
        )
        .bind(site)
        .execute(&f.pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO catalog_snapshots(source_id,revision_key,url,captured_at,payload,review_required)
                     VALUES($1,'1','https://example.invalid',now(),$2,false)")
            .bind(site).bind(json!({"groups":{"state":"reported","value":[
                {"key":"same-group","multiplier":rate}, {"key":"extra","name":"Claude 测试分组"}
            ]}})).execute(&f.pool).await.unwrap();
    }
    let rules = json!({"match_field":"both","keywords":[" 测试 ","dev%","DEV%",""]});
    let request = json!({"rules":rules,"expected_version":0});
    let draft = json!({"rules":rules,"page":1});
    let before = f.call("POST", preview, draft.clone()).await.1;
    assert_eq!(before["total"], 3);
    let channel = json!({"rules":{"match_field":"site","keywords":["dev%"]},"page":1});
    let matches = f.call("POST", preview, channel).await.1;
    assert_eq!(matches["total"], 1);
    assert_eq!(matches["items"][0]["matched_keywords"], json!(["dev%"]));
    assert_eq!(
        f.call("GET", models, Value::Null).await.1["items"][0]["minimum"],
        "0.5"
    );
    let saved = f.call("PUT", settings, request.clone()).await;
    assert_eq!(saved.0, StatusCode::OK);
    assert_eq!(saved.1["keywords"], json!(["测试", "dev%"]));
    assert_eq!(f.call("GET", settings, Value::Null).await.1, saved.1);
    assert_eq!(
        f.call("PUT", settings, request).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(f.call("POST", preview, draft).await.1, before);
    let groups = call(&f.app, "GET", ranking, Some(&f.reader), None, Value::Null)
        .await
        .1;
    assert_eq!(groups["counts"]["all"], 1);
    assert_eq!(groups["items"][0]["group_id"], "group_b");
    let search = "/api/v1/catalog/groups/ranking?q=Claude";
    assert_eq!(f.call("GET", search, Value::Null).await.1["total"], 0);
    let model = f.call("GET", models, Value::Null).await.1;
    assert_eq!(model["items"][0]["minimum"], "2");
    assert_eq!(model["items"][0]["groups"], 1);
    let detail = "/api/v1/catalog/lines?model_key=same-model&sort=multiplier";
    assert_eq!(f.call("GET", detail, Value::Null).await.1["total"], 1);
    let raw = "/api/v1/catalog/groups/ranking?site_id=site_a&account_id=acct&source_records=true";
    assert_eq!(f.call("GET", raw, Value::Null).await.1["total"], 1);
    assert_eq!(
        call(&f.app, "GET", raw, Some(&f.reader), None, Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let clear = json!({"expected_version":1,"rules":{"match_field":"group","keywords":[]}});
    assert_eq!(f.call("PUT", settings, clear).await.0, StatusCode::OK);
    assert_eq!(f.call("GET", ranking, Value::Null).await.1["total"], 4);
    assert_eq!(
        f.call("GET", models, Value::Null).await.1["items"][0]["minimum"],
        "0.5"
    );
    f.close().await;
}

#[tokio::test]
async fn manual_create_http_json_is_bounded_strict_and_no_store() {
    let f = Fixture::new().await;
    f.age_sessions().await;
    let before = fingerprint(&f.pool).await;
    for path in [
        "/api/v1/catalog/sites/site_a/groups/manual",
        "/api/v1/catalog/groups/group_a/lines/manual",
    ] {
        let good = input(1, "vendor/model-v2", "名称").to_string();
        for (content_type,body) in [
            ("text/plain",good.clone()),
            ("application/json","{".into()),
            ("application/json",r#"{"expected_parent_version":1,"stable_key":"a","stable_key":"b","display_name":"名称"}"#.into()),
            // 名称和键合法，仅 JSON 后的空格将原始请求体推过上限。
            ("application/json",format!("{good}{}"," ".repeat(4097-good.len()))),
        ] {
            let response=f.app.clone().oneshot(Request::builder().method("POST").uri(path)
                .header("cookie",&f.cookie).header("origin",ORIGIN).header("content-type",content_type)
                .body(Body::from(body)).unwrap()).await.unwrap();
            assert_eq!(response.status(),StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(response.headers()["cache-control"],"no-store");
            let body:Value=serde_json::from_slice(&to_bytes(response.into_body(),1024).await.unwrap()).unwrap();
            assert_eq!(body["error"]["code"],"invalid_input");
        }
    }
    assert_eq!(fingerprint(&f.pool).await, before);
    f.close().await;
}
