use api_manger_access::{
    Access, Error, Secret, SessionToken,
    postgres::{PostgresStore, SetupLink},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::net::SocketAddr;

#[derive(Clone)]
pub struct AuthConfig {
    origin: String,
    insecure_loopback: bool,
    setup: Option<SetupLink>,
}
impl AuthConfig {
    pub fn parse(
        origin: &str,
        insecure_loopback: bool,
        bind: SocketAddr,
    ) -> Result<Self, &'static str> {
        let invalid = "AUTH_ORIGIN 必须是精确的 HTTPS origin；HTTP 例外必须显式开启且 origin 和监听地址均为回环";
        let url = url::Url::parse(origin).map_err(|_| invalid)?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
            || url.origin().ascii_serialization() != origin
        {
            return Err(invalid);
        }
        let loopback = match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain("localhost")) => true,
            _ => false,
        };
        if insecure_loopback {
            if url.scheme() != "http"
                || !loopback
                || !bind.ip().is_loopback()
                || url.port_or_known_default() != Some(bind.port())
            {
                return Err(invalid);
            }
        } else if url.scheme() != "https" {
            return Err(invalid);
        }
        Ok(Self {
            origin: origin.to_owned(),
            insecure_loopback,
            setup: None,
        })
    }

    pub fn from_env(bind: SocketAddr) -> Result<Self, &'static str> {
        let origin = match std::env::var("AUTH_ORIGIN") {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => "https://localhost".into(),
            Err(_) => return Err("AUTH_ORIGIN 编码无效"),
        };
        let insecure = match std::env::var("AUTH_INSECURE_LOOPBACK") {
            Err(std::env::VarError::NotPresent) => false,
            Ok(v) if v == "1" => true,
            _ => return Err("AUTH_INSECURE_LOOPBACK 只能显式设为 1，正式环境请移除此变量"),
        };
        let config = Self::parse(&origin, insecure, bind)?;
        let invalid = "SETUP_LINK_CONFIG_INVALID";
        match (
            std::env::var("API_MANGER_SETUP_SHA256"),
            std::env::var("API_MANGER_SETUP_EXPIRES_AT"),
        ) {
            (Err(std::env::VarError::NotPresent), Err(std::env::VarError::NotPresent)) => {
                Ok(config)
            }
            (Ok(digest), Ok(expiry)) if !insecure && expiry.bytes().all(|b| b.is_ascii_digit()) => {
                let link = SetupLink::new(digest, expiry.parse().map_err(|_| invalid)?)
                    .map_err(|_| invalid)?;
                Ok(Self {
                    setup: Some(link),
                    ..config
                })
            }
            _ => Err(invalid),
        }
    }

    fn cookie_name(&self) -> &'static str {
        if self.insecure_loopback {
            "api_manger_local_session"
        } else {
            "__Host-api_manger_session"
        }
    }
    fn cookie(&self, token: &str, clear: bool) -> String {
        format!(
            "{}={}; Path=/; {}HttpOnly; SameSite=Strict; Max-Age={}",
            self.cookie_name(),
            token,
            if self.insecure_loopback {
                ""
            } else {
                "Secure; "
            },
            if clear { 0 } else { 43200 }
        )
    }

    pub(crate) fn check_origin(&self, headers: &HeaderMap) -> Result<(), HttpError> {
        let mut origins = headers.get_all(header::ORIGIN).iter();
        let exact = origins.next().and_then(|v| v.to_str().ok()) == Some(self.origin.as_str())
            && origins.next().is_none();
        let same_site = headers
            .get("sec-fetch-site")
            .is_none_or(|v| v == "same-origin" || v == "none");
        if exact && same_site {
            Ok(())
        } else {
            Err(HttpError(Error::Forbidden))
        }
    }
    /// GET 缺少 Origin 时只接受明确 same-origin，重复来源头一律拒绝。
    pub(crate) fn check_read_origin(&self, headers: &HeaderMap) -> Result<(), HttpError> {
        let origins: Vec<_> = headers.get_all(header::ORIGIN).iter().collect();
        let sites: Vec<_> = headers.get_all("sec-fetch-site").iter().collect();
        let source_ok = match origins.as_slice() {
            [] => sites.as_slice() == [&HeaderValue::from_static("same-origin")],
            [origin] => origin.to_str().ok() == Some(self.origin.as_str()),
            _ => false,
        };
        let site_ok = match sites.as_slice() {
            [] => true,
            [site] => *site == "same-origin" || *site == "none",
            _ => false,
        };
        if source_ok && site_ok {
            Ok(())
        } else {
            Err(HttpError(Error::Forbidden))
        }
    }
    pub(crate) fn session(&self, headers: &HeaderMap) -> Result<Secret, HttpError> {
        let mut values = headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .filter(|(name, _)| *name == self.cookie_name())
            .map(|(_, value)| value);
        let value = values.next().ok_or(HttpError(Error::Unauthenticated))?;
        if values.next().is_some() {
            return Err(HttpError(Error::Unauthenticated));
        }
        Ok(Secret::new(value.into()))
    }
}

