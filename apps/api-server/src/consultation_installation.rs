//! 安装方专用的只读咨询装配；不产生登记、授权或外部提供方。
use std::ffi::OsStr;

use axum::Router;
use sqlx::PgPool;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Installation(bool);

impl Installation {
    fn parse(value: Option<&OsStr>) -> Result<Self, &'static str> {
        match value {
            None => Ok(Self(false)),
            Some(value) if value == OsStr::new("false") => Ok(Self(false)),
            Some(value) if value == OsStr::new("true") => Ok(Self(true)),
            _ => Err("OPS_CONSULTATION_CONFIG_INVALID"),
        }
    }

    pub(super) fn from_env() -> Result<Self, &'static str> {
        Self::parse(std::env::var_os("API_MANGER_OPS_CONSULTATION_ENABLED").as_deref())
    }

    pub(super) fn install(self, app: Router, pool: PgPool) -> Router {
        if self.0 {
            api_server::consultation_http::TrustedConsultation::registered_quality(pool)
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
    use std::time::Duration;
    use tower::ServiceExt;

    const INVALID: &str = "OPS_CONSULTATION_CONFIG_INVALID";

    #[test]
    fn missing_and_exact_false_disable_while_exact_true_enables() {
        assert_eq!(Installation::parse(None), Ok(Installation(false)));
        assert_eq!(
            Installation::parse(Some(OsStr::new("false"))),
            Ok(Installation(false))
        );
        assert_eq!(
            Installation::parse(Some(OsStr::new("true"))),
            Ok(Installation(true))
        );
    }

    #[test]
    fn other_strings_fail_with_a_fixed_diagnostic() {
        for value in [
            "",
            "0",
            "1",
            "True",
            "FALSE",
            " true",
            "true ",
            "true\n",
            "null",
            "yes",
            "https://example.invalid",
            "提供方",
        ] {
            assert_eq!(Installation::parse(Some(OsStr::new(value))), Err(INVALID));
        }
    }

    #[cfg(windows)]
    #[test]
    fn invalid_os_string_is_rejected_without_echoing_it() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let value = OsString::from_wide(&[0xd800]);
        assert!(value.to_str().is_none());
        assert_eq!(Installation::parse(Some(&value)), Err(INVALID));
    }

    #[cfg(unix)]
    #[test]
    fn invalid_os_string_is_rejected_without_echoing_it() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        let value = OsString::from_vec(vec![0xff]);
        assert!(value.to_str().is_none());
        assert_eq!(Installation::parse(Some(&value)), Err(INVALID));
    }

    fn pool() -> PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .connect_lazy_with(sqlx::postgres::PgConnectOptions::new())
    }

    fn router(pool: PgPool) -> Router {
        api_server::router_with_auth(
            pool,
            AuthConfig::parse(
                "https://localhost",
                false,
                "127.0.0.1:8080".parse().unwrap(),
            )
            .unwrap(),
        )
    }

    async fn call(
        app: Router,
        method: &str,
        path: &str,
        cookie: bool,
        origin: Option<&str>,
    ) -> axum::response::Response {
        let mut request = Request::builder().method(method).uri(path);
        if cookie {
            // 仅使身份解析通过；没有真实会话、授权或来源证据。
            request = request.header(
                "cookie",
                format!("__Host-api_manger_session={}", "a".repeat(64)),
            );
        }
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        tokio::time::timeout(
            Duration::from_secs(2),
            app.oneshot(request.body(Body::empty()).unwrap()),
        )
        .await
        .expect("进程内请求必须有界")
        .unwrap()
    }

    #[tokio::test]
    async fn only_enabled_configuration_installs_consultation_extension() {
        async fn extensions(
            consultation: Option<Extension<TrustedConsultation>>,
            knowledge: Option<Extension<TrustedKnowledge>>,
        ) -> axum::Json<serde_json::Value> {
            axum::Json(
                serde_json::json!({"consultation":consultation.is_some(),"knowledge":knowledge.is_some()}),
            )
        }
        let pool = pool();
        for (value, enabled) in [(None, false), (Some("false"), false), (Some("true"), true)] {
            let base = router(pool.clone()).route("/installation-probe", get(extensions));
            let app = Installation::parse(value.map(OsStr::new))
                .unwrap()
                .install(base, pool.clone());
            let response = call(app, "GET", "/installation-probe", false, None).await;
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                body,
                serde_json::json!({"consultation":enabled,"knowledge":false})
            );
        }
        pool.close().await;
    }

    #[tokio::test]
    async fn actual_route_distinguishes_missing_extension_without_database_access() {
        let pool = pool();
        for (enabled, expected) in [
            (false, StatusCode::SERVICE_UNAVAILABLE),
            (true, StatusCode::UNPROCESSABLE_ENTITY),
        ] {
            let app = Installation(enabled).install(router(pool.clone()), pool.clone());
            // 未知分页参数在服务扩展之后、读取数据库之前拒绝。
            let response = call(
                app,
                "GET",
                "/api/v1/ops/targets?unknown=1",
                true,
                Some("https://localhost"),
            )
            .await;
            assert_eq!(response.status(), expected);
            assert_eq!(response.headers()["cache-control"], "no-store");
            assert_eq!(response.headers()["vary"], "Cookie, Origin, Sec-Fetch-Site");
        }
        pool.close().await;
    }

    #[tokio::test]
    async fn installed_routes_preserve_cookie_origin_and_disabled_knowledge() {
        let pool = pool();
        let app = Installation(true).install(router(pool.clone()), pool.clone());
        for (method, path, cookie, origin, expected) in [
            ("GET", "/api/v1/health/live", false, None, StatusCode::OK),
            (
                "GET",
                "/api/v1/ops/targets",
                false,
                Some("https://localhost"),
                StatusCode::UNAUTHORIZED,
            ),
            (
                "GET",
                "/api/v1/ops/targets",
                true,
                Some("https://elsewhere.invalid"),
                StatusCode::FORBIDDEN,
            ),
            (
                "POST",
                "/api/v1/ops/consultation",
                true,
                None,
                StatusCode::FORBIDDEN,
            ),
            (
                "POST",
                "/api/v1/ops/consultation",
                true,
                Some("https://localhost"),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                "GET",
                "/api/v1/ops/knowledge/target/entry/history",
                true,
                Some("https://localhost"),
                StatusCode::SERVICE_UNAVAILABLE,
            ),
        ] {
            assert_eq!(
                call(app.clone(), method, path, cookie, origin)
                    .await
                    .status(),
                expected,
                "{path}"
            );
        }
        pool.close().await;
    }
}
