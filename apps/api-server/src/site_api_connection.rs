#[cfg(all(test, feature = "postgres-integration"))]
mod postgres_tests;
mod store;
mod sync;
pub use sync::run_account_sync;
#[cfg(test)]
mod tests;

use super::*;
use api_manger_access::authorization::RequestIdentity;
use api_manger_access::{Actor, Role, Secret, credentials::KeyRing};
use api_manger_discovery::site_api::{Protocol, Verification, normalize_base};
use axum::{
    extract::{Query, rejection::JsonRejection},
    http::{Method, header},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use sqlx::{Postgres, Transaction};
use url::Url;
use zeroize::Zeroizing;

pub use store::{InstallGrant, install_grant, install_grants, revoke_account_grant, revoke_grant};

const PATH: &str = "/api/v1/catalog/sites/{id}/api-connection";
const TEST_PATH: &str = "/api/v1/catalog/sites/{id}/api-connection/test";
const MAX_VERSION: i64 = 9_007_199_254_740_991;
const PROOF_SECONDS: i64 = 120;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Platform {
    Sub2api,
    NewApi,
    OpenaiCompatible,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum MethodKind {
    Account,
    Authorized,
    Key,
}

impl MethodKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Authorized => "authorized",
            Self::Key => "key",
        }
    }

    fn account_field(self) -> Option<&'static str> {
        match self {
            Self::Account => Some("username"),
            Self::Authorized => Some("user_id"),
            Self::Key => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    Invalid,
    Unauthorized,
    Forbidden,
    NotFound,
    VersionConflict,
    TestRequired,
    VerificationRequired,
    Rejected,
    Unverified,
    Unavailable,
}

impl Failure {
    fn detail(self) -> (StatusCode, &'static str, &'static str) {
        use Failure::*;
        match self {
            Invalid => (StatusCode::BAD_REQUEST, "invalid_input", "请求内容无效"),
            Unauthorized => (StatusCode::UNAUTHORIZED, "unauthenticated", "需要有效会话"),
            Forbidden => (StatusCode::FORBIDDEN, "forbidden", "无权访问"),
            NotFound => (StatusCode::NOT_FOUND, "not_found", "目录记录不存在"),
            VersionConflict => (StatusCode::CONFLICT, "version_conflict", "连接版本已变更"),
            TestRequired => (StatusCode::CONFLICT, "test_required", "请重新测试当前草稿"),
            VerificationRequired => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "upstream_verification_required",
                "上游登录验证未通过",
            ),
            Rejected => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "credential_rejected",
                "凭据未通过校验",
            ),
            Unverified => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "connection_unverified",
                "无法验证此连接",
            ),
            Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "connection_unavailable",
                "此站点尚未开放 API 连接配置",
            ),
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let (status, code, message) = self.detail();
        (
            status,
            Json(ErrorBody {
                error: ErrorDetail { code, message },
            }),
        )
            .into_response()
    }
}

impl From<api_manger_access::Error> for Failure {
    fn from(error: api_manger_access::Error) -> Self {
        match error {
            api_manger_access::Error::Unauthenticated => Self::Unauthorized,
            api_manger_access::Error::Forbidden => Self::Forbidden,
            _ => Self::Unavailable,
        }
    }
}

impl From<sqlx::Error> for Failure {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}

impl From<Verification> for Failure {
    fn from(verification: Verification) -> Self {
        match verification {
            Verification::VerificationRequired => Self::VerificationRequired,
            Verification::Rejected => Self::Rejected,
            Verification::Unverified => Self::Unverified,
            Verification::Unavailable => Self::Unavailable,
        }
    }
}

struct Session {
    identity: RequestIdentity,
    cookie: Secret,
}

#[cfg(all(test, feature = "postgres-integration"))]
type VerificationFixture = fn(&Draft, Protocol) -> Result<(), Verification>;

#[derive(Clone)]
struct Service {
    pool: PgPool,
    auth: auth::AuthConfig,
    keys: Option<Arc<KeyRing>>,
    attempts: Arc<tokio::sync::Semaphore>,
    #[cfg(all(test, feature = "postgres-integration"))]
    fixture: Option<VerificationFixture>,
}

