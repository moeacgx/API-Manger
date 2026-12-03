use super::*;
use api_manger_intake::{Intake, postgres::UpdateRule};
use api_manger_migration_apply::{RegisteredGroup, RegisteredGroups};
use sqlx::{PgConnection, Row};
use std::{future::Future, pin::Pin, sync::Arc};
const RULE_INPUT: &[u8] = include_bytes!("../../fixtures/reviewed-rule.json");

struct FixtureGroups;
impl RegisteredGroups for FixtureGroups {
    fn lookup<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        target: &'a str,
        group: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<RegisteredGroup>, Error>> + Send + 'a>> {
        Box::pin(async move {
            let row=sqlx::query("SELECT * FROM fixture_registered_groups WHERE target_key=$1 AND group_key=$2 FOR SHARE")
                .bind(target).bind(group).fetch_optional(conn).await?;
            row.map(|r| {
                Ok(RegisteredGroup {
                    instance_id: r.try_get("instance_id")?,
                    target_key: r.try_get("target_key")?,
                    group_key: r.try_get("group_key")?,
                    catalog_group_id: r.try_get("catalog_group_id")?,
                    version: r.try_get("version")?,
                    enabled: r.try_get("enabled")?,
                    origin: r.try_get("origin")?,
                })
            })
            .transpose()
        })
    }
}
impl Fixture {
    fn rule_service(&self) -> IsolatedMigration {
        self.service()
            .with_registered_groups(Arc::new(FixtureGroups))
    }
    async fn rule_setup(&self) {
        self.enable().await;
        // 测试专属注册表仅存在于本合成 schema，生产无此表或实现。
        sqlx::raw_sql("CREATE TABLE fixture_registered_groups(instance_id bigint NOT NULL,target_key text NOT NULL,group_key text NOT NULL,catalog_group_id text NOT NULL,version bigint NOT NULL,enabled boolean NOT NULL,origin text NOT NULL,PRIMARY KEY(target_key,group_key)); INSERT INTO access_grants(actor_id,instance_id,permission) SELECT actor_id,instance_id,'read' FROM access_grants WHERE permission='configure'; INSERT INTO access_instance_targets(stable_key,instance_id) SELECT 'target_fixture',instance_id FROM legacy_migration_controls; INSERT INTO catalog_sites(id,name,entry_url) VALUES('review_site','人工目录哨兵','https://review.invalid'); INSERT INTO catalog_groups(id,site_id,upstream_key,name,category_key) VALUES('confirmed_group','review_site','exact_group','已确认分组','codex'); INSERT INTO catalog_tags(key,name,category_key) VALUES('codex','Codex','codex'); INSERT INTO catalog_group_tags VALUES('confirmed_group','codex'); INSERT INTO fixture_registered_groups SELECT instance_id,'target_fixture','registered_group','confirmed_group',1,true,'https://target.invalid' FROM legacy_migration_controls;").execute(&self.pool).await.unwrap();
        let v: Value = serde_json::from_slice(RULE_INPUT).unwrap();
        sqlx::query(
            "INSERT INTO intake_plans(key,version,spec) VALUES('reviewed_simulation',1,$1)",
        )
        .bind(&v["review"]["rules"][0]["spec"]["plan"])
        .execute(&self.pool)
        .await
        .unwrap();
    }
    async fn rule_approval(&self, input: &[u8], operation: &str) -> Approval {
        let p = self.rule_service().preview(input).await.unwrap();
        let row = p.items.iter().find(|i| i.rule.is_some()).unwrap();
        assert_eq!(row.reason, None);
        Approval {
            operation_key: operation.into(),
            preview_id: p.id,
            approved_item_keys: vec![row.key.clone()],
        }
    }
    async fn business_snapshot(&self) -> Value {
        sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(r)) FROM intake_rules r),(SELECT jsonb_agg(to_jsonb(v)) FROM intake_rule_versions v),(SELECT jsonb_agg(to_jsonb(b)) FROM legacy_migration_batches b),(SELECT jsonb_agg(to_jsonb(r)) FROM legacy_migration_receipts r),(SELECT jsonb_agg(to_jsonb(a)) FROM access_business_audit a),(SELECT jsonb_agg(to_jsonb(g)) FROM catalog_groups g))")
            .fetch_one(&self.pool).await.unwrap()
    }
}

