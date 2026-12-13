//! 可信部署授权精确基址及独立密钥文件；不从浏览器或数据库生成网络许可。
use api_manger_access::credentials::KeyRing;
use api_manger_discovery::agent_model::{Client, PrivateTarget};
use api_server::agent_model_connection::TrustedModelConnection;
use axum::Router;
use sqlx::PgPool;
use std::{ffi::OsStr, path::Path};

pub(super) struct Installation(Option<(KeyRing, Client)>);
impl Installation {
    pub fn from_env() -> Result<Self, &'static str> {
        let bases = std::env::var_os("API_MANGER_AGENT_MODEL_ALLOWED_BASES");
        let path = std::env::var_os("API_MANGER_AGENT_MODEL_KEYS_FILE");
        let private = std::env::var_os("API_MANGER_AGENT_MODEL_PRIVATE_TARGETS");
        Self::parse(
            bases.as_deref(),
            path.as_deref(),
            private.as_deref(),
            |path| {
                #[cfg(target_os = "linux")]
                {
                    let file = api_manger_runtime::protected_file::open_external_file(path, 4096)
                        .map_err(|_| api_manger_access::credentials::Reason::Unavailable)?;
                    KeyRing::from_opened_file(file)
                }
                #[cfg(not(target_os = "linux"))]
                KeyRing::from_file(path)
            },
        )
    }
    fn parse(
        bases: Option<&OsStr>,
        path: Option<&OsStr>,
        private: Option<&OsStr>,
        load: impl FnOnce(&Path) -> Result<KeyRing, api_manger_access::credentials::Reason>,
    ) -> Result<Self, &'static str> {
        const INVALID: &str = "OPS_AGENT_MODEL_CONFIG_INVALID";
        match (bases, path, private) {
            (None, None, None) => Ok(Self(None)),
            (Some(bases), Some(path), private) => {
                let bases = bases.to_str().filter(|s| s.len() <= 8192).ok_or(INVALID)?;
                let bases: Vec<String> = serde_json::from_str(bases).map_err(|_| INVALID)?;
                let targets: Vec<PrivateTarget> = match private {
                    None => vec![],
                    Some(raw) => serde_json::from_str(
                        raw.to_str().filter(|s| s.len() <= 16384).ok_or(INVALID)?,
                    )
                    .map_err(|_| INVALID)?,
                };
                let client = Client::trusted_with_private(bases, targets).map_err(|_| INVALID)?;
                let keys = load(Path::new(path)).map_err(|_| INVALID)?;
                Ok(Self(Some((keys, client))))
            }
            _ => Err(INVALID),
        }
    }
    pub fn install(self, router: Router, pool: PgPool) -> Router {
        match self.0 {
            Some((keys, client)) => TrustedModelConnection::new(pool, keys, client).install(router),
            None => router,
        }
    }
}