pub(super) fn routes(pool: PgPool, auth: auth::AuthConfig) -> Router {
    Service {
        pool,
        auth,
        keys: installed_keys(),
        attempts: Arc::new(tokio::sync::Semaphore::new(2)),
        #[cfg(all(test, feature = "postgres-integration"))]
        fixture: None,
    }
    .router()
}

impl Service {
    fn router(self) -> Router {
        Router::new()
            .route(PATH, get(read).put(save))
            .route(TEST_PATH, post(test))
            .route(
                "/api/v1/catalog/sites/{id}/accounts/{account_id}/sync",
                get(sync::status).post(sync::retry),
            )
            .layer(DefaultBodyLimit::max(16384))
            .route_layer(middleware::from_fn_with_state(self.clone(), require_admin))
            .with_state(self)
    }
}

fn installed_keys() -> Option<Arc<KeyRing>> {
    #[cfg(target_os = "linux")]
    {
        let path = std::env::var_os("API_MANGER_SITE_CONNECTION_KEYS_FILE")?;
        let path = api_manger_runtime::protected_file::parse_path(&path).ok()?;
        let file = api_manger_runtime::protected_file::open_external_file(path, 4096).ok()?;
        KeyRing::from_opened_file(file).ok().map(Arc::new)
    }
    #[cfg(not(target_os = "linux"))]
    None
}

