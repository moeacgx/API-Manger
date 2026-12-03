#![cfg(feature = "postgres-integration")]
use api_manger_access::authorization::RequestIdentity;
use api_manger_migration_apply::{Approval, Error, IsolatedMigration, SCHEMA_VERSION};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, postgres::PgConnectOptions};
use std::str::FromStr;

const INPUT: &[u8] = include_bytes!("../fixtures/isolated.json");

struct Fixture {
    pool: PgPool,
    admin: PgPool,
    schema: String,
    actor: i64,
    token: String,
}
impl Fixture {
    async fn new() -> Self {
        let url = std::env::var("DATABASE_URL").expect("仅隔离 CI");
        let admin = PgPool::connect(&url).await.unwrap();
        let name: String = sqlx::query_scalar("SELECT current_database()")
            .fetch_one(&admin)
            .await
            .unwrap();
        assert_eq!(name, "migration_ledger_fixture");
        let schema = format!(
            "migration_fixture_{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        );
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let options = PgConnectOptions::from_str(&url)
            .unwrap()
            .options([("search_path", schema.as_str())]);
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
            .unwrap();
        let migrations = sqlx::migrate!("../../migrations");
        migrations.run(&pool).await.unwrap();
        migrations.run(&pool).await.unwrap();
        let latest: i64 =
            sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(latest, SCHEMA_VERSION);
        let actor:i64=sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) VALUES('fixture_admin','fixture_unused','administrator') RETURNING id").fetch_one(&pool).await.unwrap();
        let instance: i64 = sqlx::query_scalar(
            "INSERT INTO access_instances(display_name) VALUES('合成实例') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')",
        )
        .bind(actor)
        .bind(instance)
        .execute(&pool)
        .await
        .unwrap();
        let token = "c".repeat(64);
        let digest = format!("{:x}", Sha256::digest(token.as_bytes()));
        sqlx::query(
            "INSERT INTO access_sessions(token_digest,actor_id,session_version) VALUES($1,$2,1)",
        )
        .bind(digest)
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO legacy_migration_controls(scope,instance_id) VALUES('legacy_fixture',$1)",
        )
        .bind(instance)
        .execute(&pool)
        .await
        .unwrap();
        Self {
            pool,
            admin,
            schema,
            actor,
            token,
        }
    }
    fn service(&self) -> IsolatedMigration {
        IsolatedMigration::new(
            self.pool.clone(),
            RequestIdentity::from_cookie(&self.token).unwrap(),
            "legacy_fixture".into(),
        )
    }
    async fn enable(&self) {
        sqlx::query("UPDATE legacy_migration_controls SET enabled=true")
            .execute(&self.pool)
            .await
            .unwrap();
    }
    async fn approve(&self, key: &str) -> Approval {
        let preview = self.service().preview(INPUT).await.unwrap();
        let approval = Approval {
            operation_key: key.into(),
            preview_id: preview.id,
            approved_item_keys: preview.items.iter().map(|i| i.key.clone()).collect(),
        };
        self.service()
            .approve(INPUT, approval.clone())
            .await
            .unwrap();
        approval
    }
    async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
    async fn cleanup(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
        self.admin.close().await;
    }
}

