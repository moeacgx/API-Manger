#![cfg(feature = "postgres-integration")]
use api_manger_catalog::Catalog;
use api_manger_runtime::DatabaseConfig;
use std::borrow::Cow;

#[tokio::test]
async fn empty_and_catalog_only_upgrade_repeat_without_version_collision() {
    let pool = DatabaseConfig::from_env()
        .expect("仅 CI 隔离 PostgreSQL")
        .pool();
    let mut conn = pool.acquire().await.unwrap();
    for base in [
        0,
        202612020002,
        202612030003,
        202612060002,
        202612060003,
        202612060004,
        202612070015,
        202612070016,
        202612070113,
    ] {
        let old_catalog = base != 0;
        let schema = format!(
            "intake_migration_{}_{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap(),
            base
        );
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&mut *conn)
            .await
            .unwrap();
        sqlx::query(&format!("SET search_path TO {schema}"))
            .execute(&mut *conn)
            .await
            .unwrap();
        let all = sqlx::migrate!("../../migrations");
        let versions: std::collections::BTreeSet<_> = all.iter().map(|m| m.version).collect();
        assert_eq!(versions.len(), all.iter().count());
        if old_catalog {
            let mut old = sqlx::migrate!("../../migrations");
            old.migrations = Cow::Owned(
                old.iter()
                    .filter(|m| {
                        m.version <= base
                            && (base != 202612060003 || m.version != 202612050002)
                            // d121070 已应用设置/分类迁移，但还没有质量迁移。
                            && (base != 202612070113 || m.version != 202612070017)
                    })
                    .cloned()
                    .collect(),
            );
            old.run(&mut *conn).await.unwrap();
            if base == 202612070113 {
                let quality_absent: bool = sqlx::query_scalar(
                    "SELECT to_regclass('quality_jobs') IS NULL AND to_regclass('quality_artifacts') IS NULL",
                )
                .fetch_one(&mut *conn)
                .await
                .unwrap();
                assert!(quality_absent, "d121070 起点不能预装新增质量表");
            }
            sqlx::raw_sql("INSERT INTO catalog_sites(id,name,entry_url,collected,authorization_state) VALUES('legacy-site','旧目录','https://legacy.example.test',true,'authorized'); INSERT INTO catalog_groups(id,site_id,upstream_key,name,listed) VALUES('legacy-group','legacy-site','g','旧分组',true); INSERT INTO catalog_lines(id,group_id,model_key,model_name,listed) VALUES('legacy-line','legacy-group','simulation/pass','旧线路',true);")
                .execute(&mut *conn).await.unwrap();
        }
        if base == 202612060004 {
            let mut through_discovery = sqlx::migrate!("../../migrations");
            through_discovery.migrations = Cow::Owned(
                through_discovery
                    .iter()
                    .filter(|m| m.version <= 202612070015)
                    .cloned()
                    .collect(),
            );
            through_discovery.run(&mut *conn).await.unwrap();
            let actor:i64=sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) VALUES('migration_audit','synthetic','administrator') RETURNING id").fetch_one(&mut *conn).await.unwrap();
            for operation in ["discovery_fetch", "discovery_icon"] {
                sqlx::query("INSERT INTO access_business_audit(actor_id,operation,resource_ref,resource_version,result_code,schema_version) VALUES($1,$2,'synthetic-resource',1,'committed',202612070015)")
                    .bind(actor).bind(operation).execute(&mut *conn).await.unwrap();
            }
        }
        all.run(&mut *conn).await.unwrap();
        all.run(&mut *conn).await.unwrap();
        let quality_present: bool = sqlx::query_scalar(
            "SELECT to_regclass('quality_jobs') IS NOT NULL AND to_regclass('quality_artifacts') IS NOT NULL",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert!(quality_present, "空库与所有增量起点都必须创建质量表");
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(count, all.iter().count() as i64);
        let setup_version: String = sqlx::query_scalar("SELECT column_default FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='access_setup_audit' AND column_name='schema_version'")
            .fetch_one(&mut *conn).await.unwrap();
        assert!(setup_version.contains("202612070112"));
        if base == 202612060004 {
            let preserved:i64=sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE operation IN ('discovery_fetch','discovery_icon')").fetch_one(&mut *conn).await.unwrap();
            assert_eq!(preserved, 2, "分类应用迁移必须保留先前写入的发现审计类型");
            let resource_versions: bool = sqlx::query_scalar("SELECT bool_and(resource_version=1 AND result_code='committed' AND schema_version=202612070015 AND resource_ref IS NOT NULL) FROM access_business_audit WHERE operation IN ('discovery_fetch','discovery_icon')")
                .fetch_one(&mut *conn).await.unwrap();
            assert!(resource_versions, "追加设置迁移必须保留既有审计资源和版本");
            let actor: i64 =
                sqlx::query_scalar("SELECT id FROM access_users WHERE login='migration_audit'")
                    .fetch_one(&mut *conn)
                    .await
                    .unwrap();
            sqlx::query("INSERT INTO access_business_audit(actor_id,operation,resource_ref,resource_version,result_code,schema_version) VALUES($1,'taxonomy_write','synthetic-rule',2,'committed',202612070016)").bind(actor).execute(&mut *conn).await.unwrap();
            let total: i64 =
                sqlx::query_scalar("SELECT count(*) FROM access_business_audit WHERE actor_id=$1")
                    .bind(actor)
                    .fetch_one(&mut *conn)
                    .await
                    .unwrap();
            assert_eq!(total, 3);
        }
        let (scope, total) = Catalog::intake_scope_on(&mut conn).await.unwrap();
        assert_eq!(total, i64::from(old_catalog));
        let candidates = Catalog::intake_page_on(&mut conn, None, 1, Some(&scope))
            .await
            .unwrap();
        assert_eq!(candidates.len(), usize::from(old_catalog));
        if old_catalog {
            assert_eq!(candidates[0].line_id, "legacy-line");
        }
        sqlx::query("SET search_path TO public")
            .execute(&mut *conn)
            .await
            .unwrap();
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    drop(conn);
    api_manger_runtime::close_pool(&pool).await.unwrap();
}
