//! 同候选包专用验收正文；只能由私库安装编排显式启用，不提供产品入口。
use super::*;
use sha2::{Digest, Sha256};

const DOSSIER: &str = include_str!("../../../../packaging/fixtures/legacy-roundtrip.json");
const PHASES: &[&str] = &[
    "identity",
    "authorization",
    "preview_zero_write",
    "atomic_receipt",
    "atomic_audit",
    "apply_readback",
    "replay",
    "conflict_isolated",
    "labels",
    "disabled_rule",
    "rollback",
    "retained_evidence",
    "cleanup",
];

fn input_hash() -> String {
    format!("{:x}", Sha256::digest(DOSSIER.as_bytes()))
}

#[test]
fn dossier_has_exact_conservative_actions_and_unowned_evidence() {
    let plan = api_manger_migration_apply::prepare(DOSSIER.as_bytes(), "legacy_fixture").unwrap();
    assert_eq!(plan.items.iter().filter(|i| i.draft.is_some()).count(), 7);
    assert_eq!(plan.items.iter().filter(|i| i.rule.is_some()).count(), 1);
    let bindings: Vec<_> = plan
        .items
        .iter()
        .filter(|i| i.old_keys.iter().any(|k| k.contains("Bindings/")))
        .collect();
    assert_eq!(bindings.len(), 4);
    assert!(
        bindings
            .iter()
            .all(|i| i.draft.is_none() && i.rule.is_none() && i.reason.is_some())
    );
    assert_eq!(
        plan.plan_id,
        api_manger_migration_apply::prepare(DOSSIER.as_bytes(), "legacy_fixture")
            .unwrap()
            .plan_id
    );
    assert!(PHASES.contains(&"cleanup"));
}

async fn count(pool: &PgPool, table: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
        .fetch_one(pool)
        .await
        .unwrap()
}

// 比较 schema 内所有持久表，包含会话、审计、回执和业务字段；不输出原始资料。
async fn all_state(pool: &PgPool) -> Vec<Value> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT tablename FROM pg_tables WHERE schemaname=current_schema() ORDER BY tablename",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut rows = Vec::new();
    for table in tables {
        assert!(
            table
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        );
        rows.push(sqlx::query_scalar(&format!("SELECT coalesce(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text),'[]'::jsonb) FROM {table} t"))
            .fetch_one(pool).await.unwrap());
    }
    rows
}

async fn post(app: &Router, cookie: &str, path: &str, body: Value) -> Value {
    let (status, value) = call(app, "POST", path, Some(cookie), Some(ORIGIN), body).await;
    assert_eq!(status, StatusCode::OK);
    value
}

async fn preview(app: &Router, cookie: &str, pool: &PgPool, plan_id: &str) -> Value {
    let before = all_state(pool).await;
    let value = post(
        app,
        cookie,
        "/api/v1/legacy-migration/previews",
        json!({"input":DOSSIER}),
    )
    .await;
    assert_eq!(value["plan_id"], plan_id);
    assert_eq!(before, all_state(pool).await);
    value
}

async fn rollback(app: &Router, cookie: &str, pool: &PgPool, batch: &str) -> Value {
    let path = format!("/api/v1/legacy-migration/batches/{batch}");
    let before = all_state(pool).await;
    let preview = post(
        app,
        cookie,
        &format!("{path}/rollback-previews"),
        Value::Null,
    )
    .await;
    assert_eq!(before, all_state(pool).await);
    post(
        app,
        cookie,
        &format!("{path}/rollbacks"),
        json!({"preview_id":preview["id"],"limit":20}),
    )
    .await
}

