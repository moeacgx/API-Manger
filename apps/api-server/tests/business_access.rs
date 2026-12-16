#![cfg(feature = "postgres-integration")]
//! 只使用 CI 隔离 PostgreSQL；通过正式 Cookie 路由和实际角色验证业务权限。
use api_manger_access::{Access, Secret, authorization::RequestIdentity, postgres::PostgresStore};
use api_manger_catalog::{Catalog, Classification, CreateSite, domain::QuoteInput};
use api_manger_intake::{
    Intake,
    application::{ClaimKind, Queue},
    domain::RuleSpec,
    postgres::UpdateRule,
};
use api_manger_runtime::DatabaseConfig;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;

#[path = "support/approval_lock_leases.rs"]
mod approval_lock_leases;

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    origin: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", "Bearer static-token-must-never-authorize")
        .header("x-role", "administrator")
        .header("x-instance-id", "upstream-b");
    if let Some(cookie) = cookie {
        req = req.header("cookie", cookie);
    }
    if let Some(origin) = origin {
        req = req.header("origin", origin);
    }
    let response = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 2_000_000).await.unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}
async fn login(app: &Router, name: &str, lease_fixture: Option<&PgPool>) -> String {
    // Lease scenarios exercise the same authenticated routes, but need not
    // repeat six Argon2 verifications per isolated schema. The cookie contract
    // case below still logs in every role through HTTP.
    if let Some(pool) = lease_fixture {
        use sha2::{Digest, Sha256};
        let token = format!("{:x}", Sha256::digest(format!("lease-fixture:{name}")));
        let digest = format!("{:x}", Sha256::digest(token.as_bytes()));
        let session = sqlx::query(
            "INSERT INTO access_sessions(token_digest,actor_id,session_version)
             SELECT $1,id,session_version FROM access_users WHERE login=$2 AND enabled",
        )
        .bind(digest)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
        assert_eq!(session.rows_affected(), 1);
        return format!("__Host-api_manger_session={token}");
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", "https://localhost")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"login":name,"password":"synthetic-ci-passphrase-only"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // 不在失败信息中回显 Cookie 或登录请求。
    let cookie = response.headers()["set-cookie"].to_str().unwrap();
    assert!(cookie.contains("Secure; HttpOnly; SameSite=Strict"));
    cookie.split(';').next().unwrap().to_owned()
}
fn spec(instance: &str) -> Value {
    json!({"name":"合成规则","tag_keys":["codex_plus"],"match_mode":"any","max_multiplier":"0.25",
        "plan":{"key":"secure_fixture","version":1,"executor":"deterministic_simulation","rounds":1,"checks":["availability"]},
        "target":{"instance_id":instance,"group_id":"simulated-target-only"}})
}
async fn fingerprint(pool: &PgPool) -> Value {
    sqlx::query_scalar("SELECT jsonb_build_array((SELECT count(*) FROM intake_rule_versions),(SELECT count(*) FROM intake_executions),(SELECT count(*) FROM intake_jobs),(SELECT count(*) FROM intake_plans),(SELECT count(*) FROM catalog_sites),(SELECT coalesce(sum(version),0) FROM catalog_groups),(SELECT count(*) FROM catalog_quotes),(SELECT count(*) FROM discovery_operations),(SELECT count(*) FROM access_business_audit),(SELECT count(*) FROM intake_approval_versions),(SELECT count(*) FROM intake_binding_tasks),(SELECT count(*) FROM intake_approval_audit),(SELECT count(*) FROM downstream_binding_intents))")
        .fetch_one(pool).await.unwrap()
}
async fn grant(pool: &PgPool, actor: i64, instance: i64, permission: &str) {
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,$3)")
        .bind(actor)
        .bind(instance)
        .bind(permission)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn cookie_routes_enforce_roles_scopes_revocation_and_atomic_audit() {
    business_access_case(None).await;
}

async fn business_access_case(case: Option<approval_lock_leases::Case>) {
    let root = DatabaseConfig::from_env()
        .expect("CI 专用库不可省略")
        .pool();
    let schema = format!(
        "m2_access_{}",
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
    // 新合同复用正式路由、规则执行及审批；失败时也回收本用例的隔离模式。
    use futures_util::FutureExt;
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(45),
        std::panic::AssertUnwindSafe(business_access_body(&pool, case)).catch_unwind(),
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(3), pool.close())
        .await
        .expect("关闭合同连接池超时");
    tokio::time::timeout(std::time::Duration::from_secs(4), async {
        let mut cleanup = root.acquire().await.unwrap();
        sqlx::query("SET statement_timeout='3s'")
            .execute(&mut *cleanup)
            .await
            .unwrap();
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&mut *cleanup)
            .await
            .unwrap();
        drop(cleanup);
        root.close().await;
    })
    .await
    .expect("隔离模式清理超时");
    match outcome.expect("业务合同超过 45 秒") {
        Ok(()) => {}
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

async fn business_access_body(pool: &PgPool, case: Option<approval_lock_leases::Case>) {
    // 保留原用例的连接池调用方式，所有场景使用自己的隔离模式。
    let pool = pool.clone();
    let access = Access::new(PostgresStore::new(pool.clone()));
    let admin = access
        .initialize(
            "m2_admin",
            Secret::new("synthetic-ci-passphrase-only".into()),
        )
        .await
        .unwrap();
    let mut actors = Vec::new();
    for (name, role) in [
        ("config_a", "configurator"),
        ("config_b", "configurator"),
        ("reader", "reader"),
        ("approver", "approver"),
        ("agent", "agent"),
    ] {
        let id:i64=sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) SELECT $1,password_hash,$2 FROM access_users WHERE id=$3 RETURNING id")
            .bind(name).bind(role).bind(admin).fetch_one(&pool).await.unwrap();
        actors.push(id);
    }
    let instance_a: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('同名实例') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let instance_b: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('同名实例') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for (key, id) in [("upstream-a", instance_a), ("upstream-b", instance_b)] {
        sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
            .bind(key)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }
    for (actor, instance) in [
        (actors[0], instance_a),
        (actors[1], instance_b),
        (actors[2], instance_a),
        (actors[3], instance_a),
        (actors[4], instance_a),
    ] {
        grant(&pool, actor, instance, "read").await;
        grant(&pool, actor, instance, "configure").await;
    }
    grant(&pool, actors[3], instance_a, "approve_bind").await;
    let source=serde_json::from_value(json!({"id":"secure_source","kind":"administrator","enabled":true,"permission":"administrator_owned","permission_reference":"synthetic-fixture","acquisition":"administrator_import"})).unwrap();
    let app = api_server::router_with_sources(
        pool.clone(),
        api_server::auth::AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap(),
        vec![source],
    );
    let lease_fixture = case.is_some().then_some(&pool);
    let admin_cookie = login(&app, "m2_admin", lease_fixture).await;
    let config_a = login(&app, "config_a", lease_fixture).await;
    let config_b = login(&app, "config_b", lease_fixture).await;
    let reader = login(&app, "reader", lease_fixture).await;
    let approver = login(&app, "approver", lease_fixture).await;
    let agent = login(&app, "agent", lease_fixture).await;
    let origin = Some("https://localhost");
    // 管理员同样需要明确实例授权；显示名称不是稳定映射。
    let before = fingerprint(&pool).await;
    for target in ["upstream-a", "同名实例", "123456"] {
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/intake/rules",
                Some(&admin_cookie),
                origin,
                spec(target)
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(before, fingerprint(&pool).await);
    for instance in [instance_a, instance_b] {
        for permission in ["read", "configure"] {
            grant(&pool, admin, instance, permission).await;
        }
    }
    for cookie in [&admin_cookie, &reader, &config_a, &approver] {
        assert_eq!(
            call(
                &app,
                "GET",
                "/api/v1/catalog/sites",
                Some(cookie),
                None,
                Value::Null
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        call(
            &app,
            "GET",
            "/api/v1/catalog/sites",
            Some(&agent),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    // 静态 Bearer、自报角色/实例、缺 Origin、跨域和只读写入均无业务变化。
    let before = fingerprint(&pool).await;
    for (cookie, origin, status) in [
        (None, origin, StatusCode::UNAUTHORIZED),
        (Some(reader.as_str()), origin, StatusCode::FORBIDDEN),
        (Some(admin_cookie.as_str()), None, StatusCode::FORBIDDEN),
        (
            Some(admin_cookie.as_str()),
            Some("https://foreign.example"),
            StatusCode::FORBIDDEN,
        ),
    ] {
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/catalog/sites",
                cookie,
                origin,
                json!({"name":"拒绝站点","entry_url":"https://denied.example.test"})
            )
            .await
            .0,
            status
        );
    }
    for cookie in [&reader, &approver, &agent] {
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/intake/rules",
                Some(cookie),
                origin,
                spec("upstream-a")
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(before, fingerprint(&pool).await);
    let (status, site) = call(
        &app,
        "POST",
        "/api/v1/catalog/sites",
        Some(&admin_cookie),
        origin,
        json!({"name":"安装级站点","entry_url":"https://secure-install.example.test"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let site_id = site["id"].as_str().unwrap();
    let collect_path = format!("/api/v1/catalog/sites/{site_id}/collect");
    assert_eq!(
        call(
            &app,
            "POST",
            &collect_path,
            Some(&admin_cookie),
            origin,
            Value::Null
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    Catalog::new(pool.clone())
        .fixture_connect(site_id)
        .await
        .unwrap();
    let (status, collected_site) = call(
        &app,
        "POST",
        &format!("/api/v1/catalog/sites/{site_id}/collect"),
        Some(&admin_cookie),
        origin,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(collected_site["collection_state"], "collected");
    assert_eq!(collected_site["version"], site["version"]);
    assert_eq!(collected_site["authorization_state"], "unconfigured");
    let before = fingerprint(&pool).await;
    let (group_cookie, group_status) = if cfg!(feature = "m1-path-fixture") {
        (&reader, StatusCode::FORBIDDEN)
    } else {
        (&admin_cookie, StatusCode::NOT_FOUND)
    };
    for (method, path, cookie, body, expected) in [
        (
            "POST",
            "/api/v1/catalog/snapshots".to_owned(),
            &admin_cookie,
            json!({}),
            StatusCode::NOT_FOUND,
        ),
        (
            "PUT",
            format!("/api/v1/catalog/sites/{site_id}/authorization"),
            &admin_cookie,
            json!({"state":"authorized"}),
            StatusCode::NOT_FOUND,
        ),
        (
            "POST",
            format!("/api/v1/catalog/sites/{site_id}/groups"),
            group_cookie,
            json!({"upstream_key":"fixture","name":"夹具分组","description":"","listed":false}),
            group_status,
        ),
    ] {
        assert_eq!(
            call(&app, method, &path, Some(cookie), origin, body)
                .await
                .0,
            expected,
            "{method} {path}"
        );
    }
    assert_eq!(before, fingerprint(&pool).await);
    let persisted_site = Catalog::new(pool.clone()).site(site_id).await.unwrap();
    assert_eq!(collected_site["version"], persisted_site.version);
    assert_eq!(persisted_site.authorization_state, "unconfigured");
    assert_eq!(persisted_site.group_count, 0);
    let (status, a) = call(
        &app,
        "POST",
        "/api/v1/intake/rules",
        Some(&config_a),
        origin,
        spec("upstream-a"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let a = a["id"].as_str().unwrap().to_owned();
    sqlx::query("INSERT INTO downstream_simulation_targets(instance_id,stable_key,group_id,enabled,allow_bind) VALUES($1,'upstream-a','simulated-target-only',true,true)")
        .bind(instance_a).execute(&pool).await.unwrap();
    let (status, b) = call(
        &app,
        "POST",
        "/api/v1/intake/rules",
        Some(&config_b),
        origin,
        spec("upstream-b"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let b = b["id"].as_str().unwrap().to_owned();
    let path_a = format!("/api/v1/intake/rules/{a}");
    let path_b = format!("/api/v1/intake/rules/{b}");
    let legacy = Intake::new(pool.clone())
        .create(serde_json::from_value(spec("upstream-a")).unwrap())
        .await
        .unwrap();
    assert_eq!(
        call(
            &app,
            "GET",
            &format!("/api/v1/intake/rules/{}", legacy.id),
            Some(&admin_cookie),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (_, list) = call(
        &app,
        "GET",
        "/api/v1/intake/rules",
        Some(&reader),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["id"], a);
    let before = fingerprint(&pool).await;
    for (method, path, body) in [
        ("GET", path_b.clone(), Value::Null),
        ("POST", format!("{path_b}/preview"), Value::Null),
        (
            "POST",
            format!("{path_b}/enqueue"),
            json!({"expected_version":1}),
        ),
        (
            "PUT",
            path_b.clone(),
            json!({"expected_version":1,"rule":spec("upstream-b")}),
        ),
        (
            "DELETE",
            format!("{path_b}?expected_version=1"),
            Value::Null,
        ),
    ] {
        let (status, value) = call(&app, method, &path, Some(&config_a), origin, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(!value.to_string().contains(&b));
    }
    assert_eq!(
        call(
            &app,
            "PUT",
            &path_a,
            Some(&config_a),
            origin,
            json!({"expected_version":1,"rule":spec("upstream-b")})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    for suffix in ["preview", "enqueue"] {
        assert_eq!(
            call(
                &app,
                "POST",
                &format!("{path_a}/{suffix}"),
                Some(&reader),
                origin,
                json!({"expected_version":1})
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    let mut forged = spec("upstream-a");
    forged["role"] = json!("administrator");
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/v1/intake/rules",
            Some(&config_a),
            origin,
            forged
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(before, fingerprint(&pool).await);
    // 通过内部服务构造合成目录，不开放快照/授权 HTTP 后门。
    let catalog = Catalog::new(pool.clone());
    let seeded = catalog
        .create_site(CreateSite {
            name: "合成测试".into(),
            entry_url: "https://secure-seeded.example.test".into(),
        })
        .await
        .unwrap();
    catalog.fixture_connect(&seeded.id).await.unwrap();
    catalog.fixture_authorize(&seeded.id).await.unwrap();
    let group = catalog
        .insert_group(&seeded.id, "fixture", "合成分组", "", true)
        .await
        .unwrap();
    assert_eq!(call(&app,"POST","/api/v1/catalog/tags",Some(&admin_cookie),origin,json!({"key":"codex_plus","name":"合成标签","category_key":"codex","description":"","match_prompt":"","exclude_prompt":""})).await.0,StatusCode::CREATED);
    catalog
        .classify(
            &group,
            1,
            Classification {
                category_key: Some("codex".into()),
                tag_keys: vec!["codex_plus".into()],
            },
        )
        .await
        .unwrap();
    let line = catalog
        .insert_line(&group, "simulation/pass", "合成模型", true)
        .await
        .unwrap();
    let quote = QuoteInput {
        nominal_multiplier: Some("0.2".parse().unwrap()),
        already_effective: true,
        currency: Some("CNY".into()),
        billing_unit: Some("token_reference".into()),
        checked_at: Some(chrono::Utc::now()),
        valid_until: Some(chrono::Utc::now() + chrono::Duration::days(1)),
        ..Default::default()
    };
    catalog.add_quote(&line, 1, quote.clone()).await.unwrap();
    let failed_line = catalog
        .insert_line(&group, "simulation/fail", "同组失败模型", true)
        .await
        .unwrap();
    catalog
        .add_quote(&failed_line, 1, quote.clone())
        .await
        .unwrap();
    // 提交前复核使用独立、尚无绑定意图的真实规则任务。
    let recheck_group = catalog
        .insert_group(&seeded.id, "recheck", "提交前复核分组", "", true)
        .await
        .unwrap();
    catalog
        .classify(
            &recheck_group,
            1,
            Classification {
                category_key: Some("codex".into()),
                tag_keys: vec!["codex_plus".into()],
            },
        )
        .await
        .unwrap();
    let recheck_line = catalog
        .insert_line(&recheck_group, "simulation/pass", "复核模型", true)
        .await
        .unwrap();
    catalog
        .add_quote(&recheck_line, 1, quote.clone())
        .await
        .unwrap();
    // 报价复核使用独立分组、线路和正式规则任务。
    let price_group = catalog
        .insert_group(&seeded.id, "price_recheck", "报价复核分组", "", true)
        .await
        .unwrap();
    catalog
        .classify(
            &price_group,
            1,
            Classification {
                category_key: Some("codex".into()),
                tag_keys: vec!["codex_plus".into()],
            },
        )
        .await
        .unwrap();
    let price_line = catalog
        .insert_line(&price_group, "simulation/pass", "报价复核模型", true)
        .await
        .unwrap();
    catalog.add_quote(&price_line, 1, quote).await.unwrap();
    let classification_path = format!("/api/v1/catalog/groups/{group}/classification");
    let classification =
        json!({"category_key":"codex","tag_keys":["codex_plus"],"expected_version":2});
    let before = fingerprint(&pool).await;
    assert_eq!(
        call(
            &app,
            "PUT",
            &classification_path,
            Some(&reader),
            origin,
            classification.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(before, fingerprint(&pool).await);
    assert_eq!(
        call(
            &app,
            "PUT",
            &classification_path,
            Some(&admin_cookie),
            origin,
            classification.clone()
        )
        .await
        .0,
        StatusCode::OK
    );
    let before = fingerprint(&pool).await;
    assert_eq!(
        call(
            &app,
            "PUT",
            &classification_path,
            Some(&admin_cookie),
            origin,
            classification
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(before, fingerprint(&pool).await);
    for (cookie, path, target) in [
        (&config_a, &path_a, "upstream-a"),
        (&config_b, &path_b, "upstream-b"),
    ] {
        let mut enabled = spec(target);
        enabled["enabled"] = json!(true);
        assert_eq!(
            call(
                &app,
                "PUT",
                path,
                Some(cookie),
                origin,
                json!({"expected_version":1,"rule":enabled})
            )
            .await
            .0,
            StatusCode::OK
        );
        assert_eq!(
            call(
                &app,
                "POST",
                &format!("{path}/preview"),
                Some(cookie),
                origin,
                Value::Null
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        call(
            &app,
            "POST",
            &format!("{path_b}/enqueue"),
            Some(&config_b),
            origin,
            json!({"expected_version":2})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        call(&app, "GET", &path_b, Some(&config_b), None, Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    // 只有新目标授权不能编辑旧实例资源；管理员拥有两端权限才可改目标。
    let before = fingerprint(&pool).await;
    assert_eq!(
        call(
            &app,
            "PUT",
            &path_a,
            Some(&config_b),
            origin,
            json!({"expected_version":2,"rule":spec("upstream-b")})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(before, fingerprint(&pool).await);
    let (status, enqueued) = call(
        &app,
        "POST",
        &format!("{path_a}/enqueue"),
        Some(&config_a),
        origin,
        json!({"expected_version":2}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let exec = enqueued["execution"]["id"].as_str().unwrap();
    for suffix in ["", "/items?limit=1"] {
        let path = format!("/api/v1/intake/executions/{exec}{suffix}");
        assert_eq!(
            call(&app, "GET", &path, Some(&reader), None, Value::Null)
                .await
                .0,
            StatusCode::OK
        );
        let (status, body) = call(&app, "GET", &path, Some(&config_b), None, Value::Null).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(!body.to_string().contains(exec));
    }
    // 两个实例的同标签规则应冲突；仅通过正式命令停用冲突方，再推进审批场景。
    let (status, conflicting) = call(
        &app,
        "POST",
        &format!("{path_a}/preview"),
        Some(&config_a),
        origin,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(conflicting.to_string().contains("target_conflict"));
    assert_eq!(
        call(
            &app,
            "PUT",
            &path_b,
            Some(&config_b),
            origin,
            json!({"expected_version":2,"rule":spec("upstream-b")})
        )
        .await
        .0,
        StatusCode::OK
    );
    // 经正式规则执行队列和确定性模拟 Worker 产生逐模型任务。
    // 通用领取会在执行队列为空时转向任务队列；手动哨兵在本轮推进结束后创建。
    let worker = Intake::new(pool.clone());
    for _ in 0..16 {
        let Some(claim) = worker.claim(ClaimKind::Execution).await.unwrap() else {
            break;
        };
        let mut done = false;
        for _ in 0..16 {
            done = worker.step(&claim).await.unwrap();
            if done {
                break;
            }
        }
        if !done {
            worker.release(&claim).await.unwrap();
        }
    }
    for _ in 0..16 {
        let Some(claim) = worker.claim(ClaimKind::Job).await.unwrap() else {
            break;
        };
        assert!(worker.step(&claim).await.unwrap());
    }
    let manual =
        json!({"line_ids":[line],"max_multiplier":"0.25","plan":spec("upstream-a")["plan"]});
    let before = fingerprint(&pool).await;
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/v1/intake/jobs/manual",
            Some(&config_a),
            origin,
            manual.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(before, fingerprint(&pool).await);
    let (status, manual_receipt) = call(
        &app,
        "POST",
        "/api/v1/intake/jobs/manual",
        Some(&admin_cookie),
        origin,
        manual,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let manual_sentinel = manual_receipt["items"][0]["job"]["id"].as_str().unwrap();
    let passed_job_id: String = sqlx::query_scalar(
        "SELECT id FROM intake_jobs WHERE source='rule' AND rule_id=$1 AND line_id=$2",
    )
    .bind(&a)
    .bind(&line)
    .fetch_one(&pool)
    .await
    .unwrap();
    let passed_status: String = sqlx::query_scalar("SELECT status FROM intake_jobs WHERE id=$1")
        .bind(&passed_job_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(passed_status, "passed_pending_confirmation");
    let (failed_job_id, failed_status): (String, String) = sqlx::query_as(
        "SELECT id,status FROM intake_jobs WHERE source='rule' AND rule_id=$1 AND line_id=$2",
    )
    .bind(&a)
    .bind(&failed_line)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed_status, "failed");
    let (recheck_job_id, recheck_status): (String, String) = sqlx::query_as(
        "SELECT id,status FROM intake_jobs WHERE source='rule' AND rule_id=$1 AND line_id=$2",
    )
    .bind(&a)
    .bind(&recheck_line)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(recheck_status, "passed_pending_confirmation");
    let (price_job_id, price_status, price_rule_version): (String, String, i64) = sqlx::query_as(
        "SELECT id,status,rule_version FROM intake_jobs WHERE source='rule' AND rule_id=$1 AND line_id=$2",
    )
    .bind(&a)
    .bind(&price_line)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(price_status, "passed_pending_confirmation");
    assert_eq!(price_rule_version, 2);
    assert_ne!(price_job_id, passed_job_id);
    assert_ne!(price_job_id, recheck_job_id);
    assert_ne!(recheck_job_id, passed_job_id);
    let manual_after_worker: String =
        sqlx::query_scalar("SELECT status FROM intake_jobs WHERE id=$1")
            .bind(manual_sentinel)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(manual_after_worker, "queued");
    let before_rejected_approval = fingerprint(&pool).await;
    for job in [&failed_job_id, manual_sentinel] {
        assert_eq!(
            call(
                &app,
                "POST",
                &format!("/api/v1/intake/jobs/{job}/approval"),
                Some(&approver),
                origin,
                json!({"expected_version":0,"decision":"approve"})
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
    }
    assert_eq!(fingerprint(&pool).await, before_rejected_approval);
    let approval_path = format!("/api/v1/intake/jobs/{passed_job_id}/approval");
    let before_approval = fingerprint(&pool).await;
    let (reader_approval_status, reader_approval_body) = call(
        &app,
        "POST",
        &approval_path,
        Some(&reader),
        origin,
        json!({"expected_version":0,"decision":"approve"}),
    )
    .await;
    assert_eq!(
        reader_approval_status,
        StatusCode::FORBIDDEN,
        "{reader_approval_body}"
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &approval_path,
            Some(&config_b),
            origin,
            json!({"expected_version":0,"decision":"approve"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(call(&app,"POST",&approval_path,Some(&approver),origin,json!({"expected_version":0,"decision":"approve","passed":true,"authorized":true,"instance_id":"upstream-a"})).await.0,StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(before_approval, fingerprint(&pool).await);
    let (approval_status, approved) = call(
        &app,
        "POST",
        &approval_path,
        Some(&approver),
        origin,
        json!({"expected_version":0,"decision":"approve"}),
    )
    .await;
    assert_eq!(approval_status, StatusCode::OK);
    assert_eq!(approved["task"]["status"], "queued");
    let queue = api_manger_intake::binding_worker::BindingQueue::new(pool.clone());
    if let Some(case) = case {
        approval_lock_leases::run(&pool, &queue, &passed_job_id, case).await;
        return;
    }
    let claim = queue.claim().await.unwrap().expect("审批绑定任务");
    assert_eq!(claim.job_id, passed_job_id);
    assert_eq!(claim.version, 1);
    queue
        .process(
            &claim,
            &api_manger_downstream::simulation::DeterministicAdapter::new(
                api_manger_downstream::simulation::Scenario::SuccessWithId,
            ),
        )
        .await
        .unwrap();
    let (_, bound) = call(
        &app,
        "GET",
        &approval_path,
        Some(&approver),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(bound["task"]["status"], "succeeded");
    assert_eq!(bound["task"]["result"]["simulated"], true);
    assert_eq!(bound["binding_audit"][0]["state"], "confirmed");
    assert_eq!(
        call(
            &app,
            "POST",
            &approval_path,
            Some(&approver),
            origin,
            json!({"expected_version":0,"decision":"approve"})
        )
        .await
        .0,
        StatusCode::OK
    );
    let (reject_status, rejected) = call(
        &app,
        "POST",
        &approval_path,
        Some(&approver),
        origin,
        json!({"expected_version":1,"decision":"reject"}),
    )
    .await;
    assert_eq!(reject_status, StatusCode::OK);
    assert_eq!(rejected["decision"], "reject");
    assert_eq!(rejected["binding_audit"][0]["simulated"], true);
    assert_eq!(
        call(
            &app,
            "POST",
            &approval_path,
            Some(&approver),
            origin,
            json!({"expected_version":2,"decision":"approve"})
        )
        .await
        .0,
        StatusCode::OK
    );
    // 已确认意图属于第一次审批；新审批不能改写或绕过其不可变请求。
    let immutable_claim = queue.claim().await.unwrap().expect("既有绑定的新审批任务");
    assert_eq!(immutable_claim.job_id, passed_job_id);
    assert_eq!(immutable_claim.version, 3);
    queue
        .process(
            &immutable_claim,
            &api_manger_downstream::simulation::DeterministicAdapter::new(
                api_manger_downstream::simulation::Scenario::SuccessWithId,
            ),
        )
        .await
        .unwrap();
    let (_, immutable) = call(
        &app,
        "GET",
        &approval_path,
        Some(&approver),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(immutable["task"]["status"], "review");
    assert_eq!(immutable["task"]["reason"], "immutable_binding_conflict");
    assert_eq!(immutable["binding_audit"][0]["state"], "confirmed");

    let recheck_path = format!("/api/v1/intake/jobs/{recheck_job_id}/approval");
    let (status, revoke_approved) = call(
        &app,
        "POST",
        &recheck_path,
        Some(&approver),
        origin,
        json!({"expected_version":0,"decision":"approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(revoke_approved["job_id"], recheck_job_id);
    assert_eq!(revoke_approved["version"], 1);
    assert_eq!(revoke_approved["task"]["status"], "queued");
    assert_eq!(revoke_approved["task"]["approval_version"], 1);
    sqlx::query("UPDATE downstream_simulation_targets SET allow_bind=false WHERE instance_id=$1 AND group_id='simulated-target-only'")
        .bind(instance_a).execute(&pool).await.unwrap();
    let revoked_claim = queue.claim().await.unwrap().expect("撤权后复核任务");
    assert_eq!(revoked_claim.job_id, recheck_job_id);
    assert_eq!(revoked_claim.version, 1);
    queue
        .process(
            &revoked_claim,
            &api_manger_downstream::simulation::DeterministicAdapter::new(
                api_manger_downstream::simulation::Scenario::SuccessWithId,
            ),
        )
        .await
        .unwrap();
    let (_, revoked) = call(
        &app,
        "GET",
        &recheck_path,
        Some(&approver),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(revoked["task"]["status"], "review");
    assert_eq!(revoked["task"]["reason"], "approval_or_authority_changed");
    assert_eq!(revoked["binding_audit"], json!([]));
    // 同一操作者、同一决定重放旧回执：目标撤权也不能产生第二个任务。
    let before_replay = fingerprint(&pool).await;
    for expected_version in [0, 1] {
        let (status, replayed) = call(
            &app,
            "POST",
            &recheck_path,
            Some(&approver),
            origin,
            json!({"expected_version":expected_version,"decision":"approve"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(replayed, revoked);
        assert_eq!(fingerprint(&pool).await, before_replay);
        assert!(queue.claim().await.unwrap().is_none());
    }
    sqlx::query("UPDATE downstream_simulation_targets SET allow_bind=true WHERE instance_id=$1 AND group_id='simulated-target-only'")
        .bind(instance_a).execute(&pool).await.unwrap();
    let price_path = format!("/api/v1/intake/jobs/{price_job_id}/approval");
    let (status, price_approved) = call(
        &app,
        "POST",
        &price_path,
        Some(&approver),
        origin,
        json!({"expected_version":0,"decision":"approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(price_approved["job_id"], price_job_id);
    assert_eq!(price_approved["version"], 1);
    assert_eq!(price_approved["task"]["status"], "queued");
    assert_eq!(price_approved["task"]["approval_version"], 1);
    let downstream_before: Value = sqlx::query_scalar(
        "SELECT jsonb_build_array((SELECT count(*) FROM downstream_binding_intents),(SELECT count(*) FROM downstream_binding_audit))",
    ).fetch_one(&pool).await.unwrap();
    catalog
        .add_quote(
            &price_line,
            2,
            QuoteInput {
                nominal_multiplier: Some("0.21".parse().unwrap()),
                already_effective: true,
                currency: Some("CNY".into()),
                billing_unit: Some("token_reference".into()),
                checked_at: Some(chrono::Utc::now()),
                valid_until: Some(chrono::Utc::now() + chrono::Duration::days(1)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let changed_claim = queue.claim().await.unwrap().expect("报价变更后复核任务");
    assert_eq!(changed_claim.job_id, price_job_id);
    assert_eq!(changed_claim.version, 1);
    queue
        .process(
            &changed_claim,
            &api_manger_downstream::simulation::DeterministicAdapter::new(
                api_manger_downstream::simulation::Scenario::SuccessWithId,
            ),
        )
        .await
        .unwrap();
    let (_, changed) = call(&app, "GET", &price_path, Some(&approver), None, Value::Null).await;
    assert_eq!(changed["task"]["status"], "review");
    assert_eq!(changed["task"]["reason"], "approval_or_authority_changed");
    assert_eq!(changed["binding_audit"], json!([]));
    assert_eq!(changed["job_id"], price_job_id);
    assert_eq!(changed["version"], 1);
    let downstream_after: Value = sqlx::query_scalar(
        "SELECT jsonb_build_array((SELECT count(*) FROM downstream_binding_intents),(SELECT count(*) FROM downstream_binding_audit))",
    ).fetch_one(&pool).await.unwrap();
    assert_eq!(downstream_before, downstream_after);
    let review_jobs_untouched: bool = sqlx::query_scalar(
        "SELECT count(*)=2 AND bool_and(status='passed_pending_confirmation') FROM intake_jobs WHERE id IN ($1,$2)",
    ).bind(&recheck_job_id).bind(&price_job_id).fetch_one(&pool).await.unwrap();
    assert!(review_jobs_untouched);
    let no_review_intents: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS(SELECT 1 FROM downstream_binding_intents WHERE approval_ref IN ($1,$2))",
    )
    .bind(&recheck_job_id)
    .bind(&price_job_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(no_review_intents);
    assert!(queue.claim().await.unwrap().is_none());
    let untouched: bool = sqlx::query_scalar("SELECT (SELECT status='failed' FROM intake_jobs WHERE id=$1) AND (SELECT status='queued' FROM intake_jobs WHERE id=$2) AND NOT EXISTS(SELECT 1 FROM intake_approval_versions WHERE job_id IN ($1,$2))")
        .bind(&failed_job_id).bind(manual_sentinel).fetch_one(&pool).await.unwrap();
    assert!(
        untouched,
        "同组失败模型与手动哨兵不能进入审批或受到兄弟模型绑定影响"
    );
    for (id, rule) in [("scoped-a", &a), ("scoped-b", &b)] {
        sqlx::query("INSERT INTO intake_jobs(id,dedupe_key,source,rule_id,rule_version,site_id,line_id,status,payload) SELECT $1,$1,'rule',$2,2,site_id,line_id,'queued',payload || jsonb_build_object('id',$1::text,'source','rule','rule_id',$2::text,'rule_version',2) FROM intake_jobs WHERE id=$3")
            .bind(id).bind(rule).bind(&passed_job_id).execute(&pool).await.unwrap();
    }
    // 分页使用两个仍在排队的作用域夹具；已完成试测任务不属于本页筛选条件。
    let (_, jobs) = call(
        &app,
        "GET",
        "/api/v1/intake/jobs?source=rule&status=queued&limit=1",
        Some(&reader),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(jobs["total"], 1);
    assert_eq!(jobs["items"][0]["id"], "scoped-a");
    assert_eq!(
        call(
            &app,
            "GET",
            "/api/v1/intake/jobs/scoped-b",
            Some(&reader),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (_, hidden) = call(
        &app,
        "GET",
        &format!("/api/v1/intake/jobs?rule_id={b}"),
        Some(&reader),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(hidden["total"], 0);
    assert_eq!(hidden["items"], json!([]));
    // 来源导入和回执采用安装级权限，成功与失败回执保留最近成功。
    let import = json!({"operation_id":"secure_import","captured_at":"2026-12-01T00:00:00Z","status":"success","items":[{"stable_id":"one","detail_url":"https://feed.example.test/one","record":{"kind":"administrator","name":"虚构来源","website_url":"https://secure-import.example.test","facts":{}}}]});
    let import_path = "/api/v1/discovery/sources/secure_source/imports";
    let before = fingerprint(&pool).await;
    assert_eq!(
        call(
            &app,
            "POST",
            import_path,
            Some(&reader),
            origin,
            import.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(before, fingerprint(&pool).await);
    let (status, receipt) = call(
        &app,
        "POST",
        import_path,
        Some(&admin_cookie),
        origin,
        import.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt["status"], "success");
    assert_eq!(
        call(
            &app,
            "POST",
            import_path,
            Some(&admin_cookie),
            origin,
            import
        )
        .await
        .1["snapshots"],
        receipt["snapshots"]
    );
    assert_eq!(call(&app,"POST",import_path,Some(&admin_cookie),origin,json!({"operation_id":"denied_source","captured_at":"2026-12-01T00:00:00Z","status":"forbidden","items":[]})).await.0,StatusCode::OK);
    let (_, receipts) = call(
        &app,
        "GET",
        "/api/v1/discovery/sources/secure_source/receipts",
        Some(&reader),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(receipts["latest"]["status"], "forbidden");
    assert_eq!(receipts["last_success"]["operation_id"], "secure_import");
    // 撤权后，已经构造的服务对象也必须在业务事务中重新核验。
    let token = config_a.split_once('=').unwrap().1;
    let identity = RequestIdentity::from_cookie(token).unwrap();
    let secured = Intake::authorized(pool.clone(), identity.clone());
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND permission='configure'")
        .bind(actors[0])
        .execute(&pool)
        .await
        .unwrap();
    let before = fingerprint(&pool).await;
    let update = UpdateRule {
        expected_version: 2,
        rule: serde_json::from_value::<RuleSpec>(spec("upstream-a")).unwrap(),
    };
    assert!(matches!(
        secured.update(&a, update).await,
        Err(api_manger_intake::Error::Forbidden)
    ));
    assert_eq!(
        call(
            &app,
            "POST",
            &format!("{path_a}/enqueue"),
            Some(&config_a),
            origin,
            json!({"expected_version":2})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(before, fingerprint(&pool).await);
    // 已持锁的写事务阻塞撤权，撤权成功提交后的下一次命令拒绝。
    grant(&pool, actors[0], instance_a, "configure").await;
    let mut tx = pool.begin().await.unwrap();
    identity
        .instance(
            &mut tx,
            instance_a,
            api_manger_access::Permission::Configure,
        )
        .await
        .unwrap();
    let mut revocation = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL lock_timeout='100ms'")
        .execute(&mut *revocation)
        .await
        .unwrap();
    assert!(sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='configure'").bind(actors[0]).bind(instance_a).execute(&mut *revocation).await.is_err());
    revocation.rollback().await.unwrap();
    tx.rollback().await.unwrap();
    sqlx::query("UPDATE access_instances SET enabled=false WHERE id=$1")
        .bind(instance_a)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        call(&app, "GET", &path_a, Some(&reader), None, Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE access_instances SET enabled=true WHERE id=$1")
        .bind(instance_a)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE access_users SET role='reader' WHERE id=$1")
        .bind(actors[0])
        .execute(&pool)
        .await
        .unwrap();
    let before = fingerprint(&pool).await;
    assert_eq!(
        call(
            &app,
            "POST",
            &format!("{path_a}/preview"),
            Some(&config_a),
            origin,
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(before, fingerprint(&pool).await);
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/v1/auth/logout",
            Some(&config_a),
            origin,
            Value::Null
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&app, "GET", &path_a, Some(&config_a), None, Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    // 专门会话查询/自动 GET 不续命；已授权写入刷新闲置时钟但不重置绝对期限。
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '29 minutes' WHERE actor_id=$1").bind(admin).execute(&pool).await.unwrap();
    let created: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT created_at FROM access_sessions WHERE actor_id=$1")
            .bind(admin)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        call(
            &app,
            "GET",
            "/api/v1/auth/session",
            Some(&admin_cookie),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    let old:bool=sqlx::query_scalar("SELECT last_seen_at<clock_timestamp()-interval '28 minutes' FROM access_sessions WHERE actor_id=$1").bind(admin).fetch_one(&pool).await.unwrap();
    assert!(old);
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/v1/catalog/sites",
            Some(&admin_cookie),
            origin,
            json!({"name":"续期写入","entry_url":"https://activity.example.test"})
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let refreshed:bool=sqlx::query_scalar("SELECT last_seen_at>clock_timestamp()-interval '1 minute' AND created_at=$2 FROM access_sessions WHERE actor_id=$1").bind(admin).bind(created).fetch_one(&pool).await.unwrap();
    assert!(refreshed);
    for column in ["last_seen_at", "created_at"] {
        let interval = if column == "last_seen_at" {
            "31 minutes"
        } else {
            "13 hours"
        };
        sqlx::query(&format!("UPDATE access_sessions SET {column}=clock_timestamp()-interval '{interval}' WHERE actor_id=$1")).bind(admin).execute(&pool).await.unwrap();
        let before = fingerprint(&pool).await;
        assert_eq!(
            call(
                &app,
                "POST",
                &format!("/api/v1/catalog/sites/{site_id}/collect"),
                Some(&admin_cookie),
                origin,
                Value::Null
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(before, fingerprint(&pool).await);
        sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp(),created_at=$2 WHERE actor_id=$1").bind(admin).bind(created).execute(&pool).await.unwrap();
    }
    let incomplete:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE resource_ref IS NULL OR resource_version IS NULL OR result_code IS NULL").fetch_one(&pool).await.unwrap();
    assert_eq!(incomplete, 0);
    let version_audited:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM access_business_audit WHERE operation='rule_update' AND resource_ref=$1 AND resource_version=2 AND result_code='committed')").bind(&a).fetch_one(&pool).await.unwrap();
    assert!(version_audited);
    let audit_count: i64 = sqlx::query_scalar("SELECT count(*) FROM access_business_audit")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(audit_count > 0);
    let audit: Value =
        sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(a)) FROM access_business_audit a")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!audit.to_string().contains("synthetic-ci-passphrase-only"));
    assert!(!audit.to_string().contains(token));
}