#[derive(Clone)]
struct AuthState {
    pool: PgPool,
    access: Access<PostgresStore>,
    config: AuthConfig,
}
pub fn router(pool: PgPool, config: AuthConfig) -> Router {
    let mut routes = Router::new();
    if config.setup.is_some() {
        routes = routes
            .route("/api/v1/auth/setup/check", post(check_setup))
            .route(
                "/api/v1/auth/setup",
                post(initialize).layer(DefaultBodyLimit::max(16384)),
            );
    }
    routes
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/session", get(current))
        .route("/api/v1/auth/logout", post(logout))
        .layer(DefaultBodyLimit::max(4096))
        .with_state(AuthState {
            pool: pool.clone(),
            access: Access::new(PostgresStore::new(pool)),
            config,
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    login: String,
    password: Secret,
}
#[derive(Serialize)]
struct Status {
    status: &'static str,
}
pub(crate) struct HttpError(pub(crate) Error);
impl From<Error> for HttpError {
    fn from(value: Error) -> Self {
        Self(value)
    }
}
impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        let (code, message) = match self.0 {
            Error::InvalidInput => (StatusCode::BAD_REQUEST, "invalid_request"),
            Error::Unauthenticated => (StatusCode::UNAUTHORIZED, "unauthenticated"),
            Error::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            Error::AlreadyInitialized => (StatusCode::CONFLICT, "already_initialized"),
            Error::StaleVersion => (StatusCode::CONFLICT, "stale_version"),
            Error::LastAdministrator => (StatusCode::CONFLICT, "last_administrator"),
            Error::RateLimited => (StatusCode::TOO_MANY_REQUESTS, "try_later"),
            Error::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
        let mut response = (code, Json(Status { status: message })).into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if code == StatusCode::TOO_MANY_REQUESTS {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        }
        response
    }
}
fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkCheck {
    token: Secret,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InitialAdmin {
    token: Secret,
    login: String,
    password: Secret,
    confirmation: Secret,
}

impl AuthConfig {
    fn setup_link(
        &self,
        headers: &HeaderMap,
        uri: &axum::http::Uri,
    ) -> Result<&SetupLink, HttpError> {
        self.check_origin(headers)?;
        if uri.query().is_some() {
            return Err(HttpError(Error::InvalidInput));
        }
        self.setup.as_ref().ok_or(HttpError(Error::Forbidden))
    }
}

async fn check_setup(
    State(state): State<AuthState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Result<Json<LinkCheck>, JsonRejection>,
) -> Result<Response, HttpError> {
    let link = state.config.setup_link(&headers, &uri)?;
    let Json(input) = body.map_err(|_| HttpError(Error::InvalidInput))?;
    state.access.check_setup(link, &input.token).await?;
    Ok(no_store(StatusCode::NO_CONTENT.into_response()))
}

async fn initialize(
    State(state): State<AuthState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Result<Json<InitialAdmin>, JsonRejection>,
) -> Result<Response, HttpError> {
    let link = state.config.setup_link(&headers, &uri)?;
    let Json(input) = body.map_err(|_| HttpError(Error::InvalidInput))?;
    let token = state
        .access
        .initialize_from_link(
            link,
            input.token,
            &input.login,
            input.password,
            input.confirmation,
        )
        .await?;
    authenticated(&state.config, token)
}

async fn login(
    State(state): State<AuthState>,
    headers: HeaderMap,
    body: Result<Json<Login>, JsonRejection>,
) -> Result<Response, HttpError> {
    state.config.check_origin(&headers)?;
    let Json(input) = body.map_err(|_| HttpError(Error::InvalidInput))?;
    // 忽略既有 cookie；新身份完全由本次密码验证决定，永不复用客户端会话 ID。
    let token = state.access.login(&input.login, input.password).await?;
    authenticated(&state.config, token)
}

fn authenticated(config: &AuthConfig, token: SessionToken) -> Result<Response, HttpError> {
    let mut response = Json(Status {
        status: "authenticated",
    })
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&config.cookie(token.as_str(), false))
            .map_err(|_| HttpError(Error::Unavailable))?,
    );
    Ok(no_store(response))
}
async fn current(
    State(state): State<AuthState>,
    headers: HeaderMap,
) -> Result<Response, HttpError> {
    let token = state.config.session(&headers)?;
    let actor = state.access.current(&token).await?;
    let mut body = serde_json::json!(actor);
    if let Some((instance_id, stable_key)) = sqlx::query_as::<_, (i64, String)>(
        "SELECT instance_id, stable_key FROM access_personal_scope WHERE actor_id=$1",
    )
    .bind(actor.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| HttpError(Error::Unavailable))?
    {
        body["personal"] =
            serde_json::json!({"instance_id": instance_id, "stable_key": stable_key});
    }
    Ok(no_store(Json(body).into_response()))
}
async fn logout(State(state): State<AuthState>, headers: HeaderMap) -> Result<Response, HttpError> {
    state.config.check_origin(&headers)?;
    let token = state.config.session(&headers)?;
    state.access.logout(&token).await?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&state.config.cookie("", true))
            .map_err(|_| HttpError(Error::Unavailable))?,
    );
    Ok(no_store(response))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn setup_routes_are_opt_in_and_require_same_origin() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://localhost/fixture")
            .unwrap();
        pool.close().await;
        let mut config = AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap();
        let disabled = router(pool.clone(), config.clone());
        config.setup = Some(SetupLink::new("a".repeat(64), 1).unwrap());
        let enabled = router(pool, config);
        for path in ["/api/v1/auth/setup", "/api/v1/auth/setup/check"] {
            let request = || {
                Request::post(path)
                    .header("origin", "https://other.test")
                    .body(Body::empty())
                    .unwrap()
            };
            assert_eq!(
                disabled.clone().oneshot(request()).await.unwrap().status(),
                StatusCode::NOT_FOUND
            );
            let response = enabled.clone().oneshot(request()).await.unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            assert!(!response.headers().contains_key(header::SET_COOKIE));
        }
    }

    #[test]
    fn read_origin_rejects_cross_site_absent_and_duplicate_headers() {
        let auth = AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap();
        let mut headers = HeaderMap::new();
        assert!(auth.check_read_origin(&headers).is_err());
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(auth.check_read_origin(&headers).is_ok());
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://other.test"),
        );
        assert!(auth.check_read_origin(&headers).is_err());
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://localhost"),
        );
        assert!(auth.check_read_origin(&headers).is_ok());
        headers.append(
            header::ORIGIN,
            HeaderValue::from_static("https://localhost"),
        );
        assert!(auth.check_read_origin(&headers).is_err());
        headers.remove(header::ORIGIN);
        headers.append("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(auth.check_read_origin(&headers).is_err());
    }
    #[test]
    fn http_exception_is_explicit_and_loopback_only() {
        let bind = "127.0.0.1:8080".parse().unwrap();
        assert!(AuthConfig::parse("http://localhost:8080", false, bind).is_err());
        assert!(AuthConfig::parse("http://example.com:8080", true, bind).is_err());
        assert!(
            AuthConfig::parse(
                "http://localhost:8080",
                true,
                "0.0.0.0:8080".parse().unwrap()
            )
            .is_err()
        );
        assert!(AuthConfig::parse("http://localhost:9999", true, bind).is_err());
        assert!(AuthConfig::parse("https://localhost/", false, bind).is_err());
        let local = AuthConfig::parse("http://localhost:8080", true, bind).unwrap();
        assert!(
            local
                .cookie("test", false)
                .contains("HttpOnly; SameSite=Strict")
        );
        assert!(!local.cookie("test", false).contains("Secure"));
        assert_eq!(local.cookie_name(), "api_manger_local_session");
        let secure = AuthConfig::parse("https://localhost", false, bind).unwrap();
        assert!(
            secure
                .cookie("test", false)
                .contains("Secure; HttpOnly; SameSite=Strict")
        );
        assert!(secure.cookie("", true).contains("Max-Age=0"));
    }
}