#[tokio::test]
async fn disabled_rule_atomic_replay_duplicate_identity_and_tombstone() {
    if std::env::var("MIGRATION_LEDGER_ISOLATED").as_deref() != Ok("1") {
        return;
    }
    let f = Fixture::new().await;
    let result=std::panic::AssertUnwindSafe(async {
        f.rule_setup().await;
        let service=f.rule_service();
        let before=f.business_snapshot().await;
        let approval=f.rule_approval(RULE_INPUT,"rule_batch").await;
        assert_eq!(f.business_snapshot().await,before,"预演不能写业务/账本/审计");
        let first=service.approve(RULE_INPUT,approval.clone()).await.unwrap();
        assert_eq!(first,service.approve(RULE_INPUT,approval.clone()).await.unwrap());
        // 在业务规则写后使回执失败，必须回滚规则、范围和审计。
        sqlx::raw_sql("CREATE FUNCTION rule_receipt_failure() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.outcome='applied' THEN RAISE EXCEPTION 'fixture'; END IF; RETURN NEW; END; $$; CREATE TRIGGER rule_receipt_failure BEFORE UPDATE ON legacy_migration_receipts FOR EACH ROW EXECUTE FUNCTION rule_receipt_failure();").execute(&f.pool).await.unwrap();
        assert_eq!(service.step("rule_batch",1).await.unwrap_err(),Error::Database);
        assert_eq!(f.count("intake_rules").await,0);
        assert_eq!(f.count("intake_rule_scopes").await,0);
        assert_eq!(f.count("access_business_audit").await,0);
        assert_eq!(service.receipts("rule_batch").await.unwrap(),first);
        sqlx::query("DROP TRIGGER rule_receipt_failure ON legacy_migration_receipts").execute(&f.pool).await.unwrap();
        let receipts=f.rule_service().step("rule_batch",1).await.unwrap();
        assert_eq!(receipts[0].outcome,"applied");
        assert_eq!(service.approve(RULE_INPUT,approval.clone()).await.unwrap(),receipts);
        assert_eq!(service.step("rule_batch",1).await.unwrap(),receipts);
        assert_eq!(f.count("intake_rules").await,1);
        assert_eq!(f.count("intake_jobs").await,0);
        assert_eq!(f.count("intake_executions").await,0);
        let intake=Intake::authorized(f.pool.clone(),RequestIdentity::from_cookie(&f.token).unwrap());
        let rules=intake.rules().await.unwrap();
        assert_eq!(rules.len(),1);
        assert!(!rules[0].spec.enabled && !rules[0].spec.allow_suggested_tags);
        assert_eq!(rules[0].spec.target.instance_id,"target_fixture");
        assert_eq!(rules[0].spec.target.group_id,"registered_group");
        let mut changed:Value=serde_json::from_slice(RULE_INPUT).unwrap();
        changed["review"]["rules"][0]["spec"]["max_multiplier"]=json!("3");
        assert_eq!(service.approve(&serde_json::to_vec(&changed).unwrap(),approval).await.unwrap_err(),Error::Conflict);
        let p=service.preview(RULE_INPUT).await.unwrap();
        let row=p.items.iter().find(|i|i.rule.is_some()).unwrap();
        assert_eq!(row.reason.as_deref(),Some("rule_identity_already_exists"));
        assert_eq!(service.approve(RULE_INPUT,Approval{operation_key:"other".into(),preview_id:p.id,approved_item_keys:vec![row.key.clone()]}).await.unwrap_err(),Error::Approval);
        sqlx::query("UPDATE fixture_registered_groups SET version=2").execute(&f.pool).await.unwrap();
        let blocked=service.rollback_preview("rule_batch").await.unwrap();
        assert_eq!(blocked.items[0].reason.as_deref(),Some("registration_disabled_or_version_changed"));
        assert_eq!(service.rollback("rule_batch",&blocked.id,1).await.unwrap()[0].reason,blocked.items[0].reason);
        assert_eq!(f.count("intake_rule_versions").await,1);
        sqlx::query("UPDATE fixture_registered_groups SET version=1").execute(&f.pool).await.unwrap();
        let p=service.rollback_preview("rule_batch").await.unwrap();
        let rb=service.rollback("rule_batch",&p.id,1).await.unwrap();
        assert_eq!(rb[0].reason,None);
        assert_eq!(f.count("intake_rules").await,1);
        assert_eq!(f.count("intake_rule_versions").await,2);
        assert_eq!(f.count("intake_rule_scopes").await,2);
        assert_eq!(f.count("access_business_audit").await,2);
        assert!(intake.rules().await.unwrap().is_empty());
        assert_eq!(service.receipts("rule_batch").await.unwrap(),receipts);
        assert!(service.preview(RULE_INPUT).await.unwrap().items.iter().any(|i|i.reason.as_deref()==Some("rule_identity_already_exists")));
    }).catch_unwind().await;
    f.cleanup().await;
    if let Err(p) = result {
        std::panic::resume_unwind(p)
    }
}

