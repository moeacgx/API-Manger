use super::*;
use api_manger_runtime::DatabaseConfig;
#[cfg(feature = "postgres-integration")]
use axum::body::to_bytes;
use axum::http::Request;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn request(app: &Router, method: &str, path: &str, input: Option<Value>) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", "Bearer classification-test-token")
                .header("content-type", "application/json")
                .body(input.map_or_else(Body::empty, |v| Body::from(v.to_string())))
                .unwrap(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn classification_rejects_missing_or_invalid_fields_before_database_access() {
    let pool = DatabaseConfig::parse("postgres://test:test@127.0.0.1/unused")
        .unwrap()
        .pool();
    pool.close().await;
    let app = router_with_admin(pool, Some(Arc::from("classification-test-token")));
    for input in [
        json!({"category_key":"codex", "tag_keys":[]}),
        json!({"expected_version":1, "tag_keys":[]}),
        json!({"expected_version":null, "category_key":"codex", "tag_keys":[]}),
        json!({"expected_version":0, "category_key":"codex", "tag_keys":[]}),
        json!({"expected_version":-1, "category_key":"codex", "tag_keys":[]}),
        json!({"expected_version":1.5, "category_key":"codex", "tag_keys":[]}),
        json!({"expected_version":"1", "category_key":"codex", "tag_keys":[]}),
        json!({"expected_version":9223372036854775808_u64, "category_key":"codex", "tag_keys":[]}),
        json!({"expected_version":1, "category_key":null, "tag_keys":["codex_plus"]}),
        json!({"expected_version":1, "category_key":"", "tag_keys":[]}),
        json!({"expected_version":1, "category_key":"Codex", "tag_keys":[]}),
        json!({"expected_version":1, "category_key":123, "tag_keys":[]}),
        json!({"expected_version":1, "category_key":"codex"}),
        json!({"expected_version":1, "category_key":"codex", "tag_keys":null}),
        json!({"expected_version":1, "category_key":"codex", "tag_keys":["Bad-key"]}),
        json!({"expected_version":1, "category_key":"codex", "tag_keys":[], "extra":true}),
    ] {
        let response = request(
            &app,
            "PUT",
            "/api/v1/catalog/groups/absent/classification",
            Some(input.clone()),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{input}"
        );
    }
}

#[test]
fn classification_accepts_explicit_pending_but_requires_category_field() {
    assert!(
        serde_json::from_value::<ClassificationInput>(json!({
            "expected_version":1, "category_key":null, "tag_keys":[]
        }))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<ClassificationInput>(json!({
            "expected_version":1, "tag_keys":[]
        }))
        .is_err()
    );
}

#[cfg(feature = "postgres-integration")]
mod postgres {
    use super::*;
    use api_manger_catalog::{CreateTag, Snapshot};
    use chrono::Utc;

    async fn read_json(response: Response) -> Value {
        let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn detail(app: &Router, site_id: &str) -> Value {
        let response = request(
            app,
            "GET",
            &format!("/api/v1/catalog/sites/{site_id}"),
            None,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        read_json(response).await
    }

    async fn save(app: &Router, group: &str, input: Value, status: StatusCode) -> Value {
        let response = request(
            app,
            "PUT",
            &format!("/api/v1/catalog/groups/{group}/classification"),
            Some(input),
        )
        .await;
        assert_eq!(response.status(), status);
        if status == StatusCode::OK
            || status == StatusCode::CONFLICT
            || status == StatusCode::NOT_FOUND
        {
            read_json(response).await
        } else {
            Value::Null
        }
    }

    struct Fixture {
        admin_pool: PgPool,
        schema: String,
        pool: PgPool,
        catalog: Catalog,
        app: Router,
        site: String,
        group: String,
        tag: String,
        other_tag: String,
    }

    impl Fixture {
        async fn new() -> Self {
            let admin_pool = DatabaseConfig::from_env()
                .expect("CI 必须提供隔离 PostgreSQL")
                .pool();
            let schema = format!(
                "classification_fixture_{}",
                Utc::now().timestamp_nanos_opt().unwrap()
            );
            sqlx::query(&format!("CREATE SCHEMA {schema}"))
                .execute(&admin_pool)
                .await
                .unwrap();
            let path = schema.clone();
            let pool = sqlx::postgres::PgPoolOptions::new()
                .max_connections(5)
                .after_connect(move |connection, _| {
                    let command = format!("SET search_path TO {path}");
                    Box::pin(async move {
                        sqlx::query(&command).execute(connection).await?;
                        Ok(())
                    })
                })
                .connect_with(admin_pool.connect_options().as_ref().clone())
                .await
                .unwrap();
            sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
            let catalog = Catalog::new(pool.clone());
            let marker = format!(
                "classification{}",
                Utc::now().timestamp_nanos_opt().unwrap()
            );
            let receipt = catalog
                .record_snapshot(Snapshot {
                    source: marker.clone(),
                    stable_id: "site".into(),
                    revision_key: "1".into(),
                    name: "人工分类夹具".into(),
                    entry_url: format!("https://{marker}.example.test"),
                    source_url: "https://source.example.test/original".into(),
                    captured_at: Utc::now(),
                    ambiguous: false,
                    payload: json!({"upstream":"原站声明"}),
                })
                .await
                .unwrap();
            let group = catalog
                .insert_group(
                    &receipt.site_id,
                    "upstream_stable_key",
                    "上游原名",
                    "上游原始说明",
                    true,
                )
                .await
                .unwrap();
            let mut keys = Vec::new();
            for category in ["codex", "claude"] {
                let tag = catalog
                    .create_tag(CreateTag {
                        key: format!("{marker}_{category}"),
                        name: category.into(),
                        category_key: category.into(),
                        description: String::new(),
                        match_prompt: String::new(),
                        exclude_prompt: String::new(),
                    })
                    .await
                    .unwrap();
                keys.push(tag.key);
            }
            let app = router_with_admin(pool.clone(), Some(Arc::from("classification-test-token")));
            Self {
                admin_pool,
                schema,
                pool,
                catalog,
                app,
                site: receipt.site_id,
                group,
                tag: keys[0].clone(),
                other_tag: keys[1].clone(),
            }
        }

        async fn cleanup(self) {
            api_manger_runtime::close_pool(&self.pool).await.unwrap();
            assert!(
                self.schema.starts_with("classification_fixture_")
                    && self.schema[23..].chars().all(|c| c.is_ascii_digit())
            );
            sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
                .execute(&self.admin_pool)
                .await
                .unwrap();
            api_manger_runtime::close_pool(&self.admin_pool)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn two_admin_snapshots_cannot_silently_overwrite_classification() {
        let f = Fixture::new().await;
        let first = detail(&f.app, &f.site).await;
        let second = detail(&f.app, &f.site).await;
        assert_eq!(first["groups"][0]["version"], 1);
        assert_eq!(second["groups"][0]["version"], 1);
        // 没有 Agent 建议也可人工保存启用标签。
        assert_eq!(first["groups"][0]["suggested_tag_keys"], json!([]));
        let saved = save(&f.app, &f.group, json!({
            "expected_version":first["groups"][0]["version"], "category_key":"codex", "tag_keys":[f.tag]
        }), StatusCode::OK).await;
        assert_eq!(saved["groups"][0]["version"], 2);
        assert_eq!(saved["groups"][0]["confirmed_tag_keys"], json!([f.tag]));
        let conflict = save(&f.app, &f.group, json!({
            "expected_version":second["groups"][0]["version"], "category_key":null, "tag_keys":[]
        }), StatusCode::CONFLICT).await;
        assert_eq!(conflict["error"]["code"], "conflict");
        assert_eq!(detail(&f.app, &f.site).await, saved);
        let missing = save(
            &f.app,
            "missing-group",
            json!({
                "expected_version":1, "category_key":null, "tag_keys":[]
            }),
            StatusCode::NOT_FOUND,
        )
        .await;
        assert_eq!(missing["error"]["code"], "not_found");
        f.cleanup().await;
    }

    #[tokio::test]
    async fn invalid_classification_requests_leave_confirmed_state_unchanged() {
        let f = Fixture::new().await;
        save(
            &f.app,
            &f.group,
            json!({"expected_version":1,"category_key":"codex","tag_keys":[f.tag]}),
            StatusCode::OK,
        )
        .await;
        let before = detail(&f.app, &f.site).await;
        for input in [
            json!({"category_key":"claude","tag_keys":[f.other_tag]}),
            json!({"expected_version":2,"tag_keys":[]}),
            json!({"expected_version":2,"category_key":null,"tag_keys":[f.tag]}),
            json!({"expected_version":0,"category_key":null,"tag_keys":[]}),
            json!({"expected_version":2,"category_key":"missing_category","tag_keys":[]}),
            json!({"expected_version":2,"category_key":"codex","tag_keys":["missing_tag"]}),
            json!({"expected_version":2,"category_key":"codex"}),
        ] {
            save(&f.app, &f.group, input, StatusCode::UNPROCESSABLE_ENTITY).await;
            assert_eq!(detail(&f.app, &f.site).await, before);
        }
        f.cleanup().await;
    }

    #[tokio::test]
    async fn pending_clears_only_confirmation_and_preserves_all_suggestion_evidence() {
        let f = Fixture::new().await;
        for (verdict, confidence) in [("no_match", 95), ("insufficient", 20)] {
            f.catalog
                .suggest(
                    &f.group,
                    &f.tag,
                    verdict,
                    confidence,
                    "保留理由",
                    "原站声明证据",
                )
                .await
                .unwrap();
        }
        // 管理员可以修订负向或证据不足的建议。
        save(
            &f.app,
            &f.group,
            json!({"expected_version":1,"category_key":"codex","tag_keys":[f.tag]}),
            StatusCode::OK,
        )
        .await;
        let before = detail(&f.app, &f.site).await;
        assert_eq!(
            before["groups"][0]["suggested_tag_keys"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let pending = save(
            &f.app,
            &f.group,
            json!({"expected_version":2,"category_key":null,"tag_keys":[]}),
            StatusCode::OK,
        )
        .await;
        assert_eq!(pending["groups"][0]["category_key"], Value::Null);
        assert_eq!(pending["groups"][0]["confirmed_tag_keys"], json!([]));
        assert_eq!(pending["groups"][0]["version"], 3);
        for key in [
            "name",
            "description",
            "listed",
            "suggested_tag_keys",
            "lines",
        ] {
            assert_eq!(pending["groups"][0][key], before["groups"][0][key], "{key}");
        }
        assert_eq!(pending["site"], before["site"]);
        assert_eq!(pending["sources"], before["sources"]);
        let upstream_key: String =
            sqlx::query_scalar("SELECT upstream_key FROM catalog_groups WHERE id=$1")
                .bind(&f.group)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        assert_eq!(upstream_key, "upstream_stable_key");
        f.catalog
            .suggest(&f.group, &f.tag, "match", 99, "新建议", "新证据")
            .await
            .unwrap();
        let after = detail(&f.app, &f.site).await;
        assert_eq!(after["groups"][0]["category_key"], Value::Null);
        assert_eq!(after["groups"][0]["confirmed_tag_keys"], json!([]));
        assert_eq!(after["groups"][0]["version"], 3);
        assert_eq!(
            after["groups"][0]["suggested_tag_keys"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        f.cleanup().await;
    }

    #[tokio::test]
    async fn disabled_historical_tags_can_be_retained_or_removed_but_never_added_or_crossed() {
        let f = Fixture::new().await;
        save(
            &f.app,
            &f.group,
            json!({"expected_version":1,"category_key":"codex","tag_keys":[f.tag]}),
            StatusCode::OK,
        )
        .await;
        sqlx::query("UPDATE catalog_tags SET active=false WHERE key=$1")
            .bind(&f.tag)
            .execute(&f.pool)
            .await
            .unwrap();
        let retained = save(
            &f.app,
            &f.group,
            json!({"expected_version":2,"category_key":"codex","tag_keys":[f.tag, f.tag]}),
            StatusCode::OK,
        )
        .await;
        assert_eq!(retained["groups"][0]["confirmed_tag_keys"], json!([f.tag]));
        for input in [
            json!({"expected_version":3,"category_key":"claude","tag_keys":[f.tag]}),
            json!({"expected_version":3,"category_key":"codex","tag_keys":[f.tag,f.other_tag]}),
        ] {
            save(&f.app, &f.group, input, StatusCode::UNPROCESSABLE_ENTITY).await;
            assert_eq!(detail(&f.app, &f.site).await, retained);
        }
        let removed = save(
            &f.app,
            &f.group,
            json!({"expected_version":3,"category_key":"codex","tag_keys":[]}),
            StatusCode::OK,
        )
        .await;
        assert_eq!(removed["groups"][0]["version"], 4);
        save(
            &f.app,
            &f.group,
            json!({"expected_version":4,"category_key":"codex","tag_keys":[f.tag]}),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
        assert_eq!(detail(&f.app, &f.site).await, removed);
        f.cleanup().await;
    }
}