#[tokio::test]
#[ignore = "仅私库同候选包 legacy-roundtrip 阶段显式运行"]
async fn candidate_package_legacy_roundtrip() {
    // 不沿用旧入口的无环境早退；缺少 gate、SHA、规划器身份必须失败。
    assert_eq!(
        std::env::var("LEGACY_ROUNDTRIP_ISOLATED").as_deref(),
        Ok("1")
    );
    let sha = std::env::var("CANDIDATE_SHA").unwrap();
    assert_eq!(sha.len(), 40);
    assert!(
        sha.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_eq!(option_env!("CANDIDATE_SHA"), Some(sha.as_str()));
    let plan_id = std::env::var("LEGACY_ROUNDTRIP_PLAN_ID").unwrap();
    assert_eq!(
        api_manger_migration_apply::prepare(DOSSIER.as_bytes(), "legacy_fixture")
            .unwrap()
            .plan_id,
        plan_id
    );
    let evidence = std::env::var("LEGACY_ROUNDTRIP_EVIDENCE").unwrap();
    assert!(!std::path::Path::new(&evidence).exists());
    let url = url::Url::parse(&std::env::var("DATABASE_URL").unwrap()).unwrap();
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    assert_eq!(url.path(), "/migration_ledger_fixture");
    assert!(url.username().starts_with("legacy_roundtrip_"));
    let root = DatabaseConfig::from_env().unwrap().pool();
    let owned: bool = sqlx::query_scalar("SELECT current_database()='migration_ledger_fixture' AND pg_get_userbyid(datdba)=current_user FROM pg_database WHERE datname=current_database()")
        .fetch_one(&root).await.unwrap();
    assert!(owned);
    let schema = "legacy_roundtrip_owned";
    sqlx::query("CREATE SCHEMA legacy_roundtrip_owned")
        .execute(&root)
        .await
        .unwrap();
    let options = root
        .connect_options()
        .as_ref()
        .clone()
        .options([("search_path", schema)]);
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    let result = std::panic::AssertUnwindSafe(async {
        sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
        let (admin, _) = provision(&pool).await;
        sqlx::raw_sql(include_str!("../../../../crates/migration-apply/fixtures/registered-groups.sql"))
            .execute(&pool).await.unwrap();
        let input: Value = serde_json::from_str(DOSSIER).unwrap();
        sqlx::query("INSERT INTO intake_plans(key,version,spec) VALUES('reviewed_simulation',1,$1)")
            .bind(&input["review"]["rules"][0]["spec"]["plan"]).execute(&pool).await.unwrap();
        let manual_before: Value = sqlx::query_scalar("SELECT to_jsonb(s) FROM catalog_sites s WHERE id='review_site'")
            .fetch_one(&pool).await.unwrap();
        let default_app = api_server::router_with_auth(pool.clone(), config());
        assert_eq!(call(&default_app,"POST","/api/v1/legacy-migration/previews",None,Some(ORIGIN),json!({})).await.0,StatusCode::NOT_FOUND);
        let app = api_server::router_with_migration_control(pool.clone(), config(), "legacy_fixture").unwrap();
        let cookie = login(&app, "migration_admin").await;
        let reader = login(&app, "migration_reader").await;
        let before = all_state(&pool).await;
        for (credential, origin, expected) in [
            (None,Some(ORIGIN),StatusCode::UNAUTHORIZED),
            (Some(cookie.as_str()),Some("https://foreign.invalid"),StatusCode::FORBIDDEN),
            (Some(reader.as_str()),Some(ORIGIN),StatusCode::FORBIDDEN),
            (Some(cookie.as_str()),Some(ORIGIN),StatusCode::FORBIDDEN),
        ] {
            assert_eq!(call(&app,"POST","/api/v1/legacy-migration/previews",credential,origin,json!({"input":DOSSIER})).await.0,expected);
        }
        assert_eq!(before,all_state(&pool).await);
        sqlx::query("UPDATE legacy_migration_controls SET enabled=true").execute(&pool).await.unwrap();
        sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND permission='configure'").bind(admin).execute(&pool).await.unwrap();
        let before = all_state(&pool).await;
        assert_eq!(call(&app,"POST","/api/v1/legacy-migration/previews",Some(&cookie),Some(ORIGIN),json!({"input":DOSSIER})).await.0,StatusCode::FORBIDDEN);
        assert_eq!(before,all_state(&pool).await);
        sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) SELECT $1,instance_id,'configure' FROM legacy_migration_controls")
            .bind(admin).execute(&pool).await.unwrap();
        sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '2 minutes'").execute(&pool).await.unwrap();
        let p = preview(&app,&cookie,&pool,&plan_id).await;
        let keys: Vec<String> = p["items"].as_array().unwrap().iter().filter(|i| {
            let key=i["key"].as_str().unwrap();
            key.starts_with("channel:") || key.starts_with("group:") || key.starts_with("model:")
                || i["old_keys"].as_array().unwrap().iter().any(|k| k.as_str().unwrap().contains("Bindings/"))
        }).map(|i|i["key"].as_str().unwrap().to_owned()).collect();
        assert_eq!(keys.len(),10);
        let approval = request_body(DOSSIER,&p,keys,"roundtrip-base");
        let pending = post(&app,&cookie,"/api/v1/legacy-migration/approvals",approval.clone()).await;
        // 两个故障分别发生在真实对象创建后的审计或回执写入；对象、审计、回执必须一起回滚。
        for table in ["legacy_migration_receipts","access_business_audit"] {
            let before = (count(&pool,"catalog_sites").await,count(&pool,"access_business_audit").await);
            sqlx::raw_sql(&format!("CREATE FUNCTION roundtrip_fail() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'synthetic'; END; $$; CREATE TRIGGER roundtrip_fail BEFORE INSERT OR UPDATE ON {table} FOR EACH ROW EXECUTE FUNCTION roundtrip_fail();"))
                .execute(&pool).await.unwrap();
            assert_eq!(call(&app,"POST","/api/v1/legacy-migration/batches/roundtrip-base/step",Some(&cookie),Some(ORIGIN),json!({"limit":1})).await.0,StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(before,(count(&pool,"catalog_sites").await,count(&pool,"access_business_audit").await));
            let receipts = call(&app,"GET","/api/v1/legacy-migration/batches/roundtrip-base/receipts",Some(&cookie),None,Value::Null).await;
            assert_eq!(receipts.0,StatusCode::OK);
            assert_eq!(receipts.1,pending);
            sqlx::raw_sql(&format!("DROP TRIGGER roundtrip_fail ON {table}; DROP FUNCTION roundtrip_fail();"))
                .execute(&pool).await.unwrap();
        }
        assert_eq!(count(&pool,"legacy_migration_failures").await,2);
        for _ in 0..11 {
            post(&app,&cookie,"/api/v1/legacy-migration/batches/roundtrip-base/step",json!({"limit":1})).await;
        }
        let receipts = post(&app,&cookie,"/api/v1/legacy-migration/approvals",approval.clone()).await;
        assert_eq!(receipts.as_array().unwrap().iter().filter(|r|r["outcome"]=="applied").count(),6);
        assert_eq!(receipts.as_array().unwrap().iter().filter(|r|r["outcome"]=="review").count(),4);
        let relationships: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_lines l JOIN catalog_groups g ON g.id=l.group_id JOIN catalog_sites s ON s.id=g.site_id WHERE NOT l.listed AND NOT g.listed AND NOT s.collected AND s.review_required AND s.authorization_state='unconfigured'")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(relationships,2);
        let audited: i64 = sqlx::query_scalar("SELECT count(DISTINCT r.item_key) FROM legacy_migration_receipts r JOIN access_business_audit a ON a.resource_ref=r.object_ref AND a.resource_version=r.after_version WHERE r.operation_key='roundtrip-base' AND r.outcome='applied' AND a.result_code='committed'")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(audited,6);
        let before = all_state(&pool).await;
        assert_eq!(post(&app,&cookie,"/api/v1/legacy-migration/approvals",approval.clone()).await,receipts);
        assert_eq!(post(&app,&cookie,"/api/v1/legacy-migration/batches/roundtrip-base/step",json!({"limit":20})).await,receipts);
        assert_eq!(before,all_state(&pool).await);
        let mut changed = approval;
        changed["input"] = json!(format!("{DOSSIER} "));
        assert_eq!(call(&app,"POST","/api/v1/legacy-migration/approvals",Some(&cookie),Some(ORIGIN),changed).await.0,StatusCode::CONFLICT);
        assert_eq!(before,all_state(&pool).await);

        // 标签是同 dossier 的管理员逐项确认，现有映射仅供停用规则重新审定。
        let p = preview(&app,&cookie,&pool,&plan_id).await;
        let label = p["items"].as_array().unwrap().iter().find(|i|i["key"].as_str().unwrap().starts_with("group_tag_review:")).unwrap();
        assert_eq!(label["applicable"],true);
        let approval = request_body(DOSSIER,&p,vec![label["key"].as_str().unwrap().into()],"roundtrip-labels");
        post(&app,&cookie,"/api/v1/legacy-migration/approvals",approval.clone()).await;
        let label_receipts = post(&app,&cookie,"/api/v1/legacy-migration/batches/roundtrip-labels/step",json!({"limit":1})).await;
        assert_eq!(label_receipts[0]["outcome"],"applied");
        assert_eq!(post(&app,&cookie,"/api/v1/legacy-migration/approvals",approval).await,label_receipts);
        assert_eq!(count(&pool,"catalog_group_tags").await,2);
        let labels = rollback(&app,&cookie,&pool,"roundtrip-labels").await;
        assert_eq!(labels[0]["reason"],Value::Null);
        assert_eq!(count(&pool,"catalog_group_tags").await,1);

        let p = preview(&app,&cookie,&pool,&plan_id).await;
        let rule = p["items"].as_array().unwrap().iter().find(|i|i["key"].as_str().unwrap().starts_with("reviewed_rule:")).unwrap();
        assert_eq!(rule["applicable"],true);
        let approval = request_body(DOSSIER,&p,vec![rule["key"].as_str().unwrap().into()],"roundtrip-rule");
        post(&app,&cookie,"/api/v1/legacy-migration/approvals",approval.clone()).await;
        let rule_receipts = post(&app,&cookie,"/api/v1/legacy-migration/batches/roundtrip-rule/step",json!({"limit":1})).await;
        assert_eq!(rule_receipts[0]["outcome"],"applied");
        assert_eq!(post(&app,&cookie,"/api/v1/legacy-migration/approvals",approval).await,rule_receipts);
        assert!(!sqlx::query_scalar::<_,bool>("SELECT (spec->>'enabled')::boolean FROM intake_rule_versions WHERE version=1").fetch_one(&pool).await.unwrap());
        assert_eq!(count(&pool,"intake_rule_scopes").await,1);
        assert_eq!(count(&pool,"intake_jobs").await,0);
        assert_eq!(count(&pool,"intake_executions").await,0);
        assert_eq!(rollback(&app,&cookie,&pool,"roundtrip-rule").await[0]["reason"],Value::Null);
        assert!(sqlx::query_scalar::<_,bool>("SELECT deleted FROM intake_rule_versions WHERE version=2").fetch_one(&pool).await.unwrap());

        // 第一条链有人工编辑和外部引用，第二条链无漂移；同一次回退必须分别保留和撤回。
        let before = all_state(&pool).await;
        let old_rb = post(&app,&cookie,"/api/v1/legacy-migration/batches/roundtrip-base/rollback-previews",Value::Null).await;
        assert_eq!(before,all_state(&pool).await);
        sqlx::query("INSERT INTO catalog_quotes(line_id) SELECT id FROM catalog_lines WHERE model_key='fixture/model'").execute(&pool).await.unwrap();
        let referenced = post(&app,&cookie,"/api/v1/legacy-migration/batches/roundtrip-base/rollback-previews",Value::Null).await;
        assert!(referenced["items"].as_array().unwrap().iter().any(|i|i["key"].as_str().unwrap().starts_with("model:") && i["reason"]=="external_use_or_children"));
        sqlx::query("UPDATE catalog_lines SET model_name='人工保留' WHERE model_key='fixture/model'").execute(&pool).await.unwrap();
        let before = all_state(&pool).await;
        assert_eq!(call(&app,"POST","/api/v1/legacy-migration/batches/roundtrip-base/rollbacks",Some(&cookie),Some(ORIGIN),json!({"preview_id":old_rb["id"],"limit":20})).await.0,StatusCode::CONFLICT);
        assert_eq!(before,all_state(&pool).await);
        let rolled = rollback(&app,&cookie,&pool,"roundtrip-base").await;
        assert_eq!(rolled.as_array().unwrap().iter().filter(|i|i["reason"].is_null()).count(),3);
        assert_eq!(count(&pool,"catalog_sites").await,2);
        assert_eq!(count(&pool,"catalog_groups").await,2);
        assert_eq!(count(&pool,"catalog_lines").await,1);
        assert_eq!(count(&pool,"catalog_quotes").await,1);
        assert_eq!(sqlx::query_scalar::<_,String>("SELECT model_name FROM catalog_lines").fetch_one(&pool).await.unwrap(),"人工保留");
        let manual_after: Value = sqlx::query_scalar("SELECT to_jsonb(s) FROM catalog_sites s WHERE id='review_site'").fetch_one(&pool).await.unwrap();
        assert_eq!(manual_before,manual_after);
        assert_eq!(count(&pool,"legacy_migration_receipts").await,12);
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM legacy_migration_receipts WHERE outcome='applied'").fetch_one(&pool).await.unwrap(),8);
        let kept = call(&app,"GET","/api/v1/legacy-migration/batches/roundtrip-base/receipts",Some(&cookie),None,Value::Null).await;
        assert_eq!(kept.0,StatusCode::OK);
        assert_eq!(kept.1,receipts);
    }).catch_unwind().await;
    pool.close().await;
    sqlx::query("DROP SCHEMA legacy_roundtrip_owned CASCADE")
        .execute(&root)
        .await
        .unwrap();
    api_manger_runtime::close_pool(&root).await.unwrap();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
    // 仅正文全部断言及 schema 清理完成后生成固定证据；编译/列名/忽略不会到达这里。
    let proof = json!({"candidate_sha":sha,"input_sha256":input_hash(),"plan_id":plan_id,
        "phases":PHASES,"applied":8,"base_retained":3,"base_removed":3,
        "bindings_applied":0,"status":"passed"});
    std::fs::write(evidence, serde_json::to_vec(&proof).unwrap()).unwrap();
}