async fn require_admin(
    State(service): State<Service>,
    headers: HeaderMap,
    mut request: axum::extract::Request,
    next: Next,
) -> Response {
    let read = matches!(*request.method(), Method::GET | Method::HEAD);
    let authorized = async {
        let cookie = service
            .auth
            .session(&headers)
            .map_err(|error| Failure::from(error.0))?;
        let identity = RequestIdentity::from_cookie(&cookie)?;
        if !read {
            service
                .auth
                .check_origin(&headers)
                .map_err(|error| Failure::from(error.0))?;
        }
        service
            .auth
            .check_read_origin(&headers)
            .map_err(|error| Failure::from(error.0))?;
        let mut tx = store::begin(&service.pool).await?;
        administrator(&identity, &mut tx).await?;
        tx.commit().await?;
        Ok::<_, Failure>(Arc::new(Session { identity, cookie }))
    }
    .await;
    let mut response = match authorized {
        Ok(session) => {
            request.extensions_mut().insert(session);
            next.run(request).await
        }
        Err(error) => error.into_response(),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

async fn administrator(
    identity: &RequestIdentity,
    tx: &mut Transaction<'_, Postgres>,
) -> Result<Actor, Failure> {
    let actor = identity.lock(tx).await?;
    if actor.role != Role::Administrator {
        return Err(Failure::Forbidden);
    }
    Ok(actor)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    #[serde(default)]
    account_id: Option<String>,
    expected_version: i64,
    api_base_url: String,
    method: MethodKind,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    account: Option<Secret>,
    secret: Secret,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    #[serde(default)]
    account_id: Option<String>,
    expected_version: i64,
    api_base_url: String,
    method: MethodKind,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    account: Option<Secret>,
    secret: Secret,
    proof: Secret,
}

impl Draft {
    fn validate(&self) -> Result<Url, Failure> {
        let visible = |value: &str, limit| {
            !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
        };
        if !(0..MAX_VERSION).contains(&self.expected_version)
            || !visible(&self.secret, 2048)
            || self.account_id.as_ref().is_some_and(|id| {
                id.is_empty() || id.len() > 200 || id.chars().any(char::is_control)
            })
        {
            return Err(Failure::Invalid);
        }
        let account = self.account.as_ref();
        let valid = match self.method {
            MethodKind::Account => {
                account.is_some_and(|value| visible(value, 254) && value.trim() == value.as_str())
            }
            MethodKind::Authorized => account.is_some_and(|value| {
                value
                    .parse::<i64>()
                    .ok()
                    .is_some_and(|id| id > 0 && id.to_string() == value.as_str())
            }),
            MethodKind::Key => {
                account.is_none() && self.secret.bytes().all(|byte| byte.is_ascii_graphic())
            }
        };
        if !valid {
            return Err(Failure::Invalid);
        }
        normalize_url(&self.api_base_url)
    }
}

fn normalize_url(raw: &str) -> Result<Url, Failure> {
    normalize_base(raw).ok_or(Failure::Invalid)
}

#[derive(Clone, Copy, PartialEq, Eq, sqlx::FromRow)]
struct Grant {
    generation: i64,
    platform: Platform,
    expires_at: DateTime<Utc>,
    expected_user_id: Option<i64>,
    proof_token_id: Option<i64>,
}

impl Grant {
    fn protocol(self, base: &Url, method: MethodKind) -> Option<Protocol> {
        let protocol = match (
            self.platform,
            method,
            self.expected_user_id,
            self.proof_token_id,
        ) {
            (Platform::Sub2api, MethodKind::Account, None, None) => Protocol::Sub2apiLogin,
            (Platform::NewApi | Platform::OpenaiCompatible, MethodKind::Key, None, None) => {
                Protocol::Models
            }
            (Platform::NewApi, MethodKind::Authorized, Some(user_id), Some(proof_token_id)) => {
                Protocol::NewApiPat {
                    user_id,
                    proof_token_id,
                }
            }
            _ => return None,
        };
        protocol.supports(base).then_some(protocol)
    }
}

#[derive(Serialize)]
struct Capability {
    kind: MethodKind,
    account_field: Option<&'static str>,
}

#[derive(Clone, Serialize, sqlx::FromRow)]
struct Connection {
    api_base_url: String,
    method: MethodKind,
    verified_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct View {
    site_id: String,
    account_id: Option<String>,
    version: i64,
    platform: Option<Platform>,
    availability: &'static str,
    methods: Vec<Capability>,
    connection: Option<Connection>,
}

#[derive(Serialize)]
struct Tested<'a> {
    site_id: &'a str,
    account_id: Option<&'a str>,
    version: i64,
    api_base_url: &'a str,
    method: MethodKind,
    proof: String,
    expires_at: DateTime<Utc>,
}

#[derive(Clone, Copy)]
struct Binding<'a> {
    site_id: &'a str,
    account_id: Option<&'a str>,
    cookie: &'a str,
    url: &'a Url,
    draft: &'a Draft,
    grant: &'a Grant,
}

fn field(target: &mut Vec<u8>, value: &str) {
    target.extend_from_slice(&(value.len() as u64).to_be_bytes());
    target.extend_from_slice(value.as_bytes());
}

fn connection_aad(
    site_id: &str,
    account_scope: &str,
    url: &Url,
    method: MethodKind,
    version: i64,
) -> Vec<u8> {
    let mut aad = b"connection\0".to_vec();
    field(&mut aad, site_id);
    if !account_scope.is_empty() {
        field(&mut aad, "account");
        field(&mut aad, account_scope);
    }
    field(&mut aad, url.as_str());
    field(&mut aad, method.as_str());
    aad.extend_from_slice(&version.to_be_bytes());
    aad
}

impl<'a> Binding<'a> {
    fn aad(self) -> Zeroizing<Vec<u8>> {
        let mut aad = Zeroizing::new(Vec::with_capacity(2900));
        aad.extend_from_slice(b"proof\0");
        field(&mut aad, self.site_id);
        if let Some(account_id) = self.account_id {
            field(&mut aad, "account");
            field(&mut aad, account_id);
        }
        field(&mut aad, self.url.as_str());
        field(&mut aad, self.draft.method.as_str());
        aad.extend_from_slice(&self.draft.expected_version.to_be_bytes());
        aad.extend_from_slice(&self.grant.generation.to_be_bytes());
        field(&mut aad, self.cookie);
        field(
            &mut aad,
            self.draft
                .account
                .as_ref()
                .map(Secret::as_str)
                .unwrap_or(""),
        );
        field(&mut aad, &self.draft.secret);
        aad
    }

    fn issue(self, keys: &KeyRing, now: i64) -> Result<Tested<'a>, Failure> {
        let deadline = (now + PROOF_SECONDS).min(self.grant.expires_at.timestamp());
        if deadline <= now {
            return Err(Failure::Unavailable);
        }
        let envelope = keys
            .seal_site_connection(&self.aad(), &now.to_be_bytes())
            .map_err(|_| Failure::Unavailable)?;
        Ok(Tested {
            site_id: self.site_id,
            account_id: self.account_id,
            version: self.draft.expected_version,
            api_base_url: self.url.as_str(),
            method: self.draft.method,
            proof: URL_SAFE_NO_PAD.encode(envelope),
            expires_at: DateTime::from_timestamp(deadline, 0).ok_or(Failure::Unavailable)?,
        })
    }

    fn check(self, keys: &KeyRing, proof: &str, now: i64) -> Result<i64, Failure> {
        if proof.len() != 54 {
            return Err(Failure::TestRequired);
        }
        let envelope = URL_SAFE_NO_PAD
            .decode(proof)
            .map_err(|_| Failure::TestRequired)?;
        let value = keys
            .open_site_connection(&self.aad(), &envelope)
            .map_err(|_| Failure::TestRequired)?;
        let verified_at = i64::from_be_bytes(
            value
                .as_slice()
                .try_into()
                .map_err(|_| Failure::TestRequired)?,
        );
        if verified_at > now
            || now.saturating_sub(verified_at) >= PROOF_SECONDS
            || now >= self.grant.expires_at.timestamp()
        {
            return Err(Failure::TestRequired);
        }
        Ok(verified_at)
    }
}

