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
                        m.version <= base && (base != 202612060003 || m.version != 202612050002)
                    })
                    .cloned()
                    .collect(),
            );
            old.run(&mut *conn).await.unwrap();
            sqlx::raw_sql("INSERT INTO catalog_sites(id,name,entry_url,collected,authorization_state) VALUES('legacy-site','旧目录','https://legacy.example.test',true,'authorized'); INSERT INTO catalog_groups(id,site_id,upstream_key,name,listed) VALUES('legacy-group','legacy-site','g','旧分组',true); INSERT INTO catalog_lines(id,group_id,model_key,model_name,listed) VALUES('legacy-line','legacy-group','simulation/pass','旧线路',true);")
                .execute(&mut *conn).await.unwrap();
        }
        all.run(&mut *conn).await.unwrap();
        all.run(&mut *conn).await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(count, all.iter().count() as i64);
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
