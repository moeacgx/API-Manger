//! 包外受保护的知识安装选项；只装配同一池的正式只读端口。
use std::ffi::OsStr;

use axum::Router;
use sqlx::PgPool;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Installation(bool);

impl Installation {
    fn parse(value: Option<&OsStr>) -> Result<Self, &'static str> {
        match value {
            None => Ok(Self(false)),
            Some(value) if value == OsStr::new("off") => Ok(Self(false)),
            Some(value) if value == OsStr::new("read_only") => Ok(Self(true)),
            _ => Err("OPS_KNOWLEDGE_CONFIG_INVALID"),
        }
    }

    pub(super) fn from_env() -> Result<Self, &'static str> {
        Self::parse(std::env::var_os("API_MANGER_OPS_KNOWLEDGE_MODE").as_deref())
    }

    pub(super) fn install(self, app: Router, pool: PgPool) -> Router {
        if self.0 {
            api_server::knowledge_quality::trusted_catalog_quality(pool)
                .read_only()
                .install(app)
        } else {
            app
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_server::{
        auth::AuthConfig, consultation_http::TrustedConsultation, knowledge_http::TrustedKnowledge,
    };
    use axum::{
        Extension,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
        routing::get,
    };
    use tower::ServiceExt;

    #[test]
    fn only_missing_off_and_read_only_are_accepted() {
        assert_eq!(Installation::parse(None), Ok(Installation(false)));
        assert_eq!(
            Installation::parse(Some(OsStr::new("off"))),
            Ok(Installation(false))
        );
        assert_eq!(
            Installation::parse(Some(OsStr::new("read_only"))),
            Ok(Installation(true))
        );
        for value in [
            "human_commands",
            "",
            "OFF",
            "true",
            "false",
            "0",
            "read_only ",
            " read_only",
            "read_only\n",
            "读取",
            "https://example.invalid",
        ] {
            assert_eq!(
                Installation::parse(Some(OsStr::new(value))),
                Err("OPS_KNOWLEDGE_CONFIG_INVALID")
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn invalid_os_string_is_not_echoed() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let value = OsString::from_wide(&[0xd800]);
        assert_eq!(
            Installation::parse(Some(&value)),
            Err("OPS_KNOWLEDGE_CONFIG_INVALID")
        );
    }

    #[cfg(unix)]
    #[test]
    fn invalid_os_string_is_not_echoed() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        let value = OsString::from_vec(vec![0xff]);
        assert_eq!(
            Installation::parse(Some(&value)),
            Err("OPS_KNOWLEDGE_CONFIG_INVALID")
        );
    }

    #[tokio::test]
    async fn independent_knowledge_consultation_and_pat_combinations() {
        async fn extensions(
            knowledge: Option<Extension<TrustedKnowledge>>,
            consultation: Option<Extension<TrustedConsultation>>,
        ) -> axum::Json<serde_json::Value> {
            axum::Json(
                serde_json::json!({"knowledge":knowledge.is_some(),"consultation":consultation.is_some()}),
            )
        }
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy_with(sqlx::postgres::PgConnectOptions::new());
        for knowledge in [false, true] {
            for consultation in [false, true] {
                for pat in [false, true] {
                    let auth = AuthConfig::parse(
                        "https://localhost",
                        false,
                        "127.0.0.1:8080".parse().unwrap(),
                    )
                    .unwrap();
                    let app = if pat {
                        let directory =
                            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
                        std::fs::create_dir_all(&directory).unwrap();
                        let file = directory
                            .join(format!("knowledge-installation-{}.key", std::process::id()));
                        let mut options = std::fs::OpenOptions::new();
                        options.write(true).create_new(true);
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::OpenOptionsExt;
                            options.mode(0o600);
                        }
                        use std::io::Write;
                        let mut output = options.open(&file).unwrap();
                        output
                            .write_all(format!("1;1:{}", "07".repeat(32)).as_bytes())
                            .unwrap();
                        drop(output);
                        let keys = api_manger_access::credentials::KeyRing::from_file(&file);
                        std::fs::remove_file(file).unwrap();
                        let keys = keys.unwrap();
                        api_server::router_with_installed_upstream_pat(pool.clone(), auth, keys)
                            .unwrap()
                    } else {
                        api_server::router_with_auth(pool.clone(), auth)
                    };
                    let mut app = app.route("/installation-probe", get(extensions));
                    if consultation {
                        app = TrustedConsultation::registered_quality(pool.clone()).install(app);
                    }
                    app = Installation(knowledge).install(app, pool.clone());
                    let response = app
                        .clone()
                        .oneshot(
                            Request::builder()
                                .uri("/installation-probe")
                                .body(Body::empty())
                                .unwrap(),
                        )
                        .await
                        .unwrap();
                    let body: serde_json::Value = serde_json::from_slice(
                        &to_bytes(response.into_body(), 1024).await.unwrap(),
                    )
                    .unwrap();
                    assert_eq!(
                        body,
                        serde_json::json!({"knowledge":knowledge,"consultation":consultation})
                    );
                    // 使用标准安装实例证明命令停在请求边界，不获取懒连接池。
                    for action in ["revisions", "rollback"] {
                        for body in [
                            r#"{"expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"}"#,
                            r#"{"expected_head":1,"source":1}"#,
                            "{",
                        ] {
                            let response = tokio::time::timeout(
                                std::time::Duration::from_secs(2),
                                app.clone().oneshot(
                                    Request::builder()
                                        .method("POST")
                                        .uri(format!("/api/v1/ops/knowledge/target/entry/{action}"))
                                        .header("origin", "https://localhost")
                                        .header(
                                            "cookie",
                                            format!("__Host-api_manger_session={}", "a".repeat(64)),
                                        )
                                        .header("content-type", "application/json")
                                        .body(Body::from(body))
                                        .unwrap(),
                                ),
                            )
                            .await
                            .expect("只读命令不得等待数据库")
                            .unwrap();
                            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
                            assert!(response.headers().get("set-cookie").is_none());
                            let body: serde_json::Value = serde_json::from_slice(
                                &to_bytes(response.into_body(), 1024).await.unwrap(),
                            )
                            .unwrap();
                            assert_eq!(body["error"]["code"], "knowledge_not_configured");
                        }
                    }
                    for path in [
                        "/api/v1/ops/knowledge/target/entries?unknown=1",
                        "/api/v1/ops/knowledge/target/entry/history?unknown=1",
                        "/api/v1/ops/targets?unknown=1",
                    ] {
                        let response = app
                            .clone()
                            .oneshot(
                                Request::builder()
                                    .uri(path)
                                    .header("origin", "https://localhost")
                                    .header(
                                        "cookie",
                                        format!("__Host-api_manger_session={}", "a".repeat(64)),
                                    )
                                    .body(Body::empty())
                                    .unwrap(),
                            )
                            .await
                            .unwrap();
                        let enabled = if path.contains("/knowledge/") {
                            knowledge
                        } else {
                            consultation
                        };
                        assert_eq!(
                            response.status(),
                            if enabled {
                                StatusCode::UNPROCESSABLE_ENTITY
                            } else {
                                StatusCode::SERVICE_UNAVAILABLE
                            }
                        );
                    }
                }
            }
        }
        pool.close().await;
    }
}