#[tokio::test]
async fn disabled_rule_registration_tag_plan_and_permission_fences() {
    if std::env::var("MIGRATION_LEDGER_ISOLATED").as_deref() != Ok("1") {
        return;
    }
    let f = Fixture::new().await;
    let result=std::panic::AssertUnwindSafe(async {
        f.rule_setup().await;
        let default=f.service().preview(RULE_INPUT).await.unwrap();
        assert!(default.items.iter().any(|i|i.reason.as_deref()==Some("registered_group_lookup_unavailable")));
        let service=f.rule_service();
        // 即便管理员获准两个实例，也不能用本迁移作用域写另一个实例。
        sqlx::raw_sql("INSERT INTO access_instances(display_name) VALUES('other'); INSERT INTO access_instance_targets(stable_key,instance_id) SELECT 'other_target',id FROM access_instances WHERE display_name='other'; INSERT INTO access_grants(actor_id,instance_id,permission) SELECT actor_id,i.id,'configure' FROM access_grants g CROSS JOIN access_instances i WHERE i.display_name='other' LIMIT 1;").execute(&f.pool).await.unwrap();
        let mut other:Value=serde_json::from_slice(RULE_INPUT).unwrap();
        other["review"]["rules"][0]["spec"]["target"]["instance_id"]=json!("other_target");
        let before=f.business_snapshot().await;
        assert_eq!(service.preview(&serde_json::to_vec(&other).unwrap()).await.unwrap_err(),Error::Forbidden);
        assert_eq!(f.business_snapshot().await,before);
        let stale=f.rule_approval(RULE_INPUT,"stale_approval").await;
        sqlx::query("UPDATE catalog_tags SET description='changed after preview'").execute(&f.pool).await.unwrap();
        let before=f.business_snapshot().await;
        assert_eq!(service.approve(RULE_INPUT,stale).await.unwrap_err(),Error::Conflict);
        assert_eq!(f.business_snapshot().await,before);
        sqlx::query("UPDATE catalog_tags SET description=''").execute(&f.pool).await.unwrap();
        for (operation,sql,restore) in [
            ("registration", "UPDATE fixture_registered_groups SET version=2", "UPDATE fixture_registered_groups SET version=1"),
            ("disabled", "UPDATE fixture_registered_groups SET enabled=false", "UPDATE fixture_registered_groups SET enabled=true"),
            ("tag", "UPDATE catalog_tags SET active=false", "UPDATE catalog_tags SET active=true"),
            ("tag_content", "UPDATE catalog_tags SET description='changed'", "UPDATE catalog_tags SET description=''"),
            ("confirmation", "DELETE FROM catalog_group_tags", "INSERT INTO catalog_group_tags VALUES('confirmed_group','codex')"),
            ("registry_scope", "UPDATE fixture_registered_groups SET instance_id=(SELECT id FROM access_instances WHERE display_name='other')", "UPDATE fixture_registered_groups SET instance_id=(SELECT instance_id FROM legacy_migration_controls)"),
        ] {
            let a=f.rule_approval(RULE_INPUT,operation).await;
            let original=service.approve(RULE_INPUT,a.clone()).await.unwrap();
            sqlx::query(sql).execute(&f.pool).await.unwrap();
            assert_eq!(service.approve(RULE_INPUT,a).await.unwrap(),original,"同键只读取原回执");
            let receipts=service.step(operation,1).await.unwrap();
            assert_eq!(receipts[0].outcome,"conflict","{operation}");
            assert_eq!(f.count("intake_rules").await,0);
            sqlx::query(restore).execute(&f.pool).await.unwrap();
        }
        let mut missing:Value=serde_json::from_slice(RULE_INPUT).unwrap();
        missing["review"]["rules"][0]["spec"]["target"]["group_id"]=json!("unknown_group");
        assert!(service.preview(&serde_json::to_vec(&missing).unwrap()).await.unwrap().items.iter().any(|i|i.reason.as_deref()==Some("registered_group_missing")));
        let mut changed:Value=serde_json::from_slice(RULE_INPUT).unwrap();
        changed["review"]["rules"][0]["spec"]["plan"]["rounds"]=json!(2);
        let p=service.preview(&serde_json::to_vec(&changed).unwrap()).await.unwrap();
        assert!(p.items.iter().any(|i|i.reason.as_deref()==Some("simulation_plan_missing_or_conflicting")));
        let a=f.rule_approval(RULE_INPUT,"disabled_instance").await;
        service.approve(RULE_INPUT,a).await.unwrap();
        sqlx::query("UPDATE access_instances SET enabled=false WHERE id=(SELECT instance_id FROM legacy_migration_controls)").execute(&f.pool).await.unwrap();
        let before=f.business_snapshot().await;
        assert_eq!(service.step("disabled_instance",1).await.unwrap_err(),Error::Forbidden);
        assert_eq!(f.business_snapshot().await,before);
        sqlx::query("UPDATE access_instances SET enabled=true WHERE id=(SELECT instance_id FROM legacy_migration_controls)").execute(&f.pool).await.unwrap();
        let a=f.rule_approval(RULE_INPUT,"revoked_rule").await;
        service.approve(RULE_INPUT,a).await.unwrap();
        sqlx::query("DELETE FROM access_grants WHERE actor_id=$1").bind(f.actor).execute(&f.pool).await.unwrap();
        let before=f.business_snapshot().await;
        assert_eq!(service.step("revoked_rule",1).await.unwrap_err(),Error::Forbidden);
        assert_eq!(f.business_snapshot().await,before);
        assert_eq!(f.count("intake_jobs").await,0);
    }).catch_unwind().await;
    f.cleanup().await;
    if let Err(p) = result {
        std::panic::resume_unwind(p)
    }
}

