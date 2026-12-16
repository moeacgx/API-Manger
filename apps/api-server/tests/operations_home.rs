#![cfg(feature = "postgres-integration")]
//! 独立 PostgreSQL、虚构目录和真实 Cookie；本地只编译，不调用任何供应商。
use api_manger_access::{Access, Secret, postgres::PostgresStore};
use api_manger_catalog::{Catalog, Classification, CreateSite, CreateTag, domain::QuoteInput};
use api_manger_intake::domain::{Evidence, Job, Rule, RuleSpec, Status};
use api_manger_runtime::DatabaseConfig;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use chrono::{Duration, Utc};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;

const PATH: &str = "/api/v1/operations/home?category_key=codex&model_key=fixture-model";
async fn get(app: &Router, cookie: &str, path: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(path)
                .header("origin", "https://localhost")
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 100_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
async fn fingerprint(pool: &PgPool) -> Value {
    sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(s) ORDER BY token_digest) FROM access_sessions s),(SELECT count(*) FROM access_business_audit),(SELECT count(*) FROM intake_approval_heads),(SELECT count(*) FROM intake_approval_versions),(SELECT count(*) FROM intake_binding_tasks),(SELECT count(*) FROM intake_approval_audit),(SELECT count(*) FROM catalog_quotes))")
        .fetch_one(pool).await.unwrap()
}
async fn insert_job(pool: &PgPool, job: &Job) {
    sqlx::query("INSERT INTO intake_jobs(id,dedupe_key,source,rule_id,rule_version,site_id,line_id,status,payload) VALUES($1,$1,$2,$3,$4,$5,$6,$7,$8)")
        .bind(&job.id).bind(&job.source).bind(&job.rule_id).bind(job.rule_version).bind(&job.candidate.site_id).bind(&job.candidate.line_id).bind(job.status.as_str()).bind(serde_json::to_value(job).unwrap()).execute(pool).await.unwrap();
}
async fn fixture_line(
    catalog: &Catalog,
    site: &str,
    name: &str,
    model: &str,
    category: &str,
    quote: QuoteInput,
) -> String {
    let group = catalog
        .insert_group(site, name, name, "", true)
        .await
        .unwrap();
    catalog
        .classify(
            &group,
            1,
            Classification {
                category_key: Some(category.into()),
                tag_keys: if category == "codex" {
                    vec!["home_fixture".into()]
                } else {
                    vec![]
                },
            },
        )
        .await
        .unwrap();
    let line = catalog
        .insert_line(&group, model, model, true)
        .await
        .unwrap();
    catalog.add_quote(&line, 1, quote).await.unwrap();
    line
}
fn quote(value: i64) -> QuoteInput {
    let now = Utc::now();
    QuoteInput {
        nominal_multiplier: Some(Decimal::from(value)),
        paid_cny: None,
        credited_usd: None,
        already_effective: true,
        currency: Some("CNY".into()),
        billing_unit: Some("token_reference".into()),
        checked_at: Some(now - Duration::minutes(2)),
        valid_until: Some(now + Duration::hours(1)),
    }
}

