//! 只由隔离工作流编译；没有 HTTP 入口，密码仅从本次作业环境读取。
use api_manger_access::{Access, Secret, postgres::PostgresStore};
use api_manger_catalog::{Catalog, Classification, CreateSite, CreateTag, domain::QuoteInput};
use api_manger_intake::{Intake, postgres::UpdateRule};
mod credential_fixture;
#[path = "credential_fixture/seed.rs"]
mod credential_modes;
#[tokio::main]
async fn main() -> std::process::ExitCode {
    if std::env::args()
        .nth(1)
        .as_deref()
        .is_some_and(credential_modes::is_mode)
    {
        std::panic::set_hook(Box::new(|_| eprintln!("隔离种子操作失败")));
    }
    if run().await.is_err() {
        eprintln!("隔离种子操作失败");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "seed".into());
    if credential_modes::is_mode(&mode) {
        if std::env::args_os().len() != 2 {
            return Err(credential_fixture::FAILURE.into());
        }
        return credential_modes::run(&mode).await.map_err(Into::into);
    }
    if std::env::var("M2_ISOLATED_FIXTURE").as_deref() != Ok("1") {
        return Err("仅隔离作业".into());
    }
    let db = std::env::var("DATABASE_URL")?;
    let parsed = url::Url::parse(&db)?;
    if parsed.path() != "/m2_fixture" || parsed.host_str() != Some("127.0.0.1") {
        return Err("数据库不匹配".into());
    }
    let pool = api_manger_runtime::DatabaseConfig::parse(&db)?.pool();
    if mode == "approval-proof" {
        // 只读计数用于证明回放没有创建第二任务；只输出数量，不输出会话或请求正文。
        let proof: serde_json::Value = sqlx::query_scalar("SELECT jsonb_build_object('tasks',(SELECT count(*) FROM intake_binding_tasks),'versions',(SELECT count(*) FROM intake_approval_versions),'intents',(SELECT count(*) FROM downstream_binding_intents))")
            .fetch_one(&pool).await?;
        println!("{proof}");
    } else if mode == "expire" {
        sqlx::query("UPDATE catalog_sites SET authorization_state='expired',version=version+1 WHERE entry_url='https://m2-fixture.example.test'").execute(&pool).await?;
    } else if mode == "revoke" {
        sqlx::query("UPDATE access_users SET enabled=false WHERE login='m2_admin'")
            .execute(&pool)
            .await?;
    } else if mode == "restore" {
        sqlx::query("UPDATE access_users SET enabled=true,session_version=session_version+1 WHERE login='m2_admin'").execute(&pool).await?;
    } else if mode == "seed" {
        let access = Access::new(PostgresStore::new(pool.clone()));
        let actor = access
            .initialize(
                "m2_admin",
                Secret::new(std::env::var("M2_FIXTURE_PASSWORD")?),
            )
            .await
            .map_err(|_| "初始化失败")?;
        sqlx::query("INSERT INTO access_users(login,password_hash,role) SELECT 'm2_reader',password_hash,'reader' FROM access_users WHERE id=$1").bind(actor).execute(&pool).await?;
        let instance: i64 = sqlx::query_scalar(
            "INSERT INTO access_instances(display_name) VALUES('隔离模拟实例') RETURNING id",
        )
        .fetch_one(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO access_instance_targets(stable_key,instance_id) VALUES('m2-fixture',$1)",
        )
        .bind(instance)
        .execute(&pool)
        .await?;
        sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) SELECT id,$1,p FROM access_users CROSS JOIN unnest(ARRAY['read','configure']) p").bind(instance).execute(&pool).await?;
        // 仅本次隔离实例允许管理员审批；读角色不获得审批或凭据操作能力。
        sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'approve_bind')")
            .bind(actor).bind(instance).execute(&pool).await?;
        sqlx::query("INSERT INTO downstream_simulation_targets(instance_id,stable_key,group_id,enabled,allow_bind) VALUES($1,'m2-fixture','no-downstream',true,true)")
            .bind(instance).execute(&pool).await?;
        // 只登记合成读取范围，不写账单、观测或调用采集器；空证据必须保持未知。
        let rule = api_manger_finance::BillingRule {
            version: api_manger_finance::Version {
                id: "m2-rule".into(),
                revision: 1,
            },
            model: "simulation/pass".into(),
            purpose: "chat".into(),
            unit: api_manger_finance::Unit::MillionTokens,
            valid: api_manger_finance::Window {
                start: 100,
                end: 200,
            },
            estimated: vec![api_manger_finance::Rate {
                component: api_manger_finance::Component::InputMiss,
                price: api_manger_finance::Money {
                    amount: "1".parse()?,
                    currency: Some("CNY".into()),
                    fx: None,
                },
            }],
            reference: vec![],
        };
        sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) VALUES('m2-fixture',$1,'m2-ledger','m2-channel','no-downstream','simulation/pass','simulation/pass','chat',1,'million_tokens','CNY',100,200,1,'synthetic',3600,$2)")
            .bind(instance).bind(serde_json::to_value(vec![rule])?).execute(&pool).await?;
        for side in ["downstream", "upstream"] {
            sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES('m2-fixture','m2-no-observations',$1)")
                .bind(side).execute(&pool).await?;
        }
        // 两个方向共用同一来源；只登记授权栅栏，不产生账单或观测证据。
        sqlx::query("INSERT INTO finance_ledger_source_fences(source_namespace,instance_id,binding_generation,authorized) VALUES('m2-no-observations','m2-ledger',1,true)")
            .execute(&pool).await?;
        sqlx::query("INSERT INTO traffic_history_targets(target_key,instance_id,ledger_instance_id,channel_id,group_code,requested_model,upstream_model,binding_generation,source_ref,registration_revision,bucket_level,bucket_seconds,max_age_seconds,enabled) VALUES('m2-fixture',$1,'m2-ledger',7,'no-downstream','simulation/pass','simulation/pass',1,'m2-no-observations',1,'5m',300,600,true)")
            .bind(instance).execute(&pool).await?;
        let catalog = Catalog::new(pool.clone());
        let site = catalog
            .create_site(CreateSite {
                name: "隔离验收站".into(),
                entry_url: "https://m2-fixture.example.test".into(),
            })
            .await
            .map_err(|_| "站点失败")?;
        catalog
            .fixture_authorize(&site.id)
            .await
            .map_err(|_| "授权失败")?;
        // 首页只读取当前管理员收藏的合成站点，沿用正式集成夹具的精确归属。
        sqlx::query("INSERT INTO catalog_favorites(actor_id,site_id) VALUES($1,$2)")
            .bind(actor)
            .bind(&site.id)
            .execute(&pool)
            .await?;
        catalog
            .create_tag(CreateTag {
                key: "m2_fixture".into(),
                name: "隔离标签".into(),
                category_key: "codex".into(),
                description: String::new(),
                match_prompt: String::new(),
                exclude_prompt: String::new(),
            })
            .await
            .map_err(|_| "标签失败")?;
        let group = catalog
            .insert_group(&site.id, "same-group", "同一上游分组", "模拟", true)
            .await
            .map_err(|_| "分组失败")?;
        catalog
            .classify(
                &group,
                1,
                Classification {
                    category_key: Some("codex".into()),
                    tag_keys: vec!["m2_fixture".into()],
                },
            )
            .await
            .map_err(|_| "分类失败")?;
        for (key, name, nominal) in [
            ("simulation/pass", "首模型通过", "2"),
            ("simulation/expensive", "超价排除", "4"),
            ("simulation/fail", "尾模型失败", "2"),
        ] {
            let line = catalog
                .insert_line(&group, key, name, true)
                .await
                .map_err(|_| "模型失败")?;
            let quote = QuoteInput {
                nominal_multiplier: Some(nominal.parse()?),
                paid_cny: Some("1".parse()?),
                credited_usd: Some("10".parse()?),
                already_effective: false,
                currency: Some("CNY".into()),
                billing_unit: Some("token_reference".into()),
                checked_at: Some(chrono::Utc::now()),
                valid_until: Some(chrono::Utc::now() + chrono::Duration::hours(1)),
            };
            catalog
                .add_quote(&line, 1, quote)
                .await
                .map_err(|_| "报价失败")?;
        }
        let token = access
            .login(
                "m2_admin",
                Secret::new(std::env::var("M2_FIXTURE_PASSWORD")?),
            )
            .await
            .map_err(|_| "种子会话失败")?;
        let intake = Intake::authorized(
            pool.clone(),
            api_manger_access::authorization::RequestIdentity::from_cookie(token.as_str())
                .map_err(|_| "身份失败")?,
        );
        let spec = serde_json::from_value(
            serde_json::json!({"name":"隔离验收规则","tag_keys":["m2_fixture"],"match_mode":"any","max_multiplier":"0.25","plan":{"key":"m2_ci","version":1,"executor":"deterministic_simulation","rounds":3,"checks":["availability","text_authenticity"]},"target":{"instance_id":"m2-fixture","group_id":"no-downstream"}}),
        )?;
        let mut rule = intake.create(spec).await.map_err(|_| "规则失败")?;
        rule.spec.enabled = true;
        intake
            .update(
                &rule.id,
                UpdateRule {
                    expected_version: 1,
                    rule: rule.spec,
                },
            )
            .await
            .map_err(|_| "启用失败")?;
        access
            .logout(token.as_str())
            .await
            .map_err(|_| "种子退出失败")?;
    } else {
        return Err("未知种子操作".into());
    }
    pool.close().await;
    Ok(())
}
