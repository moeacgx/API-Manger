//! 仅服务启动可用的上游 PAT 安装接线；不登记许可，不读取旧环境密钥。
use std::{ffi::OsStr, path::Path};

use api_manger_access::credentials::KeyRing;
use api_server::auth::AuthConfig;
use axum::Router;
use sqlx::PgPool;

const INVALID: &str = "UPSTREAM_PAT_INSTALLATION_INVALID";
#[cfg(target_os = "linux")]
const MAX_BYTES: usize = 4096;

pub(super) struct Installation(Option<KeyRing>);

impl Installation {
    fn load(
        value: Option<&OsStr>,
        loader: impl FnOnce(&Path) -> Result<KeyRing, &'static str>,
    ) -> Result<Self, &'static str> {
        match value {
            None => Ok(Self(None)),
            Some(value) => Ok(Self(Some(loader(parse_path(value)?)?))),
        }
    }

    pub(super) fn from_env() -> Result<Self, &'static str> {
        Self::load(
            std::env::var_os("API_MANGER_UPSTREAM_PAT_KEYS_FILE").as_deref(),
            |path| {
                #[cfg(target_os = "linux")]
                {
                    let file = api_manger_runtime::protected_file::open_external_file(
                        path,
                        MAX_BYTES as u64,
                    )
                    .map_err(|_| INVALID)?;
                    KeyRing::from_opened_file(file).map_err(|_| INVALID)
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = path;
                    Err(INVALID)
                }
            },
        )
    }

    fn assemble<T, E>(
        self,
        disabled: impl FnOnce() -> T,
        enabled: impl FnOnce(KeyRing) -> Result<T, E>,
    ) -> Result<T, &'static str> {
        match self.0 {
            None => Ok(disabled()),
            Some(keys) => enabled(keys).map_err(|_| INVALID),
        }
    }

    pub(super) fn router(self, pool: PgPool, auth: AuthConfig) -> Result<Router, &'static str> {
        self.assemble(
            || api_server::router_with_auth(pool.clone(), auth.clone()),
            |keys| api_server::router_with_installed_upstream_pat(pool.clone(), auth.clone(), keys),
        )
    }
}

