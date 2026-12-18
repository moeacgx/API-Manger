//! 安装级模型连接：人类会话授权、独立密封、精确目的地及版本 CAS。
use crate::{auth::AuthConfig, knowledge_http::identity};
use api_manger_access::authorization::RequestIdentity;
use api_manger_access::{
    Role, Secret,
    credentials::{AgentEnvelope, KeyRing},
};
use api_manger_discovery::agent_model::{Client, Failure, valid_model};
use axum::{
    Extension, Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use std::{future::Future, pin::Pin, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Error {
    Unauthenticated,
    Forbidden,
    Destination,
    Invalid,
    Model,
    TokenRequired,
    Conflict,
    Auth,
    Provider,
    Unavailable,
}
impl From<api_manger_access::Error> for Error {
    fn from(e: api_manger_access::Error) -> Self {
        match e {
            api_manger_access::Error::Unauthenticated => Self::Unauthenticated,
            api_manger_access::Error::Forbidden => Self::Forbidden,
            _ => Self::Unavailable,
        }
    }
}
impl From<Failure> for Error {
    fn from(e: Failure) -> Self {
        match e {
            Failure::Destination => Self::Destination,
            Failure::Auth => Self::Auth,
            _ => Self::Provider,
        }
    }
}
type Result<T> = std::result::Result<T, Error>;
type Io<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
struct Saved {
    revision: i64,
    base_url: String,
    default_model: String,
    envelope: AgentEnvelope,
}
impl Saved {
    fn binding(&self) -> Vec<u8> {
        binding(self.revision, &self.base_url, &self.default_model)
    }
}
fn binding(revision: i64, base: &str, model: &str) -> Vec<u8> {
    serde_json::to_vec(&(revision, base, model)).expect("固定标量可序列化")
}
fn revision(saved: Option<&Saved>) -> i64 {
    saved.map_or(0, |s| s.revision)
}
trait Store: Send + Sync {
    fn read<'a>(&'a self, who: &'a RequestIdentity, manage: bool) -> Io<'a, (bool, Option<Saved>)>;
    fn save<'a>(&'a self, who: &'a RequestIdentity, expected: i64, saved: Saved) -> Io<'a, ()>;
}
struct Postgres(PgPool);
impl Store for Postgres {
    fn read<'a>(&'a self, who: &'a RequestIdentity, manage: bool) -> Io<'a, (bool, Option<Saved>)> {
        Box::pin(async move {
            let mut tx = self.0.begin().await.map_err(|_| Error::Unavailable)?;
            let actor = who.installation(&mut tx, manage).await?;
            if actor.role == Role::Agent {
                return Err(Error::Forbidden);
            }
            let saved=sqlx::query("SELECT revision,base_url,default_model,key_version,nonce,ciphertext FROM ops_agent_model_connection WHERE singleton FOR SHARE").fetch_optional(&mut *tx).await.map_err(|_|Error::Unavailable)?.map(|r|->Result<Saved>{ Ok(Saved { revision:r.try_get("revision").map_err(|_|Error::Unavailable)?,base_url:r.try_get("base_url").map_err(|_|Error::Unavailable)?,default_model:r.try_get("default_model").map_err(|_|Error::Unavailable)?,envelope:AgentEnvelope {key_version:r.try_get("key_version").map_err(|_|Error::Unavailable)?,nonce:r.try_get("nonce").map_err(|_|Error::Unavailable)?,ciphertext:r.try_get("ciphertext").map_err(|_|Error::Unavailable)?} }) }).transpose()?;
            tx.commit().await.map_err(|_| Error::Unavailable)?;
            Ok((actor.role == Role::Administrator, saved))
        })
    }
    fn save<'a>(&'a self, who: &'a RequestIdentity, expected: i64, saved: Saved) -> Io<'a, ()> {
        Box::pin(async move {
            let mut tx = self.0.begin().await.map_err(|_| Error::Unavailable)?;
            who.installation(&mut tx, true).await?;
            let affected=if expected==0 {
            sqlx::query("INSERT INTO ops_agent_model_connection(singleton,revision,base_url,default_model,key_version,nonce,ciphertext) VALUES(true,$1,$2,$3,$4,$5,$6) ON CONFLICT(singleton) DO NOTHING").bind(saved.revision).bind(&saved.base_url).bind(&saved.default_model).bind(saved.envelope.key_version).bind(saved.envelope.nonce).bind(saved.envelope.ciphertext).execute(&mut *tx).await
        } else {
            sqlx::query("UPDATE ops_agent_model_connection SET revision=$1,base_url=$2,default_model=$3,key_version=$4,nonce=$5,ciphertext=$6 WHERE singleton AND revision=$7").bind(saved.revision).bind(&saved.base_url).bind(&saved.default_model).bind(saved.envelope.key_version).bind(saved.envelope.nonce).bind(saved.envelope.ciphertext).bind(expected).execute(&mut *tx).await
        }.map_err(|_|Error::Unavailable)?.rows_affected();
            if affected != 1 {
                return Err(Error::Conflict);
            }
            who.audit_resource(
                &mut tx,
                None,
                "ops_agent_model_connection_saved",
                "installation/agent-model-connection",
                saved.revision,
                "committed",
            )
            .await?;
            // 等待配置行锁或写入后再核对当前会话，提交失败不返回成功。
            who.installation(&mut tx, true).await?;
            tx.commit().await.map_err(|_| Error::Unavailable)
        })
    }
}
#[derive(Serialize)]
struct View {
    revision: i64,
    configured: bool,
    can_manage: bool,
    base_url: Option<String>,
    token_configured: bool,
    default_model: Option<String>,
}
fn view(manage: bool, saved: Option<&Saved>) -> View {
    View {
        revision: revision(saved),
        configured: saved.is_some(),
        can_manage: manage,
        base_url: if manage {
            saved.map(|s| s.base_url.clone())
        } else {
            None
        },
        token_configured: saved.is_some(),
        default_model: saved.map(|s| s.default_model.clone()),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    expected_revision: i64,
    base_url: String,
    #[serde(deserialize_with = "required_token")]
    api_token: Option<Secret>,
}
fn required_token<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Secret>, D::Error> {
    Option::<Secret>::deserialize(d)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    expected_revision: i64,
    base_url: String,
    #[serde(deserialize_with = "required_token")]
    api_token: Option<Secret>,
    default_model: String,
}
#[derive(Clone)]
pub struct TrustedModelConnection {
    store: Arc<dyn Store>,
    keys: Arc<KeyRing>,
    client: Client,
}
impl TrustedModelConnection {
    pub fn new(pool: PgPool, keys: KeyRing, client: Client) -> Self {
        Self {
            store: Arc::new(Postgres(pool)),
            keys: Arc::new(keys),
            client,
        }
    }
    pub fn install(self, router: Router) -> Router {
        router.layer(Extension(self))
    }
    async fn candidate(&self, who: &RequestIdentity, draft: Draft) -> Result<(String, Secret)> {
        if !(0..9007199254740991).contains(&draft.expected_revision) {
            return Err(Error::Invalid);
        }
        let (_, saved) = self.store.read(who, true).await?;
        if revision(saved.as_ref()) != draft.expected_revision {
            return Err(Error::Conflict);
        }
        let base = self.client.authorize(&draft.base_url)?;
        let token = match draft.api_token {
            Some(token)
                if !token.is_empty()
                    && token.len() <= 4096
                    && token.bytes().all(|b| (33..=126).contains(&b)) =>
            {
                token
            }
            Some(_) => return Err(Error::Invalid),
            None => {
                let saved = saved.ok_or(Error::TokenRequired)?;
                if saved.base_url != base {
                    return Err(Error::TokenRequired);
                }
                self.keys
                    .open_agent(&saved.binding(), &saved.envelope)
                    .map_err(|_| Error::Unavailable)?
            }
        };
        Ok((base, token))
    }
    async fn models(&self, who: &RequestIdentity, draft: Draft) -> Result<Vec<String>> {
        let expected = draft.expected_revision;
        let (base, token) = self.candidate(who, draft).await?;
        let models = self.client.models(&base, &token).await?;
        let (_, saved) = self.store.read(who, true).await?;
        if revision(saved.as_ref()) != expected {
            return Err(Error::Conflict);
        }
        Ok(models)
    }
    async fn save(&self, who: &RequestIdentity, input: Save) -> Result<View> {
        if !valid_model(&input.default_model) {
            return Err(Error::Invalid);
        }
        let expected = input.expected_revision;
        let (base, token) = self
            .candidate(
                who,
                Draft {
                    expected_revision: expected,
                    base_url: input.base_url,
                    api_token: input.api_token,
                },
            )
            .await?;
        let models = self.client.models(&base, &token).await?;
        if !models.contains(&input.default_model) {
            return Err(Error::Model);
        }
        self.client.authorize(&base)?;
        let next = expected.checked_add(1).ok_or(Error::Conflict)?;
        let envelope = self
            .keys
            .seal_agent(&binding(next, &base, &input.default_model), &token)
            .map_err(|_| Error::Unavailable)?;
        let saved = Saved {
            revision: next,
            base_url: base,
            default_model: input.default_model,
            envelope,
        };
        let receipt = view(true, Some(&saved));
        self.store.save(who, expected, saved).await?;
        Ok(receipt)
    }
    pub(crate) async fn suggest_tag(
        &self,
        who: &RequestIdentity,
        facts: serde_json::Value,
    ) -> Option<String> {
        let (admin, saved) = self.store.read(who, true).await.ok()?;
        if !admin {
            return None;
        }
        let saved = saved?;
        let token = self
            .keys
            .open_agent(&saved.binding(), &saved.envelope)
            .ok()?;
        let answer = self
            .client
            .suggest_tag(&saved.base_url, &token, &saved.default_model, facts)
            .await
            .ok()?;
        self.unchanged(who, saved.revision).await.then_some(answer)
    }

    pub(crate) async fn explain(
        &self,
        who: &RequestIdentity,
        intent: crate::consultation_http::Intent,
        assessment: &api_manger_ops_assistant::evidence::Assessment,
    ) -> std::result::Result<(i64, Option<String>), crate::consultation_http::ProviderFailure> {
        use crate::consultation_http::ProviderFailure;
        let (_, saved) = self
            .store
            .read(who, false)
            .await
            .map_err(|_| ProviderFailure::Failed)?;
        let Some(saved) = saved else {
            return Ok((0, None));
        };
        let token = self
            .keys
            .open_agent(&saved.binding(), &saved.envelope)
            .map_err(|_| ProviderFailure::Failed)?;
        // 只发送枚举摘要；不发送对象、资源、证据 ID、原文、审计或时间窗口。
        let facts = serde_json::json!({"intent":intent,"flags":assessment.flags,"evidence":assessment.evidence.iter().map(|e|serde_json::json!({"source":e.source,"summary":e.summary})).collect::<Vec<_>>()});
        let text = self
            .client
            .explain(&saved.base_url, &token, &saved.default_model, facts)
            .await
            .map_err(|e| match e {
                Failure::Invalid => ProviderFailure::InvalidOutput,
                _ => ProviderFailure::Failed,
            })?;
        Ok((saved.revision, Some(text)))
    }
    pub(crate) async fn unchanged(&self, who: &RequestIdentity, expected: i64) -> bool {
        self.store
            .read(who, false)
            .await
            .is_ok_and(|(_, saved)| revision(saved.as_ref()) == expected)
    }
}
pub(crate) fn router(auth: AuthConfig) -> Router {
    Router::new()
        .route("/api/v1/ops/agent/model-connection", get(read).put(save))
        .route("/api/v1/ops/agent/model-connection/models", post(models))
        .with_state(auth)
}
fn response(status: StatusCode, value: impl Serialize) -> Response {
    (
        status,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::VARY, "Cookie, Origin, Sec-Fetch-Site"),
        ],
        Json(value),
    )
        .into_response()
}
fn fail(error: Error) -> Response {
    let (status, code) = match error {
        Error::Unauthenticated => (StatusCode::UNAUTHORIZED, "unauthenticated"),
        Error::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
        Error::Destination => (StatusCode::FORBIDDEN, "destination_not_allowed"),
        Error::Invalid => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_input"),
        Error::Model => (StatusCode::UNPROCESSABLE_ENTITY, "model_not_available"),
        Error::TokenRequired => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "token_required_for_address",
        ),
        Error::Conflict => (StatusCode::CONFLICT, "version_conflict"),
        Error::Auth => (StatusCode::BAD_GATEWAY, "provider_auth_failed"),
        Error::Provider => (StatusCode::BAD_GATEWAY, "provider_unavailable"),
        Error::Unavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            "agent_model_connection_unavailable",
        ),
    };
    response(status, serde_json::json!({"error":{"code":code}}))
}
async fn read(
    State(auth): State<AuthConfig>,
    assembly: Option<Extension<TrustedModelConnection>>,
    request: Request,
) -> Response {
    let result = async {
        let who = identity(&auth, request.headers(), false)?;
        let Extension(service) = assembly.ok_or_else(|| fail(Error::Unavailable))?;
        if request.uri().query().is_some()
            || !to_bytes(request.into_body(), 1)
                .await
                .map_err(|_| fail(Error::Invalid))?
                .is_empty()
        {
            return Err(fail(Error::Invalid));
        }
        let (manage, saved) = service.store.read(&who, false).await.map_err(fail)?;
        Ok(response(StatusCode::OK, view(manage, saved.as_ref())))
    }
    .await;
    result.unwrap_or_else(|e| e)
}
async fn command(
    auth: AuthConfig,
    assembly: Option<Extension<TrustedModelConnection>>,
    request: Request,
    write: bool,
) -> Response {
    let result = async {
        let who = identity(&auth, request.headers(), true)?;
        let Extension(service) = assembly.ok_or_else(|| fail(Error::Unavailable))?;
        if request.uri().query().is_some()
            || request
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.split(';').next())
                != Some("application/json")
        {
            return Err(fail(Error::Invalid));
        }
        let bytes = to_bytes(request.into_body(), 8192)
            .await
            .map_err(|_| fail(Error::Invalid))?;
        if write {
            let input: Save = serde_json::from_slice(&bytes).map_err(|_| fail(Error::Invalid))?;
            Ok(response(
                StatusCode::OK,
                service.save(&who, input).await.map_err(fail)?,
            ))
        } else {
            let input: Draft = serde_json::from_slice(&bytes).map_err(|_| fail(Error::Invalid))?;
            let revision = input.expected_revision;
            let models = service.models(&who, input).await.map_err(fail)?;
            Ok(response(
                StatusCode::OK,
                serde_json::json!({"revision":revision,"models":models}),
            ))
        }
    }
    .await;
    result.unwrap_or_else(|e| e)
}
async fn save(
    State(auth): State<AuthConfig>,
    assembly: Option<Extension<TrustedModelConnection>>,
    request: Request,
) -> Response {
    command(auth, assembly, request, true).await
}
async fn models(
    State(auth): State<AuthConfig>,
    assembly: Option<Extension<TrustedModelConnection>>,
    request: Request,
) -> Response {
    command(auth, assembly, request, false).await
}
