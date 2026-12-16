//! 显式离线安装逐站许可，沿用站点连接的 URL、协议与期限校验。
use api_manger_runtime::protected_file::{open_external_file, parse_path};
use api_server::site_api_connection::{InstallGrant, install_grants};
use sqlx::PgPool;

const INVALID: &str = "SITE_CONNECTION_INSTALLATION_INVALID";

pub(super) async fn install(pool: &PgPool) -> Result<(), &'static str> {
    let value = std::env::var_os("API_MANGER_SITE_CONNECTION_GRANTS_FILE").ok_or(INVALID)?;
    let path = parse_path(&value).map_err(|_| INVALID)?;
    let file = open_external_file(path, 65536).map_err(|_| INVALID)?;
    let grants = parse(file)?;
    install_grants(pool, grants).await.map_err(|_| INVALID)
}

fn parse(reader: impl std::io::Read) -> Result<Vec<InstallGrant>, &'static str> {
    use std::io::Read;
    let mut bytes = Vec::new();
    reader
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() > 65536 {
        return Err(INVALID);
    }
    let grants: Vec<InstallGrant> = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if grants.is_empty() || grants.len() > 100 {
        return Err(INVALID);
    }
    Ok(grants)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installation_requires_bounded_explicit_grants_and_rejects_unknown_fields() {
        for invalid in ["[]", "{}", "[{}]", "null"] {
            assert!(parse(invalid.as_bytes()).is_err());
        }
        let grant = serde_json::json!({
            "site_id": "synthetic-site", "api_base_url": "https://example.invalid",
            "platform": "new_api", "method": "key", "expected_user_id": null,
            "proof_token_id": null, "permission_reference": "synthetic-permission",
            "expires_at": "2030-01-01T00:00:00Z"
        });
        assert!(parse(serde_json::to_vec(&vec![&grant]).unwrap().as_slice()).is_ok());
        assert!(parse(serde_json::to_vec(&vec![&grant; 101]).unwrap().as_slice()).is_err());
        assert!(parse(vec![b' '; 65537].as_slice()).is_err());
        let mut unknown = grant;
        unknown["credential"] = "must-not-be-installed".into();
        assert!(parse(serde_json::to_vec(&vec![unknown]).unwrap().as_slice()).is_err());
    }
}
