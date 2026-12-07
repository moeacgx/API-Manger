//! 只由隔离工作流编译；没有 HTTP 入口，密码仅从本次作业环境读取。
use api_manger_access::{Access, Secret, postgres::PostgresStore};
use api_manger_catalog::{Catalog, Classification, CreateSite, CreateTag, domain::QuoteInput};
use api_manger_intake::{Intake, postgres::UpdateRule};
#[tokio::main]
async fn main() -> std::process::ExitCode {
    if run().await.is_err() {
        eprintln!("隔离种子操作失败");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
async fn run() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("M2_ISOLATED_FIXTURE").as_deref() != Ok("1") {
        return Err("仅隔离作业".into());
    }
    let db = std::env::var("DATABASE_URL")?;
    if url::Url::parse(&db)?.path() != "/m2_fixture" {
        return Err("数据库不匹配".into());
    }
    let pool = api_manger_runtime::DatabaseConfig::parse(&db)?.pool();
    let mode = std::env::args().nth(1).unwrap_or_else(|| "seed".into());
    if mode == "expire" {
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