fn parse_path(value: &OsStr) -> Result<&Path, &'static str> {
    api_manger_runtime::protected_file::parse_path(value).map_err(|_| INVALID)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(content: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.tmp/pat-unit")
                .join(format!(
                    "{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
            fs::create_dir_all(&root).unwrap();
            let path = root.canonicalize().unwrap().join("synthetic.keys");
            fs::write(&path, content).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            }
            Self(path)
        }
        fn load(&self) -> Result<Installation, &'static str> {
            // Windows 仅验证原加载器与装配，不冒充正式 Linux 文件权限验收。
            Installation::load(Some(self.0.as_os_str()), |path| {
                #[cfg(target_os = "linux")]
                {
                    let file = api_manger_runtime::protected_file::open_external_file(
                        path,
                        MAX_BYTES as u64,
                    )
                    .map_err(|_| INVALID)?;
                    KeyRing::from_opened_file(file).map_err(|_| INVALID)
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = path;
                    Err(INVALID)
                }
            })
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn absent_never_loads_or_assembles_and_preserves_standard_branch() {
        let installation = Installation::load(None, |_| panic!("缺省不得读取文件")).unwrap();
        assert_eq!(
            installation.assemble(
                || 7,
                |_| -> Result<i32, ()> { panic!("缺省不得装配受信验证器") }
            ),
            Ok(7)
        );
    }

    #[test]
    fn explicit_path_contract_and_fixed_errors() {
        for text in [
            "".to_owned(),
            "relative.keys".into(),
            "null".into(),
            " ".into(),
            "a".repeat(4097),
            format!("{}\n", std::env::temp_dir().display()),
            std::env::temp_dir()
                .join("../secret")
                .to_string_lossy()
                .into_owned(),
        ] {
            assert_eq!(parse_path(OsStr::new(&text)), Err(INVALID));
        }
        let fixture = Fixture::new("broken-synthetic-only");
        assert!(parse_path(fixture.0.as_os_str()).is_ok());
        assert!(matches!(fixture.load(), Err(INVALID)));
        assert!(
            api_manger_runtime::protected_file::open_external_file(
                fixture.0.parent().unwrap(),
                4096
            )
            .is_err()
        );
        assert!(
            api_manger_runtime::protected_file::open_external_file(
                &fixture.0.with_extension("missing"),
                4096
            )
            .is_err()
        );
        let oversized = Fixture::new(&"x".repeat(4097));
        assert!(
            api_manger_runtime::protected_file::open_external_file(&oversized.0, 4096).is_err()
        );
        assert!(matches!(oversized.load(), Err(INVALID)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn synthetic_versions_load_and_assembly_failures_are_redacted() {
        let fixture = Fixture::new(&format!("2;1:{},2:{}\n", "07".repeat(32), "08".repeat(32)));
        assert_eq!(
            fixture
                .load()
                .unwrap()
                .assemble(|| panic!("必须装配"), |_| Ok::<_, ()>(9)),
            Ok(9)
        );
        assert_eq!(
            fixture
                .load()
                .unwrap()
                .assemble(|| 0, |_| Err("敏感原始错误")),
            Err(INVALID)
        );
        for content in [
            format!("2;1:{}", "07".repeat(32)),
            "bad-synthetic-content".into(),
            format!("1;1:{},1:{}", "07".repeat(32), "08".repeat(32)),
        ] {
            assert!(matches!(Fixture::new(&content).load(), Err(INVALID)));
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_explicit_installation_is_closed_without_acl_claims() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let invalid = OsString::from_wide(&[0xd800]);
        assert_eq!(parse_path(&invalid), Err(INVALID));
        let fixture = Fixture::new(&format!("1;1:{}", "07".repeat(32)));
        assert!(api_manger_runtime::protected_file::open_external_file(&fixture.0, 4096).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_real_links_and_file_modes_are_refused() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let fixture = Fixture::new(&format!("1;1:{}", "07".repeat(32)));
        let link = fixture.0.with_extension("link");
        symlink(&fixture.0, &link).unwrap();
        assert!(api_manger_runtime::protected_file::open_external_file(&link, 4096).is_err());
        fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(api_manger_runtime::protected_file::open_external_file(&fixture.0, 4096).is_err());
        assert!(KeyRing::from_opened_file(std::fs::File::open(&fixture.0).unwrap()).is_err());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn both_routers_keep_consultation_authentication_and_disabled_knowledge() {
        use axum::{
            body::Body,
            http::{Request, StatusCode},
        };
        use tower::ServiceExt;
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy_with(sqlx::postgres::PgConnectOptions::new());
        let fixture = Fixture::new(&format!("1;1:{}", "07".repeat(32)));
        for installation in [Installation(None), fixture.load().unwrap()] {
            let auth = AuthConfig::parse(
                "https://localhost",
                false,
                "127.0.0.1:8080".parse().unwrap(),
            )
            .unwrap();
            let app = installation.router(pool.clone(), auth).unwrap();
            // 同一正式池上的既有咨询装配不因 PAT 路由选择而丢失。
            let app = api_server::consultation_http::TrustedConsultation::registered_quality(
                pool.clone(),
            )
            .install(app);
            for (path, cookie, expected) in [
                ("/api/v1/health/live", false, StatusCode::OK),
                ("/api/v1/access/setup", false, StatusCode::UNAUTHORIZED),
                (
                    "/api/v1/ops/targets?unknown=1",
                    true,
                    StatusCode::UNPROCESSABLE_ENTITY,
                ),
                (
                    "/api/v1/ops/knowledge/target/entry/history",
                    true,
                    StatusCode::SERVICE_UNAVAILABLE,
                ),
            ] {
                let mut request = Request::builder()
                    .uri(path)
                    .header("origin", "https://localhost");
                if cookie {
                    request = request.header(
                        "cookie",
                        format!("__Host-api_manger_session={}", "a".repeat(64)),
                    );
                }
                let response = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    app.clone().oneshot(request.body(Body::empty()).unwrap()),
                )
                .await
                .unwrap()
                .unwrap();
                assert_eq!(response.status(), expected);
            }
        }
        pool.close().await;
    }
}