fn seal(
    keys: &KeyRing,
    site_id: &str,
    account_scope: &str,
    url: &Url,
    draft: &Draft,
    version: i64,
) -> Result<Vec<u8>, Failure> {
    let mut payload = Zeroizing::new(Vec::with_capacity(2320));
    field(
        &mut payload,
        draft.account.as_ref().map(Secret::as_str).unwrap_or(""),
    );
    field(&mut payload, &draft.secret);
    keys.seal_site_connection(
        &connection_aad(site_id, account_scope, url, draft.method, version),
        &payload,
    )
    .map_err(|_| Failure::Unavailable)
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountScopeQuery {
    account_id: Option<String>,
}

async fn read(
    State(service): State<Service>,
    Extension(session): Extension<Arc<Session>>,
    Path(site_id): Path<String>,
    Query(scope): Query<AccountScopeQuery>,
) -> Result<Json<View>, Failure> {
    let mut tx = store::begin(&service.pool).await?;
    let actor = administrator(&session.identity, &mut tx).await?;
    store::site(&mut tx, &site_id, false).await?;
    if let Some(account_id) = scope.account_id.as_deref() {
        store::verify_visible_account(&mut tx, &site_id, account_id, actor.id).await?;
    }
    let response = store::view(&mut tx, site_id, scope.account_id, service.keys.is_some()).await?;
    tx.commit().await?;
    Ok(Json(response))
}

async fn test(
    State(service): State<Service>,
    Extension(session): Extension<Arc<Session>>,
    Path(site_id): Path<String>,
    Query(scope): Query<AccountScopeQuery>,
    body: Result<Json<Draft>, JsonRejection>,
) -> Result<Response, Failure> {
    let Json(draft) = body.map_err(|_| Failure::Invalid)?;
    if scope.account_id != draft.account_id {
        return Err(Failure::Invalid);
    }
    let url = draft.validate()?;
    let account_scope = draft.account_id.as_deref().unwrap_or("");
    let grant = service
        .precheck(&session, &site_id, account_scope, &url, &draft, None)
        .await?;
    let keys = service.keys.as_ref().ok_or(Failure::Unavailable)?;
    let _attempt = service
        .attempts
        .try_acquire()
        .map_err(|_| Failure::Unavailable)?;
    let protocol = grant
        .protocol(&url, draft.method)
        .ok_or(Failure::Unavailable)?;
    let verify = || async {
        protocol
            .verify(&url, draft.account.as_ref(), &draft.secret, || async {
                service
                    .precheck(&session, &site_id, account_scope, &url, &draft, Some(grant))
                    .await
                    .is_ok()
            })
            .await
    };
    #[cfg(all(test, feature = "postgres-integration"))]
    let outcome = match service.fixture {
        Some(fixture) => fixture(&draft, protocol),
        None => verify().await,
    };
    #[cfg(not(all(test, feature = "postgres-integration")))]
    let outcome = verify().await;
    let outcome = outcome.map_err(Failure::from);
    let mut tx = store::begin(&service.pool).await?;
    let actor = administrator(&session.identity, &mut tx).await?;
    store::site(&mut tx, &site_id, false).await?;
    if !account_scope.is_empty() {
        store::verify_visible_account(&mut tx, &site_id, account_scope, actor.id).await?;
    }
    let current = store::check(&mut tx, &site_id, account_scope, &url, &draft).await?;
    if current != grant {
        return Err(Failure::Unavailable);
    }
    let now = store::now(&mut tx).await?;
    let result = outcome
        .map(|()| "verified")
        .unwrap_or_else(|error| error.detail().1);
    store::audit(
        &mut tx,
        actor.id,
        &site_id,
        account_scope,
        "test",
        result,
        draft.expected_version,
    )
    .await?;
    let binding = Binding {
        site_id: &site_id,
        account_id: draft.account_id.as_deref(),
        cookie: &session.cookie,
        url: &url,
        draft: &draft,
        grant: &grant,
    };
    let response = outcome
        .and_then(|()| binding.issue(keys, now))
        .map(|receipt| Json(receipt).into_response());
    tx.commit().await?;
    response
}

impl Service {
    async fn precheck(
        &self,
        session: &Session,
        site_id: &str,
        account_id: &str,
        url: &Url,
        draft: &Draft,
        expected: Option<Grant>,
    ) -> Result<Grant, Failure> {
        let mut tx = store::begin(&self.pool).await?;
        let actor = administrator(&session.identity, &mut tx).await?;
        store::site(&mut tx, site_id, false).await?;
        if !account_id.is_empty() {
            store::verify_visible_account(&mut tx, site_id, account_id, actor.id).await?;
        }
        if self.keys.is_none() {
            return Err(Failure::Unavailable);
        }
        let grant = store::check(&mut tx, site_id, account_id, url, draft).await?;
        if expected.is_some_and(|expected| expected != grant) {
            return Err(Failure::Unavailable);
        }
        tx.commit().await?;
        Ok(grant)
    }
}

async fn save(
    State(service): State<Service>,
    Extension(session): Extension<Arc<Session>>,
    Path(site_id): Path<String>,
    Query(scope): Query<AccountScopeQuery>,
    body: Result<Json<Save>, JsonRejection>,
) -> Result<Json<View>, Failure> {
    let Json(Save {
        account_id,
        expected_version,
        api_base_url,
        method,
        account,
        secret,
        proof,
    }) = body.map_err(|_| Failure::Invalid)?;
    if scope.account_id != account_id {
        return Err(Failure::Invalid);
    }
    let draft = Draft {
        account_id,
        expected_version,
        api_base_url,
        method,
        account,
        secret,
    };
    let url = draft.validate()?;
    let account_scope = draft.account_id.as_deref().unwrap_or("");
    let mut tx = store::begin(&service.pool).await?;
    let actor = administrator(&session.identity, &mut tx).await?;
    store::site(&mut tx, &site_id, true).await?;
    if !account_scope.is_empty() {
        store::verify_visible_account(&mut tx, &site_id, account_scope, actor.id).await?;
    }
    let keys = service.keys.as_ref().ok_or(Failure::Unavailable)?;
    let grant = store::check_for_save(&mut tx, &site_id, account_scope, &url, &draft).await?;
    let now = store::now(&mut tx).await?;
    let binding = Binding {
        site_id: &site_id,
        account_id: draft.account_id.as_deref(),
        cookie: &session.cookie,
        url: &url,
        draft: &draft,
        grant: &grant,
    };
    let verified_at = DateTime::from_timestamp(binding.check(keys, &proof, now)?, 0)
        .ok_or(Failure::TestRequired)?;
    let version = expected_version + 1;
    let sealed = seal(keys, &site_id, account_scope, &url, &draft, version)?;
    store::write(
        &mut tx,
        &site_id,
        account_scope,
        expected_version,
        Connection {
            api_base_url: url.to_string(),
            method,
            verified_at,
        },
        &sealed,
    )
    .await?;
    store::audit(
        &mut tx,
        actor.id,
        &site_id,
        account_scope,
        "save",
        "committed",
        version,
    )
    .await?;
    session.identity.activity(&mut tx).await?;
    if let Some(account) = &draft.account_id {
        sync::enqueue(&mut tx, &site_id, account, actor.id, None).await?;
    }
    let response = store::view(&mut tx, site_id, draft.account_id, true).await?;
    tx.commit().await?;
    Ok(Json(response))
}