#[tokio::test]
async fn disabled_rule_rollback_refuses_edits_uses_and_manual_identity() {
    if std::env::var("MIGRATION_LEDGER_ISOLATED").as_deref() != Ok("1") {
        return;
    }
    let f = Fixture::new().await;
    let result=std::panic::AssertUnwindSafe(async {
        f.rule_setup().await;
        let service=f.rule_service();
        let a=f.rule_approval(RULE_INPUT,"rb_rule").await;
        service.approve(RULE_INPUT,a).await.unwrap();
        let r=service.step("rb_rule",1).await.unwrap();
        let id=r[0].object_ref.as_ref().unwrap();
        // 使用回执存在时保留，不能删除历史。
        sqlx::query("INSERT INTO intake_executions(request_key,rule_id,rule_version,catalog_snapshot,total) VALUES('used',$1,1,'fixture',0)").bind(id).execute(&f.pool).await.unwrap();
        let p=service.rollback_preview("rb_rule").await.unwrap();
        assert_eq!(p.items[0].reason.as_deref(),Some("rule_used"));
        let rb=service.rollback("rb_rule",&p.id,1).await.unwrap();
        assert_eq!(rb[0].reason.as_deref(),Some("rule_used"));
        let intake=Intake::authorized(f.pool.clone(),RequestIdentity::from_cookie(&f.token).unwrap());
        sqlx::query("INSERT INTO catalog_lines(id,group_id,model_key,model_name) VALUES('used_line','confirmed_group','model','model')").execute(&f.pool).await.unwrap();
        sqlx::query("INSERT INTO intake_jobs(dedupe_key,source,rule_id,rule_version,site_id,line_id,status,payload) VALUES('used_job','rule',$1,1,'review_site','used_line','queued','{}')").bind(id).execute(&f.pool).await.unwrap();
        assert_eq!(service.rollback_preview("rb_rule").await.unwrap().items[0].reason.as_deref(),Some("rule_used"));
        let mut spec=intake.rule(id).await.unwrap().spec;
        spec.name="管理员修改".into();
        intake.update(id,UpdateRule{expected_version:1,rule:spec.clone()}).await.unwrap();
        let p=service.rollback_preview("rb_rule").await.unwrap();
        assert_eq!(p.items[0].reason.as_deref(),Some("rule_edited_or_not_disabled"));
        assert_eq!(intake.rule(id).await.unwrap().spec.name,"管理员修改");
        // 同名手工规则单独存在且从未被迁移账本认领。
        let manual=intake.create(spec).await.unwrap();
        service.rollback("rb_rule",&p.id,1).await.unwrap();
        assert_eq!(intake.rule(&manual.id).await.unwrap().version,1);
        assert_eq!(f.count("intake_rules").await,2);
        // 相同稳定身份若已由手工建立，即使内容相同也不能制造本批所有权。
        let mut input:Value=serde_json::from_slice(RULE_INPUT).unwrap();
        input["sources"][0]["rules"][0]["id"]=json!(22);
        input["sources"][0]["destinations"][0]["rule_id"]=json!(22);
        input["review"]["rules"][0]["rule_id"]=json!(22);
        let input=serde_json::to_vec(&input).unwrap();
        let plan=api_manger_migration_apply::prepare(&input,"legacy_fixture").unwrap();
        let draft=plan.items.iter().find_map(|item|item.rule.as_ref()).unwrap();
        let mut tx=f.pool.begin().await.unwrap();
        sqlx::query("INSERT INTO intake_rules(id) VALUES($1)").bind(&draft.id).execute(&mut *tx).await.unwrap();
        sqlx::query("INSERT INTO intake_rule_versions(rule_id,version,spec) VALUES($1,1,$2)")
            .bind(&draft.id).bind(json!(draft.reviewed.spec)).execute(&mut *tx).await.unwrap();
        sqlx::query("INSERT INTO intake_rule_scopes(rule_id,rule_version,instance_id) SELECT $1,1,instance_id FROM legacy_migration_controls")
            .bind(&draft.id).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        let before=f.business_snapshot().await;
        let p=service.preview(&input).await.unwrap();
        let item=p.items.iter().find(|item|item.rule.is_some()).unwrap();
        assert_eq!(item.reason.as_deref(),Some("rule_identity_already_exists"));
        assert_eq!(service.approve(&input,Approval{operation_key:"manual_collision".into(),preview_id:p.id,approved_item_keys:vec![item.key.clone()]}).await.unwrap_err(),Error::Approval);
        assert_eq!(f.business_snapshot().await,before);
    }).catch_unwind().await;
    f.cleanup().await;
    if let Err(p) = result {
        std::panic::resume_unwind(p)
    }
}
