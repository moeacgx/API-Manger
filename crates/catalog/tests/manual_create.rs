//! 人工新增的纯领域边界，不连接 PostgreSQL。
use api_manger_catalog::{Catalog, Error, MAX_METADATA_VERSION, ManualCreate, ManualKind};
use serde_json::json;

fn request(version: i64, key: &str, name: &str) -> ManualCreate {
    ManualCreate {
        expected_parent_version: version,
        stable_key: key.into(),
        display_name: name.into(),
    }
}

#[test]
fn manual_key_preserves_namespace_case_internal_bytes_and_utf8_boundaries() {
    for key in [
        "vendor/model-v2",
        "Vendor/模型  V2",
        "e\u{301}",
        "é",
        "A",
        "a",
    ] {
        let input = request(1, key, "  名称  ");
        assert_eq!(input.validate().unwrap(), "名称");
        assert_eq!(input.stable_key, key);
    }
    for key in [
        "a".repeat(200),
        "😀".repeat(50),
        format!("{}ab", "中".repeat(66)),
    ] {
        assert!(
            request(MAX_METADATA_VERSION, &key, "名称")
                .validate()
                .is_ok()
        );
    }
    for key in [
        String::new(),
        " key".into(),
        "key ".into(),
        "\u{2003}key".into(),
        "key\u{a0}".into(),
        "a\nb".into(),
        "a\tb".into(),
        "a\0b".into(),
        "a\u{7f}b".into(),
        "a\u{85}b".into(),
        "a".repeat(201),
        "中".repeat(67),
        "😀".repeat(51),
    ] {
        assert_eq!(
            request(1, &key, "名称").validate(),
            Err(Error::Invalid),
            "{key:?}"
        );
    }
}

#[test]
fn manual_parent_version_and_metadata_name_are_validated_before_write() {
    for version in [i64::MIN, -1, 0, MAX_METADATA_VERSION + 1, i64::MAX] {
        assert_eq!(
            request(version, "key", "名称").validate(),
            Err(Error::Invalid)
        );
    }
    for name in [
        String::new(),
        " ".into(),
        "\n名称".into(),
        "名\u{7f}称".into(),
        "字".repeat(81),
    ] {
        assert_eq!(request(1, "key", &name).validate(), Err(Error::Invalid));
    }
    assert_eq!(
        request(1, "key", &"😀".repeat(80)).validate().unwrap(),
        "😀".repeat(80)
    );
}

#[test]
fn manual_dto_accepts_exactly_three_fields_and_rejects_unknown_duplicate_null_or_wrong_types() {
    let good =
        json!({"expected_parent_version":1,"stable_key":"vendor/model-v2","display_name":"名称"});
    assert!(serde_json::from_value::<ManualCreate>(good.clone()).is_ok());
    for field in [
        "id",
        "parent_id",
        "listed",
        "version",
        "description",
        "source",
        "category_key",
        "expected_version",
        "icon",
    ] {
        let mut value = good.clone();
        value[field] = json!(false);
        assert!(
            serde_json::from_value::<ManualCreate>(value).is_err(),
            "{field}"
        );
    }
    for field in ["expected_parent_version", "stable_key", "display_name"] {
        let mut value = good.clone();
        value.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<ManualCreate>(value).is_err());
        let mut value = good.clone();
        value[field] = serde_json::Value::Null;
        assert!(serde_json::from_value::<ManualCreate>(value).is_err());
    }
    for body in [
        r#"{"expected_parent_version":1,"stable_key":"a","stable_key":"b","display_name":"名称"}"#,
        r#"{"expected_parent_version":1,"expected_parent_version":2,"stable_key":"a","display_name":"名称"}"#,
        r#"{"expected_parent_version":1,"stable_key":"a","display_name":"一","display_name":"二"}"#,
        r#"{"expected_parent_version":1.0,"stable_key":"a","display_name":"名称"}"#,
        r#"{"expected_parent_version":"1","stable_key":"a","display_name":"名称"}"#,
        r#"{"expected_parent_version":1,"stable_key":42,"display_name":"名称"}"#,
        r#"{"expected_parent_version":1,"stable_key":"a","display_name":true}"#,
    ] {
        assert!(
            serde_json::from_str::<ManualCreate>(body).is_err(),
            "{body}"
        );
    }
}

#[tokio::test]
async fn manual_domain_never_uses_unauthorized_fixture_write_path() {
    let catalog = Catalog::new(
        sqlx::postgres::PgPoolOptions::new()
            .connect_lazy_with(sqlx::postgres::PgConnectOptions::new()),
    );
    for kind in [ManualKind::Group, ManualKind::Line] {
        assert_eq!(
            catalog
                .create_manual(kind, "parent", &request(1, "key", "名称"))
                .await
                .unwrap_err(),
            Error::Unauthenticated
        );
    }
}
