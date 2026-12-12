#![cfg(feature = "postgres-integration")]
//! CI 内的正式 Cookie 路由，无网络监听、Bearer 后门或浏览器。
use api_manger_access::{Access, Secret, authorization::RequestIdentity, postgres::PostgresStore};
use api_manger_catalog::{Catalog, CreateSite, Snapshot, taxonomy::*};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    origin: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", "Bearer never-a-session")
        .header("x-role", "administrator");
    if method == "POST" && path.ends_with("/taxonomy/analyses") {
        req = req.header("idempotency-key", "taxonomy-fixture-request");
    }
    if let Some(c) = cookie {
        req = req.header("cookie", c);
    }
    if let Some(o) = origin {
        req = req.header("origin", o);
    }
    let r = app
        .clone()
        .oneshot(
            req.body(Body::from(body.map(|v| v.to_string()).unwrap_or_default()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = r.status();
    let bytes = to_bytes(r.into_body(), 500_000).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
async fn call_with_key(
    app: &Router,
    path: &str,
    cookie: &str,
    origin: &str,
    body: Value,
    key: &str,
) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("content-type", "application/json")
                .header("origin", origin)
                .header("cookie", cookie)
                .header("idempotency-key", key)
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 500_000).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
async fn login(app: &Router, name: &str) -> String {
    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("content-type", "application/json")
                .header("origin", "https://localhost")
                .body(Body::from(
                    json!({"login":name,"password":"taxonomy-fixture-passphrase"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    r.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}
fn configuration(name: &str) -> Value {
    json!({"name":name,"description":"分类说明","match_prompt":"参考 {{group_name}}","exclude_prompt":"排除缺证据","positive_examples":["存在明确模型"],"negative_examples":["名称相似"],"active":true})
}
async fn counts(pool: &PgPool) -> Value {
    sqlx::query_scalar("SELECT jsonb_build_array((SELECT count(*) FROM catalog_analyses),(SELECT count(*) FROM catalog_suggestions),(SELECT count(*) FROM catalog_taxonomy_history),(SELECT count(*) FROM access_business_audit),(SELECT count(*) FROM intake_jobs))").fetch_one(pool).await.unwrap()
}
#[tokio::test]
async fn formal_taxonomy_cookie_policy_evidence_and_personal_favorites() {
    let root = api_manger_runtime::DatabaseConfig::from_env()
        .expect("CI 专用 PostgreSQL")
        .pool();
    let schema = format!(
        "taxonomy_http_{}",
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
    let test_pool = pool.clone();
    let result = tokio::spawn(async move {
        tokio::time::timeout(std::time::Duration::from_secs(40), exercise(test_pool))
            .await
            .unwrap()
    })
    .await;
    pool.close().await;
    assert!(
        schema.starts_with("taxonomy_http_") && schema[14..].chars().all(|c| c.is_ascii_digit())
    );
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await
        .unwrap();
    root.close().await;
    result.unwrap();
}
async fn exercise(pool: PgPool) {
    sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
    let access = Access::new(PostgresStore::new(pool.clone()));
    let admin_id = access
        .initialize(
            "taxonomy_admin",
            Secret::new("taxonomy-fixture-passphrase".into()),
        )
        .await
        .unwrap();
    for (name, role) in [
        ("reader_one", "reader"),
        ("reader_two", "reader"),
        ("configurator", "configurator"),
    ] {
        sqlx::query("INSERT INTO access_users(login,password_hash,role) SELECT $1,password_hash,$2 FROM access_users WHERE id=$3").bind(name).bind(role).bind(admin_id).execute(&pool).await.unwrap();
    }
    let app = api_server::router_with_auth(
        pool.clone(),
        api_server::auth::AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap(),
    );
    let admin = login(&app, "taxonomy_admin").await;
    let one = login(&app, "reader_one").await;
    let two = login(&app, "reader_two").await;
    let configurator = login(&app, "configurator").await;
    let origin = Some("https://localhost");
    let root = "/api/v1/catalog/taxonomy";
    assert_eq!(
        call(&app, "GET", root, None, None, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, p) = call(&app, "GET", root, Some(&one), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(p["policy"]["rules"].as_array().unwrap().len(), 4);
    let create = json!({"expected_policy_version":1,"kind":"tag","key":"codex_plus","category_key":"codex","configuration":configuration("Codex Plus")});
    for who in [&one, &configurator] {
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/catalog/taxonomy/rules",
                Some(who),
                origin,
                Some(create.clone())
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    for o in [
        None,
        Some("https://localhost.evil"),
        Some("https://localhost/"),
    ] {
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/catalog/taxonomy/rules",
                Some(&admin),
                o,
                Some(create.clone())
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    let before = counts(&pool).await;
    for field in [
        "actor",
        "source",
        "role",
        "permission",
        "scope",
        "occurred_at",
    ] {
        let mut bad = create.clone();
        bad[field] = json!("administrator");
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/catalog/taxonomy/rules",
                Some(&admin),
                origin,
                Some(bad)
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(counts(&pool).await, before);
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/v1/catalog/taxonomy/rules",
            Some(&admin),
            origin,
            Some(create)
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let (_, p) = call(&app, "GET", root, Some(&one), None, None).await;
    assert_eq!(p["policy"]["version"], 2);
    // 老入口只能复用同一校验和事务审计，未知变量和保留键不得绕过。
    for key in ["source", "tag_key"] {
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/v1/catalog/tags",
                Some(&admin),
                origin,
                Some(json!({"key":key,"name":"bad","category_key":"codex"}))
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(call(&app,"POST","/api/v1/catalog/tags",Some(&admin),origin,Some(json!({"key":"bad_var","name":"bad","category_key":"codex","match_prompt":"{{unknown}}"}))).await.0,StatusCode::UNPROCESSABLE_ENTITY);
    let change = json!({"expected_version":1,"configuration":configuration("Codex Plus 修改")});
    let path = "/api/v1/catalog/taxonomy/rules/tag/codex_plus";
    let (a, b) = tokio::join!(
        call(
            &app,
            "PUT",
            path,
            Some(&admin),
            origin,
            Some(change.clone())
        ),
        call(&app, "PUT", path, Some(&admin), origin, Some(change))
    );
    assert!([a.0, b.0].contains(&StatusCode::NO_CONTENT));
    assert!([a.0, b.0].contains(&StatusCode::CONFLICT));
    let (_, history) = call(
        &app,
        "GET",
        "/api/v1/catalog/taxonomy/history",
        Some(&one),
        None,
        None,
    )
    .await;
    assert_eq!(history["limit"], 100);
    assert_eq!(history["items"][1]["actor"], format!("user:{admin_id}"));
    assert_eq!(
        history["items"][1]["source"],
        "installation:cookie:taxonomy.v1"
    );
    assert!(
        sqlx::query("UPDATE catalog_taxonomy_history SET actor='forged'")
            .execute(&pool)
            .await
            .is_err()
    );
    let safe_audit: Value =
        sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(a)) FROM access_business_audit a")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!safe_audit.to_string().contains("分类说明"));
    assert!(!safe_audit.to_string().contains("passphrase"));
    assert!(
        safe_audit
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["actor_id"] == admin_id && v["instance_id"].is_null())
    );

    let catalog = Catalog::new(pool.clone());
    let site = catalog
        .create_site(CreateSite {
            name: "相同站点名".into(),
            entry_url: "https://taxonomy-one.invalid".into(),
        })
        .await
        .unwrap();
    let other = catalog
        .create_site(CreateSite {
            name: "相同站点名".into(),
            entry_url: "https://taxonomy-two.invalid".into(),
        })
        .await
        .unwrap();
    let group = catalog
        .insert_group(&site.id, "same", "同名分组", "Codex", true)
        .await
        .unwrap();
    let other_group = catalog
        .insert_group(&other.id, "same", "同名分组", "Claude", true)
        .await
        .unwrap();
    let neighbor = catalog
        .insert_group(&site.id, "neighbor", "邻接分组", "仅邻组", true)
        .await
        .unwrap();
    catalog
        .insert_line(&neighbor, "neighbor-model", "Neighbor model", true)
        .await
        .unwrap();
    let line = catalog
        .insert_line(&group, "codex", "Codex", true)
        .await
        .unwrap();
    let raw_secret = "do-not-expose-snapshot-credential";
    catalog.record_snapshot(Snapshot {source:"fixture".into(),stable_id:"snapshot".into(),revision_key:"1".into(),name:site.name.clone(),entry_url:site.entry_url.clone(),source_url:"https://source.invalid".into(),captured_at:chrono::Utc::now(),ambiguous:false,
        payload:json!({"token":raw_secret,"tools":[{"command":"delete"}],"category":{"state":"reported","value":"Codex"},"declared_models":{"state":"reported","value":[{"name":"Codex","secret":raw_secret}]}})}).await.unwrap();
    for n in 0..260 {
        catalog.record_snapshot(Snapshot{source:"taxonomy_bulk".into(),stable_id:format!("bulk_{n}"),revision_key:"v1".into(),name:site.name.clone(),entry_url:site.entry_url.clone(),source_url:"https://source.invalid/bulk".into(),captured_at:chrono::Utc::now()+chrono::Duration::microseconds(n),ambiguous:false,payload:json!({"website_url":{"state":"reported","value":site.entry_url,"source_url":"https://source.invalid/bulk"},"declared_models":{"state":"reported","value":[{"name":"Codex"}]}})}).await.unwrap();
    }
    let preview_path = format!("/api/v1/catalog/groups/{group}/taxonomy/preview");
    let analyses_path = format!("/api/v1/catalog/groups/{group}/taxonomy/analyses");
    let before = counts(&pool).await;
    let (status, v) = call(&app, "GET", &preview_path, Some(&one), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(counts(&pool).await, before);
    assert!(!v.to_string().contains(raw_secret));
    assert!(!v.to_string().contains("tools"));
    assert!(
        v["preview"]["data"]["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "supplier_claim")
    );
    assert!(
        v["preview"]["data"]["evidence"].as_array().unwrap().len() <= 128,
        "长期积累的来源历史必须通过最新有界证据投影"
    );
    let (_, neighbor_preview) = call(
        &app,
        "GET",
        &format!("/api/v1/catalog/groups/{neighbor}/taxonomy/preview"),
        Some(&one),
        None,
        None,
    )
    .await;
    assert!(
        !neighbor_preview["preview"]["data"]["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "supplier_claim"),
        "邻组来源不能充当当前组分析证据"
    );
    let (_, history_page) = call(
        &app,
        "GET",
        &format!(
            "/api/v1/catalog/sites/{}/sources?source_id=taxonomy_bulk&limit=10",
            site.id
        ),
        Some(&one),
        None,
        None,
    )
    .await;
    assert_eq!(history_page["total"], 260);
    assert_eq!(history_page["items"].as_array().unwrap().len(), 10);
    let preview: Preview = serde_json::from_value(v["preview"].clone()).unwrap();
    let input = json!({"expected_group_version":preview.data.group_version,"expected_policy_version":preview.data.policy.version});
    assert_eq!(
        call(
            &app,
            "POST",
            &analyses_path,
            Some(&one),
            origin,
            Some(input.clone())
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, result) = call(
        &app,
        "POST",
        &analyses_path,
        Some(&admin),
        origin,
        Some(input.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["outcome"], "recorded");
    assert!(
        result["response"]["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["verdict"] == "insufficient")
    );
    let recorded = counts(&pool).await;
    assert_eq!(
        call(
            &app,
            "POST",
            &analyses_path,
            Some(&admin),
            origin,
            Some(input.clone())
        )
        .await
        .1["outcome"],
        "already_recorded"
    );
    assert_eq!(counts(&pool).await, recorded);
    // 同请求键重放原回执；过期后新的有权请求使用新键，保留旧分析并追加新建议/审计。
    let first_request = result["request_id"]
        .as_str()
        .unwrap_or(&format!("context_{}", preview.context_digest))
        .to_owned();
    sqlx::query("UPDATE catalog_analyses SET expires_at=clock_timestamp()-interval '1 second' WHERE request_id=$1").bind(&first_request).execute(&pool).await.unwrap();
    let before_new = counts(&pool).await;
    let (new_status, new_result) = call_with_key(
        &app,
        &analyses_path,
        &admin,
        "https://localhost",
        input.clone(),
        "fresh-analysis-001",
    )
    .await;
    assert_eq!(new_status, StatusCode::OK);
    assert_eq!(new_result["outcome"], "recorded");
    assert_eq!(new_result["request_id"], "fresh-analysis-001");
    assert_ne!(counts(&pool).await, before_new);
    let after_new = counts(&pool).await;
    let (replay_status, replay) = call_with_key(
        &app,
        &analyses_path,
        &admin,
        "https://localhost",
        input.clone(),
        "fresh-analysis-001",
    )
    .await;
    assert_eq!(replay_status, StatusCode::OK);
    assert_eq!(replay["outcome"], "already_recorded");
    assert_eq!(counts(&pool).await, after_new);
    assert_eq!(
        call_with_key(
            &app,
            &analyses_path,
            &admin,
            "https://localhost",
            input.clone(),
            "fresh-analysis-002"
        )
        .await
        .1["outcome"],
        "recorded"
    );
    let mut forged = input.clone();
    forged["response"] = result["response"].clone();
    assert_eq!(
        call(
            &app,
            "POST",
            &analyses_path,
            Some(&admin),
            origin,
            Some(forged)
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (_, history) = call(&app, "GET", &analyses_path, Some(&one), None, None).await;
    assert_eq!(history["limit"], 50);
    assert!(!history.to_string().contains(raw_secret));
    assert!(history["items"][0].get("context").is_none());
    let (_, foreign) = call(
        &app,
        "GET",
        &format!("/api/v1/catalog/groups/{other_group}/taxonomy/analyses"),
        Some(&one),
        None,
        None,
    )
    .await;
    assert_eq!(foreign["items"], json!([]));
    let secured = Catalog::authorized(
        pool.clone(),
        RequestIdentity::from_cookie(admin.split_once('=').unwrap().1).unwrap(),
    );
    let mut cross = DeterministicProvider.analyze(&preview).await.unwrap();
    cross.site_id = other.id.clone();
    assert!(
        secured
            .record_taxonomy_analysis(&preview, &cross)
            .await
            .is_err()
    );
    let mut cross = DeterministicProvider.analyze(&preview).await.unwrap();
    cross.decisions[0].evidence_keys = vec![format!("group:{other_group}:name")];
    assert!(
        secured
            .record_taxonomy_analysis(&preview, &cross)
            .await
            .is_err()
    );
    let mut expired = preview.clone();
    expired.expires_at = chrono::Utc::now() - chrono::Duration::seconds(1);
    assert_eq!(
        secured
            .record_taxonomy_analysis(
                &expired,
                &DeterministicProvider.analyze(&expired).await.unwrap()
            )
            .await,
        Err(TaxonomyError::Stale)
    );
    let (_, detail) = call(
        &app,
        "GET",
        &format!("/api/v1/catalog/sites/{}", site.id),
        Some(&one),
        None,
        None,
    )
    .await;
    assert!(!detail.to_string().contains(raw_secret));
    assert!(!detail.to_string().contains("delete"));
    assert_eq!(
        detail["groups"][0]["lines"][0]["quote"]["effective_multiplier"],
        Value::Null
    );
    assert_eq!(
        call(
            &app,
            "PUT",
            &format!("/api/v1/catalog/groups/{group}/classification"),
            Some(&admin),
            origin,
            Some(json!({"expected_version":1,"category_key":"codex","tag_keys":["codex_plus"]}))
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &analyses_path,
            Some(&admin),
            origin,
            Some(input)
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let (status, v) = call(&app, "GET", &preview_path, Some(&one), None, None).await;
    assert_eq!(status, StatusCode::OK);
    // 新版本属于新分析；复用旧操作键必须冲突，不能覆盖旧上下文的回执。
    let updated_input = json!({"expected_group_version":2,"expected_policy_version":v["preview"]["data"]["policy"]["version"]});
    let before_changed_key = counts(&pool).await;
    assert_eq!(
        call(
            &app,
            "POST",
            &analyses_path,
            Some(&admin),
            origin,
            Some(updated_input.clone())
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(counts(&pool).await, before_changed_key);
    let (status, updated_analysis) = call_with_key(
        &app,
        &analyses_path,
        &admin,
        "https://localhost",
        updated_input,
        "classification-version-two",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated_analysis["request_id"], "classification-version-two");
    assert_eq!(updated_analysis["outcome"], "recorded");
    let (_, detail) = call(
        &app,
        "GET",
        &format!("/api/v1/catalog/sites/{}", site.id),
        Some(&one),
        None,
        None,
    )
    .await;
    assert_eq!(
        detail["groups"][0]["confirmed_tag_keys"],
        json!(["codex_plus"])
    );
    let mut disabled = configuration("Codex Plus 修改");
    disabled["active"] = false.into();
    assert_eq!(
        call(
            &app,
            "PUT",
            path,
            Some(&admin),
            origin,
            Some(json!({"expected_version":2,"configuration":disabled}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let mut conn = pool.acquire().await.unwrap();
    let candidate = Catalog::intake_candidate_on(&mut conn, &line)
        .await
        .unwrap()
        .unwrap();
    drop(conn);
    assert!(candidate.confirmed_tags.is_empty());
    assert!(candidate.suggested_tags.is_empty());
    let (_, detail) = call(
        &app,
        "GET",
        &format!("/api/v1/catalog/sites/{}", site.id),
        Some(&one),
        None,
        None,
    )
    .await;
    assert_eq!(
        detail["groups"][0]["confirmed_tag_keys"],
        json!(["codex_plus"])
    );

    // 两个读者独立操作收藏，不改变站点/分组/试测，反复增删幂等。
    let favorite = format!("/api/v1/catalog/sites/{}/favorite", site.id);
    let state_before: Value =
        sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM catalog_sites s")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        call(&app, "PUT", &favorite, Some(&one), None, None).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            "PUT",
            &favorite,
            Some(&one),
            origin,
            Some(json!({"actor_id":admin_id}))
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    for _ in 0..2 {
        assert_eq!(
            call(&app, "PUT", &favorite, Some(&one), origin, None)
                .await
                .0,
            StatusCode::NO_CONTENT
        );
    }
    let taxonomy_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE operation='taxonomy_write' AND resource_ref='installation:taxonomy' AND result_code='committed' AND resource_version>0").fetch_one(&pool).await.unwrap();
    let favorite_add_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE operation='favorite_add' AND resource_ref=$1 AND result_code='committed'").bind(&site.id).fetch_one(&pool).await.unwrap();
    let favorite_remove_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE operation='favorite_remove' AND resource_ref=$1 AND result_code='committed'").bind(&site.id).fetch_one(&pool).await.unwrap();
    assert!(taxonomy_audit > 0);
    assert_eq!(favorite_add_audit, 1);
    assert_eq!(favorite_remove_audit, 0);
    assert_eq!(
        call(
            &app,
            "GET",
            "/api/v1/catalog/favorites",
            Some(&one),
            None,
            None
        )
        .await
        .1["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        call(
            &app,
            "GET",
            "/api/v1/catalog/favorites",
            Some(&two),
            None,
            None
        )
        .await
        .1["items"],
        json!([])
    );
    assert_eq!(
        call(
            &app,
            "GET",
            "/api/v1/catalog/favorites?actor_id=1",
            Some(&two),
            None,
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&app, "DELETE", &favorite, Some(&two), origin, None)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let favorite_remove_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE operation='favorite_remove' AND resource_ref=$1 AND result_code='committed'").bind(&site.id).fetch_one(&pool).await.unwrap();
    assert_eq!(favorite_remove_audit, 0);
    assert_eq!(
        call(
            &app,
            "GET",
            "/api/v1/catalog/favorites",
            Some(&one),
            None,
            None
        )
        .await
        .1["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    for _ in 0..2 {
        assert_eq!(
            call(&app, "DELETE", &favorite, Some(&one), origin, None)
                .await
                .0,
            StatusCode::NO_CONTENT
        );
    }
    let favorite_remove_audit:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE operation='favorite_remove' AND resource_ref=$1 AND result_code='committed'").bind(&site.id).fetch_one(&pool).await.unwrap();
    assert_eq!(favorite_remove_audit, 1);
    let state_after: Value =
        sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM catalog_sites s")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state_before, state_after);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM intake_jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    // 已创建的库对象不能绕过随后发生的降权，配置和审计一起回滚。
    sqlx::query("UPDATE access_users SET role='reader' WHERE id=$1")
        .bind(admin_id)
        .execute(&pool)
        .await
        .unwrap();
    let before = counts(&pool).await;
    assert_eq!(
        secured
            .update_taxonomy_template(
                4,
                "{{tag_name}}",
                Audit {
                    actor: "fake".into(),
                    source: "fake".into()
                }
            )
            .await,
        Err(TaxonomyError::Forbidden)
    );
    assert_eq!(counts(&pool).await, before);
    sqlx::query("UPDATE access_users SET role='administrator' WHERE id=$1")
        .bind(admin_id)
        .execute(&pool)
        .await
        .unwrap();
    provider_regressions(&pool, &app, &admin, &one, admin_id).await;
}

const INSTALLED_MODEL_KEY: &str = "codex-real-id";

// 后端在进程内返回真实结构，不代表模型或网络已执行。
#[derive(Default)]
struct InstalledTestBackend {
    calls: std::sync::atomic::AtomicUsize,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    wait: std::sync::atomic::AtomicBool,
    fail: std::sync::atomic::AtomicBool,
}
impl api_manger_catalog::taxonomy::provider::InferenceBackend for InstalledTestBackend {
    fn infer(
        &self,
        request: Vec<u8>,
        _: usize,
    ) -> api_manger_catalog::taxonomy::provider::BackendFuture<'_> {
        Box::pin(async move {
            let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let waiting = self.wait.load(std::sync::atomic::Ordering::SeqCst);
            if waiting {
                self.entered.notify_one();
                self.release.notified().await;
            }
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(api_manger_catalog::taxonomy::provider::BackendFailure);
            }
            let r: Value = serde_json::from_slice(&request).unwrap();
            let model_evidence = r["data"]["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["value"]["kind"] == "model" && e["value"]["key"] == INSTALLED_MODEL_KEY)
                .and_then(|e| e["key"].as_str())
                .expect("推理请求必须包含目录模型的公开证据");
            // 并发重放需收到不同建议，普通成功调用固定返回匹配。
            let codex_matches = !waiting || n.is_multiple_of(2);
            let decisions = r["instructions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| {
                    let (verdict, reason, confidence, evidence) = match i["key"].as_str().unwrap() {
                        "codex" | "codex_plus" if codex_matches =>
                            ("match", "supported", 90, vec![model_evidence]),
                        "codex" | "codex_plus" | "claude" =>
                            ("no_match", "excluded", 90, vec![model_evidence]),
                        _ => ("insufficient", "missing", 0, vec![]),
                    };
                    json!({"kind":i["kind"],"key":i["key"],"rule_version":i["rule_version"],"verdict":verdict,"confidence":confidence,"reason_code":reason,"evidence_keys":evidence})
                })
                .collect::<Vec<_>>();
            Ok(serde_json::to_vec(&json!({"schema":r["schema"],"context_digest":r["context_digest"],"group_version":r["group_version"],"policy_version":r["policy_version"],"decisions":decisions})).unwrap())
        })
    }
}

#[tokio::test]
async fn installed_backend_matches_public_model_after_failed_attempt() {
    use api_manger_catalog::taxonomy::provider::{InferenceBackend, RESPONSE_LIMIT};
    use std::sync::atomic::Ordering;

    let backend = InstalledTestBackend::default();
    let packet = serde_json::to_vec(&json!({
        "instructions": [{"kind": "category", "key": "codex", "rule_version": 1}],
        "data": {"evidence": [
            {"key": "e0", "value": {"kind": "group_name", "text": "公开分组"}},
            {"key": "e1", "value": {"kind": "model", "key": INSTALLED_MODEL_KEY, "name": "Codex"}}
        ]}
    }))
    .unwrap();
    backend.fail.store(true, Ordering::SeqCst);
    assert!(backend.infer(packet.clone(), RESPONSE_LIMIT).await.is_err());
    backend.fail.store(false, Ordering::SeqCst);
    let response = backend.infer(packet, RESPONSE_LIMIT).await.unwrap();
    let response: Value = serde_json::from_slice(&response).unwrap();
    assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
    assert_eq!(response["decisions"][0]["verdict"], "match");
    assert_eq!(response["decisions"][0]["evidence_keys"], json!(["e1"]));
}

async fn provider_regressions(
    pool: &PgPool,
    app: &Router,
    admin: &str,
    reader: &str,
    admin_id: i64,
) {
    use std::sync::{Arc, atomic::Ordering};
    let backend = Arc::new(InstalledTestBackend::default());
    let installed = api_server::install_taxonomy_inference(
        app.clone(),
        api_manger_catalog::taxonomy::provider::StructuredAdapter::install(
            "installed_contract_model_v1",
            backend.clone(),
        )
        .unwrap(),
    );
    let c = Catalog::new(pool.clone());
    let site = c
        .create_site(CreateSite {
            name: "推理测试".into(),
            entry_url: "https://provider-regression.invalid".into(),
        })
        .await
        .unwrap();
    let group = c
        .insert_group(&site.id, "public", "公开分组", "公开说明", true)
        .await
        .unwrap();
    let model = c
        .insert_line(&group, INSTALLED_MODEL_KEY, "Codex", true)
        .await
        .unwrap();
    c.classify(
        &group,
        1,
        api_manger_catalog::Classification {
            category_key: Some("claude".into()),
            tag_keys: vec![],
        },
    )
    .await
    .unwrap();
    let p = c.preview_taxonomy(&group).await.unwrap();
    let body = json!({"expected_group_version":p.data.group_version,"expected_policy_version":p.data.policy.version});
    let path = format!("/api/v1/catalog/groups/{group}/taxonomy/analyses");
    assert_eq!(
        call_with_key(
            &installed,
            &path,
            reader,
            "https://localhost",
            body.clone(),
            "reader-key"
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call_with_key(
            &installed,
            &path,
            admin,
            "https://localhost",
            body.clone(),
            "invalid key"
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    // 路由中间件必须在 JSON/版本校验前保留安装级管理员门禁。
    let non_admin_clock_sql = "UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '2 minutes' WHERE actor_id=(SELECT id FROM access_users WHERE login='reader_one')";
    sqlx::query(non_admin_clock_sql)
        .execute(pool)
        .await
        .unwrap();
    for request_body in [
        json!({"unexpected":"bad-json-shape"}),
        json!({"expected_group_version":999,"expected_policy_version":999}),
    ] {
        let status = call_with_key(
            &installed,
            &path,
            reader,
            "https://localhost",
            request_body,
            "non-admin-invalid",
        )
        .await
        .0;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let reader_clock_unchanged:bool=sqlx::query_scalar("SELECT last_seen_at<clock_timestamp()-interval '1 minute' FROM access_sessions WHERE actor_id=(SELECT id FROM access_users WHERE login='reader_one')").fetch_one(pool).await.unwrap();
    assert!(reader_clock_unchanged);
    assert_eq!(backend.calls.load(Ordering::SeqCst), 0);
    let last_seen_sql = "UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '2 minutes' WHERE actor_id=$1";
    sqlx::query(last_seen_sql)
        .bind(admin_id)
        .execute(pool)
        .await
        .unwrap();
    let audit_before_failure: i64 =
        sqlx::query_scalar("SELECT count(*) FROM access_business_audit")
            .fetch_one(pool)
            .await
            .unwrap();
    let analyses_before_failure: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_analyses")
        .fetch_one(pool)
        .await
        .unwrap();
    backend.fail.store(true, Ordering::SeqCst);
    let (failed_status, _) = call_with_key(
        &installed,
        &path,
        admin,
        "https://localhost",
        body.clone(),
        "provider-failure-key",
    )
    .await;
    assert_eq!(failed_status, StatusCode::SERVICE_UNAVAILABLE);
    let unchanged:bool=sqlx::query_scalar("SELECT last_seen_at<clock_timestamp()-interval '1 minute' FROM access_sessions WHERE actor_id=$1").bind(admin_id).fetch_one(pool).await.unwrap();
    assert!(unchanged);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM access_business_audit")
            .fetch_one(pool)
            .await
            .unwrap(),
        audit_before_failure
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM catalog_analyses")
            .fetch_one(pool)
            .await
            .unwrap(),
        analyses_before_failure
    );
    backend.fail.store(false, Ordering::SeqCst);
    sqlx::query(last_seen_sql)
        .bind(admin_id)
        .execute(pool)
        .await
        .unwrap();
    let analyses_before_success: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_analyses")
        .fetch_one(pool)
        .await
        .unwrap();
    let audits_before_success: i64 =
        sqlx::query_scalar("SELECT count(*) FROM access_business_audit")
            .fetch_one(pool)
            .await
            .unwrap();
    let (status, first) = call_with_key(
        &installed,
        &path,
        admin,
        "https://localhost",
        body.clone(),
        "installed-key",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let refreshed:bool=sqlx::query_scalar("SELECT last_seen_at>clock_timestamp()-interval '1 minute' FROM access_sessions WHERE actor_id=$1").bind(admin_id).fetch_one(pool).await.unwrap();
    assert!(refreshed);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM catalog_analyses")
            .fetch_one(pool)
            .await
            .unwrap(),
        analyses_before_success + 1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM access_business_audit")
            .fetch_one(pool)
            .await
            .unwrap(),
        audits_before_success + 1
    );
    assert_eq!(first["provider"], "installed_contract_model_v1");
    assert_eq!(first["measured"], false);
    let model_evidence = json!([format!("model:{model}")]);
    assert!(
        first["response"]["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["kind"] == "category"
                && d["key"] == "codex"
                && d["verdict"] == "match"
                && d["evidence_keys"] == model_evidence)
    );
    sqlx::query(last_seen_sql)
        .bind(admin_id)
        .execute(pool)
        .await
        .unwrap();
    let replay_calls = backend.calls.load(Ordering::SeqCst);
    let (_, again) = call_with_key(
        &installed,
        &path,
        admin,
        "https://localhost",
        body.clone(),
        "installed-key",
    )
    .await;
    assert_eq!(again["response"], first["response"]);
    assert_eq!(again["receipt"], first["receipt"]);
    assert_eq!(backend.calls.load(Ordering::SeqCst), replay_calls);
    let replay_unchanged:bool=sqlx::query_scalar("SELECT last_seen_at<clock_timestamp()-interval '1 minute' FROM access_sessions WHERE actor_id=$1").bind(admin_id).fetch_one(pool).await.unwrap();
    assert!(replay_unchanged);
    // 改回默认路由，历史仍显示原提供者，不刷新到期或重算输出。
    let (_, default_replay) = call_with_key(
        app,
        &path,
        admin,
        "https://localhost",
        body.clone(),
        "installed-key",
    )
    .await;
    assert_eq!(default_replay["provider"], first["provider"]);
    assert_eq!(default_replay["response"], first["response"]);
    let (_, history) = call(&installed, "GET", &path, Some(reader), None, None).await;
    assert_eq!(history["items"][0]["provider"], first["provider"]);
    assert!(history["items"][0]["response"].get("_provider").is_none());
    sqlx::query(last_seen_sql)
        .bind(admin_id)
        .execute(pool)
        .await
        .unwrap();
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM access_business_audit")
        .fetch_one(pool)
        .await
        .unwrap();
    backend.wait.store(true, Ordering::SeqCst);
    let calls_before = backend.calls.load(Ordering::SeqCst);
    let task_app = installed.clone();
    let task_path = path.clone();
    let task_cookie = admin.to_owned();
    let task_body = body.clone();
    let pending_pair = tokio::spawn(async move {
        tokio::join!(
            call_with_key(
                &task_app,
                &task_path,
                &task_cookie,
                "https://localhost",
                task_body.clone(),
                "parallel-key"
            ),
            call_with_key(
                &task_app,
                &task_path,
                &task_cookie,
                "https://localhost",
                task_body,
                "parallel-key"
            )
        )
    });
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while backend.calls.load(Ordering::SeqCst) < calls_before + 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    backend.release.notify_waiters();
    let (a, b) = pending_pair.await.unwrap();
    backend.wait.store(false, Ordering::SeqCst);
    assert_eq!(a.0, StatusCode::OK);
    assert_eq!(b.0, StatusCode::OK);
    assert_eq!(a.1["response"], b.1["response"]);
    assert_eq!(a.1["receipt"], b.1["receipt"]);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM access_business_audit")
            .fetch_one(pool)
            .await
            .unwrap(),
        before + 1
    );
    let (_, detail) = call(
        &installed,
        "GET",
        &format!("/api/v1/catalog/sites/{}", site.id),
        Some(reader),
        None,
        None,
    )
    .await;
    assert_eq!(detail["groups"][0]["category_key"], "claude");
    assert_eq!(detail["groups"][0]["confirmed_tag_keys"], json!([]));
    let revocation_calls = backend.calls.load(Ordering::SeqCst);
    sqlx::query(last_seen_sql)
        .bind(admin_id)
        .execute(pool)
        .await
        .unwrap();
    backend.wait.store(true, Ordering::SeqCst);
    let a = installed.clone();
    let path2 = path.clone();
    let cookie = admin.to_owned();
    let input = body.clone();
    let pending = tokio::spawn(async move {
        call_with_key(
            &a,
            &path2,
            &cookie,
            "https://localhost",
            input,
            "revoked-key",
        )
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while backend.calls.load(Ordering::SeqCst) == revocation_calls {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    sqlx::query("UPDATE access_users SET role='reader' WHERE id=$1")
        .bind(admin_id)
        .execute(pool)
        .await
        .unwrap();
    backend.release.notify_one();
    assert_eq!(pending.await.unwrap().0, StatusCode::FORBIDDEN);
    let revoked_clock_unchanged:bool=sqlx::query_scalar("SELECT last_seen_at<clock_timestamp()-interval '1 minute' FROM access_sessions WHERE actor_id=$1").bind(admin_id).fetch_one(pool).await.unwrap();
    assert!(revoked_clock_unchanged);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM catalog_analyses WHERE group_id=$1 AND request_id='revoked-key'"
        )
        .bind(&group)
        .fetch_one(pool)
        .await
        .unwrap(),
        0
    );
    sqlx::query("UPDATE access_users SET role='administrator' WHERE id=$1")
        .bind(admin_id)
        .execute(pool)
        .await
        .unwrap();
    backend.wait.store(false, Ordering::SeqCst);
    let prior_calls = backend.calls.load(Ordering::SeqCst);
    sqlx::query("UPDATE catalog_groups SET version=version+1 WHERE id=$1")
        .bind(&group)
        .execute(pool)
        .await
        .unwrap();
    let mut changed = body;
    changed["expected_group_version"] = json!(p.data.group_version + 1);
    assert_eq!(
        call_with_key(
            &installed,
            &path,
            admin,
            "https://localhost",
            changed,
            "installed-key"
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), prior_calls);
}
