//! 仅非默认隔离构建可见的显式安装点；不影响普通安装和原生路由。
use api_manger_finance::closure::isolated_loss::Capability;
use axum::{Extension, Router};

const FAILURE: &str = "隔离合成财务能力拒绝";

fn requested(value: Option<&str>) -> Result<bool, &'static str> {
    match value {
        None => Ok(false),
        Some("1") => Ok(true),
        _ => Err(FAILURE),
    }
}

pub async fn from_env() -> Result<Option<Capability>, &'static str> {
    let value = std::env::var("M2_FINANCE_LOSS_ISOLATED")
        .map(Some)
        .or_else(|error| {
            if error == std::env::VarError::NotPresent {
                Ok(None)
            } else {
                Err(FAILURE)
            }
        })?;
    if !requested(value.as_deref())? {
        return Ok(None);
    }
    let capability = Capability::from_env()?;
    if let Err(error) = capability.validate_database().await {
        let _ = api_manger_runtime::close_pool(capability.pool()).await;
        return Err(error);
    }
    Ok(Some(capability))
}

pub fn router(capability: Capability) -> Result<Router, &'static str> {
    let config = crate::auth::AuthConfig::parse(
        "http://127.0.0.1:8080",
        true,
        "127.0.0.1:8080".parse().map_err(|_| FAILURE)?,
    )?;
    Ok(
        crate::router_with_auth_and_finance(capability.pool().clone(), config, true)
            .layer(Extension(capability)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_installation_requires_exact_explicit_runtime_opt_in() {
        assert_eq!(requested(None), Ok(false));
        assert_eq!(requested(Some("1")), Ok(true));
        for value in ["", "0", "true", " 1", "1 "] {
            assert_eq!(requested(Some(value)), Err(FAILURE));
        }
    }
}