#[tokio::test]
async fn isolated_business_ledger_contract() {
    if std::env::var("MIGRATION_LEDGER_ISOLATED").as_deref() != Ok("1") {
        eprintln!("跳过：专用 migration-ledger-ci 才可启用隔离业务夹具");
        return;
    }
    let f = Fixture::new().await;
    let result=std::panic::AssertUnwindSafe(async {
        let service=f.service();
        assert_eq!(service.preview(INPUT).await.unwrap_err(),Error::Disabled);
        assert_eq!(f.count("legacy_migration_batches").await,0);
        assert_eq!(f.count("catalog_sites").await,0);
        let approval=Approval {operation_key:"batch".into(),preview_id:"disabled-preview".into(),approved_item_keys:vec!["disabled-key".into()]};
        assert_eq!(service.approve(INPUT,approval).await.unwrap_err(),Error::Disabled);
        f.enable().await;
        let preview=service.preview(INPUT).await.unwrap();
        assert_eq!(preview.items.iter().filter(|i| i.draft.is_some()).count(),3);
        // 手工哨兵与本批不同身份，整个测试中不得被改写。
        sqlx::query("INSERT INTO catalog_sites(id,name,entry_url,collected) VALUES('manual_sentinel','手工哨兵','https://sentinel.invalid',true)").execute(&f.pool).await.unwrap();
        let approved=f.approve("batch").await;
        let original=service.approve(INPUT,approved.clone()).await.unwrap();
        assert_eq!(f.count("legacy_migration_batches").await,1);
        let mut changed:Value=serde_json::from_slice(INPUT).unwrap(); changed["sources"][0]["channels"][0]["name"]=json!("不同内容");
        assert_eq!(service.approve(&serde_json::to_vec(&changed).unwrap(),approved.clone()).await.unwrap_err(),Error::Conflict);
        // 回执触发失败发生在真实对象创建后，验证两者同事务回滚。
        sqlx::raw_sql("CREATE FUNCTION fixture_receipt_fail() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.outcome='applied' THEN RAISE EXCEPTION 'fixture'; END IF; RETURN NEW; END; $$; CREATE TRIGGER fixture_receipt_fail BEFORE UPDATE ON legacy_migration_receipts FOR EACH ROW EXECUTE FUNCTION fixture_receipt_fail();").execute(&f.pool).await.unwrap();
        assert_eq!(service.step("batch",1).await.unwrap_err(),Error::Database);
        assert_eq!(f.count("catalog_sites").await,1);
        assert_eq!(service.receipts("batch").await.unwrap(),original);
        assert_eq!(f.count("legacy_migration_failures").await,1);
        sqlx::query("DROP TRIGGER fixture_receipt_fail ON legacy_migration_receipts").execute(&f.pool).await.unwrap();
        // 模拟重启并发续办；两个服务实例争抢同一批次，不产生重复对象。
        let restarted=f.service(); let other=f.service();
        let (a,b)=tokio::join!(restarted.step("batch",20),other.step("batch",20)); a.unwrap();b.unwrap();
        let receipts=service.receipts("batch").await.unwrap();
        assert_eq!(receipts.iter().filter(|r|r.outcome=="applied").count(),3);
        assert_eq!(receipts.iter().filter(|r|r.outcome=="review").count(),2);
        assert_eq!(receipts.iter().filter(|r|r.outcome=="skipped").count(),3);
        assert_eq!(service.approve(INPUT,approved.clone()).await.unwrap(),receipts);
        assert_eq!(service.step("batch",20).await.unwrap(),receipts);
        assert_eq!(f.count("catalog_sites").await,2);assert_eq!(f.count("catalog_groups").await,1);assert_eq!(f.count("catalog_lines").await,1);
        assert_eq!(f.count("catalog_quotes").await,0);assert_eq!(f.count("intake_jobs").await,0);
        let eligibility: (bool,bool,String)=sqlx::query_as("SELECT collected,review_required,authorization_state FROM catalog_sites WHERE id<>'manual_sentinel'").fetch_one(&f.pool).await.unwrap();
        assert_eq!(eligibility,(false,true,"unconfigured".into()));
        // 控制版本漂移阻止续办及回退，但已完成证据可以读取。
        sqlx::query("UPDATE legacy_migration_controls SET enabled=false").execute(&f.pool).await.unwrap();
        assert_eq!(service.step("batch",1).await.unwrap_err(),Error::Disabled);
        assert_eq!(service.receipts("batch").await.unwrap(),receipts);
        f.enable().await;
        assert_eq!(service.step("batch",1).await.unwrap_err(),Error::Conflict);
    }).catch_unwind().await;
    f.cleanup().await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

use futures_util::FutureExt;

#[tokio::test]
async fn rollback_external_usage_manual_edits_and_revocation() {
    if std::env::var("MIGRATION_LEDGER_ISOLATED").as_deref() != Ok("1") {
        return;
    }
    let f = Fixture::new().await;
    let result = std::panic::AssertUnwindSafe(async {
        sqlx::query("INSERT INTO catalog_sites(id,name,entry_url,collected) VALUES('manual_sentinel','手工哨兵','https://sentinel.invalid',true)").execute(&f.pool).await.unwrap();
        f.enable().await;
        f.approve("rollback").await;
        let service = f.service();
        service.step("rollback", 20).await.unwrap();
        let preview = service.rollback_preview("rollback").await.unwrap();
        assert_eq!(
            preview.items.iter().filter(|i| i.reason.is_none()).count(),
            3
        );
        assert_eq!(f.count("catalog_lines").await, 1);
        // 未增加版本的人工停用/编辑也必须被完整状态比较捕获。
        sqlx::query("UPDATE catalog_lines SET model_name='人工编辑'")
            .execute(&f.pool)
            .await
            .unwrap();
        assert_eq!(
            service
                .rollback("rollback", &preview.id, 20)
                .await
                .unwrap_err(),
            Error::Conflict
        );
        let edited = service.rollback_preview("rollback").await.unwrap();
        assert!(edited.items.iter().all(|i| i.reason.is_some()));
        sqlx::query("UPDATE catalog_lines SET model_name=model_key")
            .execute(&f.pool)
            .await
            .unwrap();
        // 外部报价引用阻止撤回，父对象也因仍有依赖保留。
        sqlx::query("INSERT INTO catalog_quotes(line_id) SELECT id FROM catalog_lines")
            .execute(&f.pool)
            .await
            .unwrap();
        let used = service.rollback_preview("rollback").await.unwrap();
        assert!(used.items.iter().all(|i| i.reason.is_some()));
        sqlx::query("DELETE FROM catalog_quotes")
            .execute(&f.pool)
            .await
            .unwrap();
        let ready = service.rollback_preview("rollback").await.unwrap();
        let results = service.rollback("rollback", &ready.id, 20).await.unwrap();
        assert_eq!(results.iter().filter(|i| i.reason.is_none()).count(), 3);
        assert_eq!(f.count("catalog_sites").await, 1);
        assert_eq!(f.count("catalog_groups").await, 0);
        assert_eq!(f.count("catalog_lines").await, 0);
        assert_eq!(
            service
                .receipts("rollback")
                .await
                .unwrap()
                .iter()
                .filter(|r| r.outcome == "applied")
                .count(),
            3
        );
        let again = service.rollback_preview("rollback").await.unwrap();
        service.rollback("rollback", &again.id, 20).await.unwrap();
        f.approve("revoked").await;
        sqlx::query("DELETE FROM access_grants WHERE actor_id=$1")
            .bind(f.actor)
            .execute(&f.pool)
            .await
            .unwrap();
        assert_eq!(
            service.step("revoked", 1).await.unwrap_err(),
            Error::Forbidden
        );
        assert_eq!(f.count("catalog_sites").await, 1);
        let sentinel: (String,bool,i64) = sqlx::query_as("SELECT name,collected,version FROM catalog_sites WHERE id='manual_sentinel'").fetch_one(&f.pool).await.unwrap();
        assert_eq!(sentinel,("手工哨兵".into(),true,1));
    })
    .catch_unwind()
    .await;
    f.cleanup().await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn approved_scope_and_version_drift_never_overwrite_manual_objects() {
    if std::env::var("MIGRATION_LEDGER_ISOLATED").as_deref() != Ok("1") {
        return;
    }
    let f = Fixture::new().await;
    let result = std::panic::AssertUnwindSafe(async {
        f.enable().await;
        let service = f.service();
        let preview = service.preview(INPUT).await.unwrap();
        let line = preview
            .items
            .iter()
            .find(|i| {
                matches!(
                    i.draft,
                    Some(api_manger_catalog::migration::Draft::Line { .. })
                )
            })
            .unwrap();
        let bad = Approval {
            operation_key: "scope".into(),
            preview_id: preview.id,
            approved_item_keys: vec![line.key.clone()],
        };
        assert_eq!(
            service.approve(INPUT, bad).await.unwrap_err(),
            Error::Approval
        );
        f.approve("drift").await;
        service.step("drift", 1).await.unwrap();
        sqlx::query("UPDATE catalog_sites SET version=version+1,collected=true")
            .execute(&f.pool)
            .await
            .unwrap();
        let receipts = service.step("drift", 20).await.unwrap();
        assert!(
            receipts
                .iter()
                .any(|r| r.reason.as_deref() == Some("parent_version_drift"))
        );
        assert_eq!(f.count("catalog_groups").await, 0);
        assert_eq!(service.step("drift", 20).await.unwrap(), receipts);
        let rolled = service.rollback_preview("drift").await.unwrap();
        assert!(rolled.items.iter().all(|i| i.reason.is_some()));
        let other = IsolatedMigration::new(
            f.pool.clone(),
            RequestIdentity::from_cookie(&f.token).unwrap(),
            "different_scope".into(),
        );
        assert!(other.preview(INPUT).await.is_err());
    })
    .catch_unwind()
    .await;
    f.cleanup().await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn explicitly_confirmed_group_tags_apply_once_and_roll_back_in_scope() {
    if std::env::var("MIGRATION_LEDGER_ISOLATED").as_deref() != Ok("1") {
        return;
    }
    let f = Fixture::new().await;
    let result = std::panic::AssertUnwindSafe(async {
        f.enable().await;
        let service = f.service();
        let base_preview = service.preview(INPUT).await.unwrap();
        let base_keys = base_preview
            .items
            .iter()
            .filter(|item| item.draft.is_some() && item.reason.is_none())
            .map(|item| item.key.clone())
            .collect();
        service
            .approve(
                INPUT,
                Approval {
                    operation_key: "base".into(),
                    preview_id: base_preview.id,
                    approved_item_keys: base_keys,
                },
            )
            .await
            .unwrap();
        service.step("base", 20).await.unwrap();

        sqlx::query("INSERT INTO catalog_tags(key,name,category_key) VALUES('migration_codex','Codex','codex')")
            .execute(&f.pool)
            .await
            .unwrap();
        let mut input: Value = serde_json::from_slice(INPUT).unwrap();
        input["review"]["group_tags"] = json!([
            {"instance":"legacy_fixture","group_rate_id":1,"category_key":"codex","stable_tags":["migration_codex"]}
        ]);
        input["sources"][0]["tags"] = json!([{"id":1,"name":"Codex"}]);
        input["review"]["tag_mappings"] =
            json!([{"instance":"legacy_fixture","tag_id":1,"stable_tag":"migration_codex"}]);
        let input = serde_json::to_vec(&input).unwrap();
        let preview = service.preview(&input).await.unwrap();
        let metadata = preview
            .items
            .iter()
            .find(|item| {
                matches!(
                    item.draft,
                    Some(api_manger_catalog::migration::Draft::GroupTags { .. })
                )
            })
            .unwrap();
        let metadata_key = metadata.key.clone();
        assert_eq!(metadata.reason, None);
        let approval = Approval {
            operation_key: "labels".into(),
            preview_id: preview.id,
            approved_item_keys: vec![metadata_key],
        };
        let first = service.approve(&input, approval.clone()).await.unwrap();
        assert_eq!(service.approve(&input, approval).await.unwrap(), first);
        let applied = service.step("labels", 1).await.unwrap();
        assert_eq!(applied.iter().filter(|r| r.outcome == "applied").count(), 1);
        assert_eq!(f.count("catalog_group_tags").await, 1);
        let group_id: String =
            sqlx::query_scalar("SELECT id FROM catalog_groups LIMIT 1")
                .fetch_one(&f.pool)
                .await
                .unwrap();
        let category: Option<String> =
            sqlx::query_scalar("SELECT category_key FROM catalog_groups WHERE id=$1")
                .bind(&group_id)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        assert_eq!(category.as_deref(), Some("codex"));
        let rollback = service.rollback_preview("labels").await.unwrap();
        assert!(rollback.items.iter().any(|item| item.reason.is_none()));
        service.rollback("labels", &rollback.id, 1).await.unwrap();
        assert_eq!(f.count("catalog_group_tags").await, 0);
        let category: Option<String> =
            sqlx::query_scalar("SELECT category_key FROM catalog_groups WHERE id=$1")
                .bind(&group_id)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        assert_eq!(category, None);
    })
    .catch_unwind()
    .await;
    f.cleanup().await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[path = "support/disabled_rules.rs"]
mod disabled_rules;

#[tokio::test]
async fn candidate_catalog_references_preserve_icons_evidence_and_quality_history() {
    if std::env::var("MIGRATION_LEDGER_ISOLATED").as_deref() != Ok("1") {
        return;
    }
    let f = Fixture::new().await;
    let result = std::panic::AssertUnwindSafe(async {
        f.enable().await;
        f.approve("candidate_refs").await;
        let service = f.service();
        let original = service.step("candidate_refs", 20).await.unwrap();
        assert_eq!(original.iter().filter(|r| r.outcome == "applied").count(), 3);
        sqlx::raw_sql(
            "INSERT INTO discovery_icon_cache(sha256,bytes,width,height) VALUES(repeat('a',64),decode('89504e470d0a1a0a','hex'),1,1);
             INSERT INTO catalog_site_icons(site_id,source_id,stable_id,config_version,sha256)
                SELECT id,'manual_fixture','manual_fixture',repeat('a',64),repeat('a',64) FROM catalog_sites;
             INSERT INTO catalog_admin_evidence(group_id,text,actor,source)
                SELECT id,'人工哨兵','fixture','fixture' FROM catalog_groups;",
        ).execute(&f.pool).await.unwrap();
        let mut tx = f.pool.begin().await.unwrap();
        sqlx::query("INSERT INTO quality_targets(line_id,current_version) SELECT id,1 FROM catalog_lines")
            .execute(&mut *tx).await.unwrap();
        sqlx::query("INSERT INTO quality_target_versions(line_id,version,snapshot,expires_at) SELECT id,1,'{}',clock_timestamp()+interval '1 hour' FROM catalog_lines")
            .execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        let preview = service.rollback_preview("candidate_refs").await.unwrap();
        assert_eq!(preview.items.iter().filter(|i| i.object_ref.is_some()).count(), 3);
        assert!(preview.items.iter().filter(|i| i.object_ref.is_some()).all(|i| i.reason.as_deref() == Some("external_use_or_children")));
        let result = service.rollback("candidate_refs", &preview.id, 20).await.unwrap();
        assert!(result.iter().all(|i| i.reason.is_some()));
        for table in ["catalog_sites", "catalog_groups", "catalog_lines", "catalog_site_icons", "catalog_admin_evidence", "quality_targets", "quality_target_versions"] {
            assert_eq!(f.count(table).await, 1, "{table} 必须保留");
        }
        assert_eq!(service.receipts("candidate_refs").await.unwrap(), original);
    }).catch_unwind().await;
    f.cleanup().await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}
