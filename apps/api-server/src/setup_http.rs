//! 安装设置与只写凭据端点；所有解析失败仅返回固定码，不回显候选。
use crate::{
    auth::{AuthConfig, HttpError},
    credential_commands::{CredentialCommands, TrustedValidators},
};
use api_manger_access::{
    Access, Error, Secret,
    credentials::{Failure, Purpose, Reason, Reference, Scope},
    postgres::PostgresStore,
    setup::Command,
};
use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::sync::Arc;

pub(crate) type Writes = Arc<CredentialCommands<PostgresStore, TrustedValidators>>;
#[derive(Clone)]
struct SetupState {
    access: Access<PostgresStore>,
    store: PostgresStore,
    config: AuthConfig,
    writes: Option<Writes>,
}
pub(crate) fn router(pool: PgPool, config: AuthConfig, writes: Option<Writes>) -> Router {
    let store = PostgresStore::new(pool);
    Router::new()
        .route("/api/v1/access/setup", get(snapshot))
        .route("/api/v1/access/setup/commands", post(command))
        .route("/api/v1/access/credentials", get(metadata).post(write))
        .layer(DefaultBodyLimit::max(32768))
        .with_state(SetupState {
            access: Access::new(store.clone()),
            store,
            config,
            writes,
        })
}
fn response(value: impl Serialize) -> Response {
    let mut response = Json(value).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
async fn snapshot(
    State(state): State<SetupState>,
    headers: HeaderMap,
) -> Result<Response, HttpError> {
    let token = state.config.session(&headers)?;
    Ok(response(state.access.setup_snapshot(&token).await?))
}
async fn command(
    State(state): State<SetupState>,
    headers: HeaderMap,
    body: Result<Json<Command>, JsonRejection>,
) -> Result<Response, HttpError> {
    state.config.check_origin(&headers)?;
    let token = state.config.session(&headers)?;
    let Json(command) = body.map_err(|_| HttpError(Error::InvalidInput))?;
    Ok(response(state.access.setup_command(&token, command).await?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetadataQuery {
    instance_id: i64,
    target_id: Option<i64>,
    purpose: Purpose,
}
#[derive(Serialize)]
struct MetadataResponse {
    status: &'static str,
    reference: Option<Reference>,
    write_status: &'static str,
}
async fn metadata(
    State(state): State<SetupState>,
    headers: HeaderMap,
    query: Result<Query<MetadataQuery>, QueryRejection>,
) -> Result<Response, CredentialError> {
    let token = state
        .config
        .session(&headers)
        .map_err(CredentialError::auth)?;
    let Query(query) = query.map_err(|_| CredentialError(Reason::InvalidInput.into()))?;
    let metadata = state
        .store
        .credential_metadata(
            &token,
            Scope {
                instance_id: query.instance_id,
                upstream_target_id: query.target_id,
            },
            query.purpose,
        )
        .await
        .map_err(CredentialError::reason)?;
    Ok(response(MetadataResponse {
        status: metadata.status,
        reference: metadata.reference,
        write_status: if state
            .writes
            .as_ref()
            .is_some_and(|w| w.enabled(query.purpose))
        {
            "enabled"
        } else {
            "validator_unconfigured"
        },
    }))
}
#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
enum CredentialCommand {
    Create {
        scope: Scope,
        purpose: Purpose,
        expected_version: i64,
        candidate: Secret,
    },
    Rotate {
        reference: Reference,
        expected_version: i64,
        candidate: Secret,
    },
    Revoke {
        reference: Reference,
        expected_version: i64,
    },
}
#[derive(Serialize)]
struct WriteResponse {
    status: &'static str,
    operation_id: i64,
    reference: Reference,
}
async fn write(
    State(state): State<SetupState>,
    headers: HeaderMap,
    body: Result<Json<CredentialCommand>, JsonRejection>,
) -> Result<Response, CredentialError> {
    state
        .config
        .check_origin(&headers)
        .map_err(CredentialError::auth)?;
    let token = state
        .config
        .session(&headers)
        .map_err(CredentialError::auth)?;
    let Json(command) = body.map_err(|_| CredentialError::reason(Reason::InvalidInput))?;
    let (scope, purpose) = match &command {
        CredentialCommand::Create { scope, purpose, .. } => (*scope, *purpose),
        CredentialCommand::Rotate { reference, .. }
        | CredentialCommand::Revoke { reference, .. } => (reference.scope, reference.purpose),
    };
    // 从登记对象及真实授权核对客户端引用；无验证器也不泄露未授权对象状态。
    state
        .store
        .credential_metadata(&token, scope, purpose)
        .await
        .map_err(CredentialError::reason)?;
    let receipt = match command {
        CredentialCommand::Revoke {
            reference,
            expected_version,
        } => {
            if reference.version != expected_version {
                return Err(CredentialError::reason(Reason::StaleVersion));
            }
            state
                .store
                .revoke_credential(&token, reference)
                .await
                .map_err(CredentialError::reason)?
        }
        CredentialCommand::Create {
            scope,
            purpose,
            expected_version,
            candidate,
        } => {
            if expected_version != 0 {
                return Err(CredentialError::reason(Reason::StaleVersion));
            }
            let writes = state
                .writes
                .as_ref()
                .filter(|w| w.enabled(purpose))
                .ok_or(CredentialError::reason(Reason::Unproven))?;
            writes
                .create(&token, scope, purpose, candidate)
                .await
                .map_err(CredentialError)?
        }
        CredentialCommand::Rotate {
            reference,
            expected_version,
            candidate,
        } => {
            if reference.version != expected_version {
                return Err(CredentialError::reason(Reason::StaleVersion));
            }
            let writes = state
                .writes
                .as_ref()
                .filter(|w| w.enabled(reference.purpose))
                .ok_or(CredentialError::reason(Reason::Unproven))?;
            writes
                .rotate(&token, reference, scope, purpose, candidate)
                .await
                .map_err(CredentialError)?
        }
    };
    Ok(response(WriteResponse {
        status: "succeeded",
        operation_id: receipt.operation_id,
        reference: receipt.reference,
    }))
}
struct CredentialError(Failure);
impl CredentialError {
    fn reason(reason: Reason) -> Self {
        Self(reason.into())
    }
    fn auth(error: HttpError) -> Self {
        Self::reason(match error.0 {
            Error::Unauthenticated => Reason::Unauthenticated,
            _ => Reason::Forbidden,
        })
    }
}
impl IntoResponse for CredentialError {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct Failed {
            status: &'static str,
            operation_id: Option<i64>,
        }
        let status = match self.0.reason {
            Reason::Unauthenticated => StatusCode::UNAUTHORIZED,
            Reason::Forbidden => StatusCode::FORBIDDEN,
            Reason::StaleVersion => StatusCode::CONFLICT,
            Reason::InvalidInput => StatusCode::BAD_REQUEST,
            Reason::Rejected => StatusCode::UNPROCESSABLE_ENTITY,
            Reason::TimedOut => StatusCode::GATEWAY_TIMEOUT,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        };
        let mut result = response(Failed {
            status: self.0.reason.as_str(),
            operation_id: self.0.operation_id,
        });
        *result.status_mut() = status;
        result
    }
}