#[tokio::test]
async fn operations_home_cookie_authority_prices_pending_and_unknown_recency() {
    let root = DatabaseConfig::from_env()
        .expect("显式隔离 PostgreSQL 配置")
        .pool();
    let schema = format!(
        "operations_home_{}",
        Utc::now().timestamp_nanos_opt().unwrap()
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
    let test_pool = pool.clone();
    let outcome = tokio::spawn(async move { scenario(test_pool).await }).await;
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await
        .unwrap();
    root.close().await;
    outcome.unwrap();
}
async fn scenario(pool: PgPool) {
    let access = Access::new(PostgresStore::new(pool.clone()));
    let password = "home-isolated-passphrase-32";
    let actor = access
        .initialize("home.fixture", Secret::new(password.into()))
        .await
        .unwrap();
    let app = api_server::router_with_auth_and_finance(
        pool.clone(),
        api_server::auth::AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap(),
        false,
    );
    assert_eq!(get(&app, "", PATH).await.0, StatusCode::UNAUTHORIZED);
    let mut login = serde_json::Map::new();
    login.insert("login".into(), json!("home.fixture"));
    login.insert(["pass", "word"].concat(), json!(password));
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", "https://localhost")
                .header("content-type", "application/json")
                .body(Body::from(Value::Object(login).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    sqlx::query("UPDATE access_users SET role='approver' WHERE id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    let instance: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('同名测试实例') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let other: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('同名测试实例') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'approve_bind')",
    )
    .bind(actor)
    .bind(instance)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO access_instance_targets(stable_key,instance_id) VALUES('home-target',$1)",
    )
    .bind(instance)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO downstream_simulation_targets(instance_id,stable_key,group_id,enabled,allow_bind) VALUES($1,'home-target','bound-group',true,true)").bind(instance).execute(&pool).await.unwrap();
    let catalog = Catalog::new(pool.clone());
    catalog
        .create_tag(CreateTag {
            key: "home_fixture".into(),
            name: "虚构用途".into(),
            category_key: "codex".into(),
            description: String::new(),
            match_prompt: String::new(),
            exclude_prompt: String::new(),
        })
        .await
        .unwrap();
    let site = catalog
        .create_site(CreateSite {
            name: "收藏测试站".into(),
            entry_url: "https://home.example.test".into(),
        })
        .await
        .unwrap();
    let account: String = sqlx::query_scalar(
        "INSERT INTO catalog_upstream_accounts(site_id,display_name) VALUES($1,'fixture account') RETURNING id",
    )
    .bind(&site.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO catalog_site_api_connections(site_id,account_id,envelope_scope,version,api_base_url,method,sealed,verified_at) VALUES($1,$2,'account',1,'https://connected.example.test','key',decode(repeat('ab',33),'hex'),clock_timestamp())")
        .bind(&site.id).bind(&account).execute(&pool).await.unwrap();
    catalog.collect_site(&site.id).await.unwrap();
    catalog
        .set_authorization(&site.id, "authorized")
        .await
        .unwrap();
    sqlx::query("INSERT INTO catalog_favorites(actor_id,site_id) VALUES($1,$2)")
        .bind(actor)
        .bind(&site.id)
        .execute(&pool)
        .await
        .unwrap();
    let mut converted = quote(2);
    converted.already_effective = false;
    converted.paid_cny = Some(Decimal::ONE);
    converted.credited_usd = Some(Decimal::TEN);
    let line = fixture_line(
        &catalog,
        &site.id,
        "converted",
        "fixture-model",
        "codex",
        converted,
    )
    .await;
    fixture_line(
        &catalog,
        &site.id,
        "higher",
        "fixture-model",
        "codex",
        quote(1),
    )
    .await;
    fixture_line(
        &catalog,
        &site.id,
        "other-model",
        "other-model",
        "codex",
        quote(1),
    )
    .await;
    fixture_line(
        &catalog,
        &site.id,
        "other-purpose",
        "fixture-model",
        "claude",
        quote(1),
    )
    .await;
    let mut conn = pool.acquire().await.unwrap();
    let candidate = Catalog::intake_candidate_on(&mut conn, &line)
        .await
        .unwrap()
        .unwrap();
    drop(conn);
    let spec:RuleSpec=serde_json::from_value(json!({"name":"待复核虚构规则","enabled":true,"tag_keys":["home_fixture"],"match_mode":"any","max_multiplier":"0.25","plan":{"key":"home_fixture","version":1,"executor":"deterministic_simulation","rounds":1,"checks":["availability"]},"target":{"instance_id":"home-target","group_id":"bound-group"}})).unwrap();
    let rule = Rule {
        id: "home-rule".into(),
        version: 1,
        deleted: false,
        spec,
    };
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO intake_rules(id) VALUES($1)")
        .bind(&rule.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO intake_rule_versions(rule_id,version,spec) VALUES($1,1,$2)")
        .bind(&rule.id)
        .bind(serde_json::to_value(&rule.spec).unwrap())
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO intake_rule_scopes(rule_id,rule_version,instance_id) VALUES($1,1,$2)")
        .bind(&rule.id)
        .bind(instance)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let job = Job {
        id: "ready-job".into(),
        source: "rule".into(),
        rule_id: Some(rule.id.clone()),
        rule_version: Some(1),
        rule_snapshot: Some(rule.clone()),
        candidate,
        max_multiplier: rule.spec.job_cap(),
        effective_multiplier: Some("0.2".into()),
        plan: rule.spec.plan.clone(),
        status: Status::PassedPendingConfirmation,
        reasons: vec![],
        conflicts: vec![],
        completed_rounds: 1,
        evidence: vec![Evidence {
            round: 1,
            check: rule.spec.plan.checks[0],
            status: Status::PassedPendingConfirmation,
            reason: "simulation_check_passed".into(),
            simulated: true,
            executor: rule.spec.plan.executor.clone(),
            plan_version: 1,
            recorded_at: Utc::now(),
        }],
        simulated: true,
        label: "simulated".into(),
        created_at: Utc::now(),
    };
    insert_job(&pool, &job).await;
    // facts 可构造请求，但 approval- 前缀使 request_id 超过绑定契约的 256 字节。
    let mut invalid_request = job.clone();
    invalid_request.id = "x".repeat(250);
    insert_job(&pool, &invalid_request).await;
    let mut manual = job.clone();
    manual.id = "manual-job".into();
    manual.source = "manual".into();
    manual.rule_id = None;
    manual.rule_version = None;
    manual.rule_snapshot = None;
    insert_job(&pool, &manual).await;
    let mut failed = job.clone();
    failed.id = "failed-job".into();
    failed.evidence.clear();
    insert_job(&pool, &failed).await;
    let mut stale = job.clone();
    stale.id = "stale-job".into();
    stale.candidate.line_version += 1;
    insert_job(&pool, &stale).await;
    let mut decided = job.clone();
    decided.id = "decided-job".into();
    insert_job(&pool, &decided).await;
    sqlx::query(
        "INSERT INTO intake_approval_heads(job_id,current_version) VALUES('decided-job',1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO intake_approval_versions(job_id,version,decision,actor_id,actor_version,instance_id) VALUES('decided-job',1,'reject',$1,1,$2)").bind(actor).bind(instance).execute(&pool).await.unwrap();
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '2 minutes' WHERE actor_id=$1").bind(actor).execute(&pool).await.unwrap();
    let before = fingerprint(&pool).await;
    let (status, body) = get(&app, &cookie, PATH).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["pending_approvals"]["items"].as_array().unwrap().len(),
        1
    );
    assert_eq!(body["pending_approvals"]["items"][0]["job_id"], "ready-job");
    assert_eq!(
        body["pending_approvals"]["items"][0]["state"],
        "ready_to_review"
    );
    assert!(body.to_string().find("credential").is_none());
    assert_eq!(
        body["saved_site_groups"]["minimum_comparable"]["effective_multiplier"],
        "0.2"
    );
    assert_eq!(
        body["saved_site_groups"]["minimum_comparable"]["line_id"],
        line
    );
    assert_eq!(body["saved_site_groups"]["scanned"], 2);
    let groups = body["saved_site_groups"]["group_quotes"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(
        body["saved_site_groups"]["group_quotes"]["truncated"],
        false
    );
    for (name, multiplier) in [("converted", "0.2"), ("higher", "1")] {
        let group = groups.iter().find(|g| g["group_name"] == name).unwrap();
        assert_eq!(group["site_id"], site.id);
        assert_eq!(group["site_name"], "收藏测试站");
        assert_eq!(group["model_name"], "fixture-model");
        assert_eq!(group["minimum_comparable"]["site_id"], group["site_id"]);
        assert_eq!(group["minimum_comparable"]["group_id"], group["group_id"]);
        assert_eq!(
            group["minimum_comparable"]["effective_multiplier"],
            multiplier
        );
        assert!(
            group["minimum_comparable"]["checked_at"]
                .as_str()
                .unwrap()
                .parse::<chrono::DateTime<Utc>>()
                .unwrap()
                <= body["as_of"]
                    .as_str()
                    .unwrap()
                    .parse::<chrono::DateTime<Utc>>()
                    .unwrap()
        );
    }
    assert_eq!(
        body["recent_listing"]["reason"],
        "verified_first_publication_source_missing"
    );
    assert_eq!(before, fingerprint(&pool).await);
    assert!(
        body["recent_listing"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        body["recent_listing"]["selection"],
        "groups_under_saved_sites"
    );
    assert_eq!(body["recent_listing"]["model_key"], "fixture-model");
    assert_eq!(body["recent_listing"]["historic_coverage"], "unknown");
    assert_eq!(body["recent_listing"]["limit"], 20);
    assert!(body["recent_listing"]["window_start"].is_string());
    assert_eq!(body["recent_listing"]["window_end"], body["as_of"]);

    assert_eq!(body["pending_approvals"]["omitted"], 3);
    assert!(!body.to_string().contains(&invalid_request.id));
    independent_approval_write_does_not_block_home(&pool, &app, &cookie).await;
    assert_eq!(before, fingerprint(&pool).await);
    final_decision_snapshot_omits_newly_committed_job(&pool, &cookie, actor, instance).await;
    // 有界前缀不能伪装精确总数；每个任务仍在同一请求事务内复核。
    for n in 0..51 {
        let mut extra = job.clone();
        extra.id = format!("bounded-{n:03}");
        insert_job(&pool, &extra).await;
    }
    let before_bounded = fingerprint(&pool).await;
    let (status, bounded) = get(&app, &cookie, PATH).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bounded["pending_approvals"]["truncated"], true);
    assert_eq!(bounded["pending_approvals"]["scanned"], 50);
    assert_eq!(
        bounded["pending_approvals"]["items"][0]["job_id"],
        "bounded-000"
    );
    assert_eq!(
        bounded["pending_approvals"]["items"][49]["job_id"],
        "bounded-049"
    );
    assert_eq!(before_bounded, fingerprint(&pool).await);
    // 审批绑定权独立于 read：撤销当前授权后保留目录读取但明确无审批权限。
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'approve_bind')",
    )
    .bind(actor)
    .bind(other)
    .execute(&pool)
    .await
    .unwrap();
    let (_, cross) = get(&app, &cookie, PATH).await;
    assert!(
        cross["pending_approvals"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        get(&app, &cookie, PATH).await.1["pending_approvals"]["state"],
        "forbidden"
    );
    sqlx::query("UPDATE access_users SET role='reader' WHERE id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        get(&app, &cookie, PATH).await.1["pending_approvals"]["state"],
        "forbidden"
    );
    // 过期、未来、未知货币、错误 rank 和缺失报价不能制造更低价格。
    for (key, change) in [
        (
            "expired",
            "valid_until=clock_timestamp()-interval '1 minute',checked_at=clock_timestamp()-interval '3 minutes'",
        ),
        ("future", "checked_at=clock_timestamp()+interval '1 minute'"),
        ("currency", "currency='USD'"),
        ("unit", "billing_unit='image'"),
        ("rank", "rank_multiplier=0.01"),
    ] {
        let bad = fixture_line(&catalog, &site.id, key, "fixture-model", "codex", quote(1)).await;
        sqlx::query(&format!(
            "UPDATE catalog_quotes SET {change} WHERE line_id=$1"
        ))
        .bind(bad)
        .execute(&pool)
        .await
        .unwrap();
    }
    let (_, filtered) = get(&app, &cookie, PATH).await;
    assert_eq!(
        filtered["saved_site_groups"]["minimum_comparable"]["effective_multiplier"],
        "0.2"
    );
    assert_eq!(filtered["saved_site_groups"]["excluded"], 5);
    let groups = filtered["saved_site_groups"]["group_quotes"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(groups.len(), 7);
    for name in ["expired", "future", "currency", "unit", "rank"] {
        assert!(
            groups.iter().find(|g| g["group_name"] == name).unwrap()["minimum_comparable"]
                .is_null()
        );
    }
    // 未知报价和未上架也不能变成最低价；再验证大于 200 的范围必须放弃最低声明。
    let missing = catalog
        .insert_group(&site.id, "missing", "missing", "", true)
        .await
        .unwrap();
    catalog
        .classify(
            &missing,
            1,
            Classification {
                category_key: Some("codex".into()),
                tag_keys: vec![],
            },
        )
        .await
        .unwrap();
    catalog
        .insert_line(&missing, "fixture-model", "fixture-model", true)
        .await
        .unwrap();
    let (_, unknown) = get(&app, &cookie, PATH).await;
    assert_eq!(unknown["saved_site_groups"]["excluded"], 6);
    let missing_item = unknown["saved_site_groups"]["group_quotes"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["group_id"] == missing)
        .unwrap();
    assert!(missing_item["minimum_comparable"].is_null());
    // 名称投影必须和报价共用资格；不合格记录仍留在原覆盖计数中。
    for (change, restore) in [
        (
            "DELETE FROM catalog_site_api_connections WHERE site_id=$1",
            "INSERT INTO catalog_site_api_connections(site_id,account_id,envelope_scope,version,api_base_url,method,sealed,verified_at) SELECT site_id,id,'account',1,'https://connected.example.test','key',decode(repeat('ab',33),'hex'),clock_timestamp() FROM catalog_upstream_accounts WHERE site_id=$1",
        ),
        (
            "UPDATE catalog_sites SET review_required=true WHERE id=$1",
            "UPDATE catalog_sites SET review_required=false WHERE id=$1",
        ),
        (
            "UPDATE catalog_sites SET authorization_state='expired' WHERE id=$1",
            "UPDATE catalog_sites SET authorization_state='authorized' WHERE id=$1",
        ),
    ] {
        sqlx::query(change)
            .bind(&site.id)
            .execute(&pool)
            .await
            .unwrap();
        let (_, hidden) = get(&app, &cookie, PATH).await;
        assert_eq!(hidden["saved_site_groups"]["scanned"], 8);
        assert_eq!(hidden["saved_site_groups"]["excluded"], 8);
        assert_eq!(
            hidden["saved_site_groups"]["group_quotes"]["items"],
            json!([])
        );
        assert!(
            !hidden["saved_site_groups"]
                .to_string()
                .contains("收藏测试站")
        );
        sqlx::query(restore)
            .bind(&site.id)
            .execute(&pool)
            .await
            .unwrap();
    }
    for table in ["catalog_groups", "catalog_lines"] {
        let column = if table == "catalog_groups" {
            "id"
        } else {
            "group_id"
        };
        sqlx::query(&format!(
            "UPDATE {table} SET listed=false WHERE {column}=$1"
        ))
        .bind(&missing)
        .execute(&pool)
        .await
        .unwrap();
        let (_, hidden) = get(&app, &cookie, PATH).await;
        assert!(
            !hidden["saved_site_groups"]["group_quotes"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g["group_id"] == missing)
        );
        sqlx::query(&format!("UPDATE {table} SET listed=true WHERE {column}=$1"))
            .bind(&missing)
            .execute(&pool)
            .await
            .unwrap();
    }
    // 完整扫描超过 24 组只裁剪投影，不裁剪全局最低价或扫描覆盖。
    sqlx::query("INSERT INTO catalog_groups(id,site_id,upstream_key,name,listed,category_key) SELECT '!!group-'||lpad(n::text,2,'0'),$1,'cap-'||n,'安全展示组',true,'codex' FROM generate_series(0,24) n")
        .bind(&site.id).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO catalog_lines(id,group_id,model_key,model_name,listed) SELECT '!!line-'||lpad(n::text,2,'0'),'!!group-'||lpad(n::text,2,'0'),'fixture-model','展示模型',true FROM generate_series(0,24) n")
        .execute(&pool).await.unwrap();
    let mut cheapest = quote(1);
    cheapest.nominal_multiplier = Some(Decimal::new(1, 2));
    catalog.add_quote("!!line-24", 1, cheapest).await.unwrap();
    catalog.add_quote("!!line-00", 1, quote(2)).await.unwrap();
    let (_, limited) = get(&app, &cookie, PATH).await;
    assert_eq!(limited["saved_site_groups"]["scanned"], 33);
    assert_eq!(limited["saved_site_groups"]["scope_complete"], true);
    assert_eq!(limited["saved_site_groups"]["truncated"], false);
    assert_eq!(
        limited["saved_site_groups"]["group_quotes"]["truncated"],
        true
    );
    assert_eq!(
        limited["saved_site_groups"]["minimum_comparable"]["effective_multiplier"],
        "0.01"
    );
    let items = limited["saved_site_groups"]["group_quotes"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(items.len(), 24);
    for (index, item) in items.iter().enumerate() {
        assert_eq!(item["group_id"], format!("!!group-{index:02}"));
    }
    assert_eq!(items[0]["minimum_comparable"]["effective_multiplier"], "2");
    sqlx::query("INSERT INTO catalog_groups(id,site_id,upstream_key,name,listed,category_key) SELECT 'bounded-group-'||n,$1,'bounded-group-'||n,'bounded',true,'codex' FROM generate_series(1,168) n").bind(&site.id).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO catalog_lines(group_id,model_key,model_name,listed) SELECT 'bounded-group-'||n,'fixture-model','fixture-model',true FROM generate_series(1,167) n").execute(&pool).await.unwrap();
    let (_, exact) = get(&app, &cookie, PATH).await;
    assert_eq!(exact["saved_site_groups"]["scanned"], 200);
    assert_eq!(exact["saved_site_groups"]["scope_complete"], true);
    assert_eq!(
        exact["saved_site_groups"]["minimum_comparable"]["effective_multiplier"],
        "0.01"
    );
    assert_eq!(
        exact["saved_site_groups"]["group_quotes"]["items"]
            .as_array()
            .unwrap()
            .len(),
        24
    );
    sqlx::query("INSERT INTO catalog_lines(group_id,model_key,model_name,listed) VALUES('bounded-group-168','fixture-model','fixture-model',true)").execute(&pool).await.unwrap();
    let (_, capped) = get(&app, &cookie, PATH).await;
    assert_eq!(capped["saved_site_groups"]["truncated"], true);
    assert!(capped["saved_site_groups"]["minimum_comparable"].is_null());
    assert_eq!(
        capped["saved_site_groups"]["group_quotes"],
        json!({"items": [], "truncated": true})
    );
    sqlx::query("DELETE FROM catalog_favorites WHERE actor_id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    let (_, empty) = get(&app, &cookie, PATH).await;
    assert!(empty["saved_site_groups"]["minimum_comparable"].is_null());
    assert_eq!(empty["saved_site_groups"]["scanned"], 0);
    assert_eq!(
        empty["saved_site_groups"]["group_quotes"],
        json!({"items": [], "truncated": false})
    );
    sqlx::query("UPDATE access_users SET role='agent' WHERE id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(get(&app, &cookie, PATH).await.0, StatusCode::FORBIDDEN);
    sqlx::query("UPDATE access_users SET enabled=false WHERE id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(get(&app, &cookie, PATH).await.0, StatusCode::UNAUTHORIZED);
}

// 写入完成即是受控屏障；读返回前不释放写事务，旧表级 SHARE 锁必然阻塞。
async fn independent_approval_write_does_not_block_home(pool: &PgPool, app: &Router, cookie: &str) {
    let (held_tx, held_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let writer_pool = pool.clone();
    let writer = tokio::spawn(async move {
        let mut tx = writer_pool.begin().await.unwrap();
        sqlx::query("SET LOCAL statement_timeout='2s'")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("UPDATE intake_approval_heads SET current_version=current_version WHERE job_id='decided-job'")
            .execute(&mut *tx).await.unwrap();
        held_tx.send(()).unwrap();
        let released = tokio::time::timeout(std::time::Duration::from_secs(5), release_rx).await;
        tx.rollback().await.unwrap();
        released.expect("必须在写事务持有期间完成读取").unwrap();
    });
    tokio::time::timeout(std::time::Duration::from_secs(3), held_rx)
        .await
        .expect("写入屏障超时")
        .unwrap();
    let read = tokio::time::timeout(
        std::time::Duration::from_millis(1500),
        get(app, cookie, PATH),
    )
    .await;
    // 无论读取成功与否均释放并等待写事务，避免断言失败留下后台连接。
    let writer_still_held = !writer.is_finished();
    let released = release_tx.send(());
    writer.await.unwrap();
    released.unwrap();
    assert!(writer_still_held);
    let (status, body) = read.expect("独立任务的首页读取不能等待审批头写事务释放");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["pending_approvals"]["items"].as_array().unwrap().len(),
        1
    );
    assert_eq!(body["pending_approvals"]["items"][0]["job_id"], "ready-job");
}

async fn final_decision_snapshot_omits_newly_committed_job(
    pool: &PgPool,
    cookie: &str,
    actor: i64,
    instance: i64,
) {
    let identity = api_manger_access::authorization::RequestIdentity::from_cookie(
        cookie.split_once('=').unwrap().1,
    )
    .unwrap();
    let mut reader = pool.begin().await.unwrap();
    sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
        .execute(&mut *reader)
        .await
        .unwrap();
    let mut pending = api_manger_intake::home_read::pending_on(&mut reader, &identity, Utc::now())
        .await
        .unwrap();
    assert_eq!(pending.items.len(), 1);
    assert_eq!(pending.items[0].job_id, "ready-job");
    // 初次候选之后、最终语句之前提交，复用同一读事务证明最终复核生效。
    let mut writer = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL statement_timeout='2s'")
        .execute(&mut *writer)
        .await
        .unwrap();
    sqlx::query("INSERT INTO intake_approval_heads(job_id,current_version) VALUES('ready-job',1)")
        .execute(&mut *writer)
        .await
        .unwrap();
    sqlx::query("INSERT INTO intake_approval_versions(job_id,version,decision,actor_id,actor_version,instance_id) VALUES('ready-job',1,'reject',$1,1,$2)")
        .bind(actor).bind(instance).execute(&mut *writer).await.unwrap();
    writer.commit().await.unwrap();
    pending.recheck_decisions_on(&mut reader).await.unwrap();
    assert!(pending.items.is_empty());
    assert_eq!(pending.omitted, 4);
    reader.rollback().await.unwrap();
}
