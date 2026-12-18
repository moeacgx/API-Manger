use std::sync::Arc;

use api_manger_catalog::{
    Catalog, CatalogIndexRules, CreateSite, CreateTag, CreateVendor, Error, GroupCatalogQuery,
    LineSearch, ModelVendorRuleQuery, SaveGroupModelVendor, SaveModelVendorRule, SiteSearch,
    domain::QuoteInput,
};
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
pub mod agent_model_connection;
pub mod auth;
pub mod consultation_http;
pub mod credential_commands;
mod finance_http;
mod intake_http;
#[cfg(feature = "isolated-loss-fixture")]
pub mod isolated_finance;
pub mod knowledge_http;
pub mod knowledge_quality;
mod metadata_http;
#[cfg(feature = "migration-control-test")]
mod migration_http;
mod operations_home;
mod ops_agent_http;
mod quality_http;
mod setup_http;
pub mod site_api_connection;
pub mod static_assets;
mod taxonomy_http;
pub mod traffic_history;

#[cfg(test)]
mod classification_tests;

#[derive(Clone)]
struct AppState {
    pool: PgPool,
    catalog: Catalog,
    intake: api_manger_intake::Intake,
    quality: api_manger_quality_jobs::QualityJobs,
    discovery: api_manger_discovery::Discovery,
    discovery_fetcher: Arc<api_manger_discovery::fetch::Fetcher>,
    discovery_sources: Arc<Vec<api_manger_discovery::SourceConfig>>,
    finance: api_manger_finance::home::HomeReader<finance_http::FinancePorts>,
    finance_enabled: bool,
    auth: auth::AuthConfig,
    #[cfg(any(test, feature = "m1-path-fixture"))]
    admin_token: Option<Arc<str>>,
    #[cfg(any(test, feature = "m1-path-fixture"))]
    allow_authorization_fixture: bool,
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

#[derive(Serialize)]
struct ErrorBody {
    error: ErrorDetail,
}
#[derive(Serialize)]
struct ErrorDetail {
    code: &'static str,
    message: &'static str,
}

struct HttpError(Error);
impl From<Error> for HttpError {
    fn from(error: Error) -> Self {
        Self(error)
    }
}
impl IntoResponse for HttpError {
    fn into_response(self) -> Response<Body> {
        let (status, code, message) = match self.0 {
            Error::Unauthenticated => (StatusCode::UNAUTHORIZED, "unauthenticated", "需要有效会话"),
            Error::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "无权访问"),
            Error::Invalid => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_input",
                "请求内容无效",
            ),
            Error::NotFound => (StatusCode::NOT_FOUND, "not_found", "目录记录不存在"),
            Error::Conflict => (StatusCode::CONFLICT, "conflict", "目录记录存在冲突"),
            Error::Unavailable => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "unavailable",
                "目录暂不可用",
            ),
        };
        (
            status,
            Json(ErrorBody {
                error: ErrorDetail { code, message },
            }),
        )
            .into_response()
    }
}

pub fn router(pool: PgPool) -> Router {
    router_with_auth(
        pool,
        auth::AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().expect("固定回环地址"),
        )
        .expect("固定 HTTPS origin"),
    )
}
pub fn router_with_auth(pool: PgPool, config: auth::AuthConfig) -> Router {
    router_with_auth_and_finance(
        pool,
        config,
        std::env::var("API_MANGER_FINANCE_READ_ENABLED").as_deref() == Ok("true"),
    )
}

/// 由服务端组合根显式启用仅 Cookie 可读的财务 GET 接口。
pub fn router_with_auth_and_finance(
    pool: PgPool,
    config: auth::AuthConfig,
    finance_enabled: bool,
) -> Router {
    router_with_configuration(pool, config, None, finance_enabled)
}

fn router_with_configuration(
    pool: PgPool,
    config: auth::AuthConfig,
    credential_writes: Option<setup_http::Writes>,
    finance_enabled: bool,
) -> Router {
    let (fetcher, fetch_sources) = parse_fetch_sources();
    let mut sources = std::env::var("API_MANGER_DISCOVERY_SOURCES_JSON")
        .ok()
        .filter(|text| text.len() <= 32768)
        .and_then(|text| {
            serde_json::from_str::<Vec<api_manger_discovery::SourceConfig>>(&text).ok()
        })
        .filter(|sources| {
            let mut ids = std::collections::BTreeSet::new();
            sources.len() <= 32
                && sources
                    .iter()
                    .all(|s| s.validate().is_ok() && ids.insert(&s.id))
        })
        .unwrap_or_default();
    sources.extend(fetch_sources);
    let mut configured_ids = std::collections::BTreeSet::new();
    if sources.len() > 32
        || !sources
            .iter()
            .all(|source| configured_ids.insert(source.id.as_str()))
    {
        sources.clear();
    }
    router_configured(
        pool,
        config,
        sources,
        fetcher,
        credential_writes,
        finance_enabled,
        #[cfg(any(test, feature = "m1-path-fixture"))]
        None,
    )
}

/// 仅供合成隔离夹具显式装配；默认产品路由不会注册迁移端点。
#[cfg(feature = "migration-control-test")]
pub fn router_with_migration_control(
    pool: PgPool,
    config: auth::AuthConfig,
    scope: &str,
) -> Result<Router, &'static str> {
    if !api_manger_catalog::domain::valid_key(scope) {
        return Err("隔离迁移 scope 必须是固定稳定键");
    }
    let migration = migration_http::router(pool.clone(), config.clone(), scope.to_owned());
    Ok(router_configured(
        pool,
        config,
        Vec::new(),
        Arc::new(api_manger_discovery::fetch::Fetcher::new(Vec::new()).expect("空采集配置")),
        None,
        false,
        #[cfg(any(test, feature = "m1-path-fixture"))]
        None,
    )
    .merge(migration))
}

/// 来源配置来自服务端启动配置，不接受浏览器提交权限声明。
pub fn router_with_sources(
    pool: PgPool,
    config: auth::AuthConfig,
    sources: Vec<api_manger_discovery::SourceConfig>,
) -> Router {
    router_configured(
        pool,
        config,
        sources,
        Arc::new(api_manger_discovery::fetch::Fetcher::new(Vec::new()).expect("空采集配置")),
        None,
        std::env::var("API_MANGER_FINANCE_READ_ENABLED").as_deref() == Ok("true"),
        #[cfg(any(test, feature = "m1-path-fixture"))]
        None,
    )
}

#[cfg(feature = "postgres-integration")]
pub fn router_with_fixture_fetcher(
    pool: PgPool,
    config: auth::AuthConfig,
    sources: Vec<api_manger_discovery::SourceConfig>,
    fetcher: api_manger_discovery::fetch::Fetcher,
) -> Router {
    router_configured(
        pool,
        config,
        sources,
        Arc::new(fetcher),
        None,
        false,
        #[cfg(any(test, feature = "m1-path-fixture"))]
        None,
    )
}

#[cfg(test)]
fn router_with_admin(pool: PgPool, admin_token: Option<Arc<str>>) -> Router {
    router_with_discovery(pool, admin_token, Vec::new())
}
#[cfg(test)]
fn router_with_discovery(
    pool: PgPool,
    admin_token: Option<Arc<str>>,
    sources: Vec<api_manger_discovery::SourceConfig>,
) -> Router {
    router_configured(
        pool,
        auth::AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap(),
        sources,
        Arc::new(api_manger_discovery::fetch::Fetcher::new(Vec::new()).unwrap()),
        None,
        false,
        admin_token,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FetchGrantInput {
    source: api_manger_discovery::SourceConfig,
    stable_id: String,
    name: String,
    origin: String,
    documentation_reference: String,
    #[serde(default)]
    icon_path: Option<String>,
    #[serde(default)]
    icon_permission_reference: Option<String>,
}

fn parse_fetch_sources() -> (
    Arc<api_manger_discovery::fetch::Fetcher>,
    Vec<api_manger_discovery::SourceConfig>,
) {
    let parsed = std::env::var("API_MANGER_DISCOVERY_FETCH_GRANTS_JSON")
        .ok()
        .filter(|text| text.len() <= 32768)
        .and_then(|text| serde_json::from_str::<Vec<FetchGrantInput>>(&text).ok());
    let Some(inputs) = parsed.filter(|inputs| inputs.len() <= 32) else {
        return (
            Arc::new(api_manger_discovery::fetch::Fetcher::new(Vec::new()).unwrap()),
            Vec::new(),
        );
    };
    let mut grants = Vec::new();
    let mut sources = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    for mut input in inputs {
        if input.source.acquisition != api_manger_discovery::Acquisition::ServerFetch
            || !ids.insert(input.source.id.clone())
        {
            return (
                Arc::new(api_manger_discovery::fetch::Fetcher::new(Vec::new()).unwrap()),
                Vec::new(),
            );
        }
        let grant = api_manger_discovery::fetch::OriginalSiteGrant::new(
            input.source.clone(),
            input.stable_id,
            input.name,
            &input.origin,
            input.documentation_reference,
        );
        let Ok(mut grant) = grant else {
            return (
                Arc::new(api_manger_discovery::fetch::Fetcher::new(Vec::new()).unwrap()),
                Vec::new(),
            );
        };
        match (
            input.icon_path.take(),
            input.icon_permission_reference.take(),
        ) {
            (Some(path), Some(reference)) => match grant.with_icon(&path, reference) {
                Ok(next) => grant = next,
                Err(_) => {
                    return (
                        Arc::new(api_manger_discovery::fetch::Fetcher::new(Vec::new()).unwrap()),
                        Vec::new(),
                    );
                }
            },
            (None, None) => {}
            _ => {
                return (
                    Arc::new(api_manger_discovery::fetch::Fetcher::new(Vec::new()).unwrap()),
                    Vec::new(),
                );
            }
        }
        sources.push(input.source);
        grants.push(grant);
    }
    let fetcher = match api_manger_discovery::fetch::Fetcher::new(grants) {
        Ok(fetcher) => fetcher,
        Err(_) => {
            return (
                Arc::new(api_manger_discovery::fetch::Fetcher::new(Vec::new()).unwrap()),
                Vec::new(),
            );
        }
    };
    (Arc::new(fetcher), sources)
}

pub async fn activate_discovery_fetch_config(pool: &PgPool) -> Result<(), Error> {
    let (fetcher, sources) = parse_fetch_sources();
    let versions = sources
        .into_iter()
        .map(|source| {
            let version = fetcher.config_version(&source.id).ok_or(Error::Invalid)?;
            let icon_valid = fetcher.icon_permissioned(&source.id, &version);
            Ok((source, version, icon_valid))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    api_manger_discovery::Discovery::new(pool.clone())
        .activate_fetch_sources(&versions)
        .await
}

fn router_configured(
    pool: PgPool,
    config: auth::AuthConfig,
    sources: Vec<api_manger_discovery::SourceConfig>,
    fetcher: Arc<api_manger_discovery::fetch::Fetcher>,
    credential_writes: Option<setup_http::Writes>,
    finance_enabled: bool,
    #[cfg(any(test, feature = "m1-path-fixture"))] admin_token: Option<Arc<str>>,
) -> Router {
    let state = AppState {
        catalog: Catalog::new(pool.clone()),
        intake: api_manger_intake::Intake::new(pool.clone()),
        quality: api_manger_quality_jobs::QualityJobs::worker(pool.clone()),
        discovery: api_manger_discovery::Discovery::new(pool.clone()),
        discovery_fetcher: fetcher,
        discovery_sources: Arc::new(sources),
        finance: api_manger_finance::home::HomeReader::new(
            pool.clone(),
            finance_enabled.then_some(finance_http::FinancePorts::default()),
        ),
        finance_enabled,
        pool: pool.clone(),
        auth: config.clone(),
        #[cfg(any(test, feature = "m1-path-fixture"))]
        admin_token,
        #[cfg(any(test, feature = "m1-path-fixture"))]
        allow_authorization_fixture: (cfg!(test) || cfg!(feature = "m1-path-fixture"))
            && std::env::var("API_MANGER_ENABLE_AUTH_FIXTURE").as_deref() == Ok("true"),
    };
    let discovery = Router::new()
        .route("/api/v1/discovery/sources", get(discovery_capabilities))
        .route(
            "/api/v1/discovery/sources/{id}/imports",
            post(import_discovery),
        )
        .route(
            "/api/v1/discovery/sources/{id}/receipts",
            get(discovery_receipts),
        )
        .route(
            "/api/v1/discovery/sources/{id}/refresh",
            post(refresh_discovery).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/v1/discovery/sources/{id}/operations/{operation_id}",
            get(discovery_fetch_operation),
        )
        .layer(DefaultBodyLimit::max(1_048_576));
    let admin = Router::new()
        .merge(discovery)
        .route("/api/v1/catalog/sites", get(sites).post(create_site))
        .route("/api/v1/catalog/imported-channels", get(imported_channels))
        .route(
            "/api/v1/catalog/sites/{id}/accounts",
            get(site_accounts).post(add_account),
        )
        .route(
            "/api/v1/catalog/sites/{id}/accounts/{account_id}/token-history",
            get(token_history),
        )
        .route(
            "/api/v1/catalog/sites/{id}/accounts/{account_id}/resolve-legacy",
            post(resolve_legacy_account),
        )
        .route(
            "/api/v1/catalog/sites/{id}/accounts/{account_id}",
            put(rename_account),
        )
        .route(
            "/api/v1/catalog/sites/{id}/accounts/{account_id}/groups/manual",
            post(account_group),
        )
        .route("/api/v1/catalog/model-vendors", put(set_model_vendor))
        .route(
            "/api/v1/catalog/model-vendor-rules",
            get(model_vendor_rule).put(save_model_vendor_rule),
        )
        .route("/api/v1/catalog/groups/ranking", get(group_ranking))
        .route(
            "/api/v1/catalog/index-settings",
            get(index_settings).put(save_index_settings),
        )
        .route(
            "/api/v1/catalog/index-settings/preview",
            post(preview_index_settings),
        )
        .route("/api/v1/catalog/models", get(model_directory))
        .route("/api/v1/catalog/vendors", get(vendors).post(create_vendor))
        .route(
            "/api/v1/catalog/groups/{id}/vendor-attributions",
            get(group_vendor_attributions).put(save_group_vendor_attribution),
        )
        .route("/api/v1/catalog/sites/{id}", get(site_detail))
        .route(
            "/api/v1/catalog/sites/{id}/sources",
            get(site_source_history),
        )
        .route("/api/v1/catalog/sites/{id}/icon", get(site_icon))
        .route("/api/v1/catalog/sites/{id}/collect", post(collect_site))
        .route("/api/v1/catalog/aliases", post(add_alias))
        .route(
            "/api/v1/catalog/ambiguities/{id}/resolve",
            post(resolve_ambiguity),
        )
        .route("/api/v1/catalog/tags", get(tags).post(create_tag))
        .route("/api/v1/catalog/groups/{id}/classification", put(classify))
        .route("/api/v1/catalog/lines", get(lines))
        .route("/api/v1/catalog/lines/{id}/eligibility", get(eligibility))
        .route("/api/v1/catalog/lines/{id}/quote", post(add_quote))
        .merge(intake_http::routes())
        .merge(taxonomy_http::routes())
        .merge(quality_http::routes());
    #[cfg(any(test, feature = "m1-path-fixture"))]
    let admin = admin
        .route(
            "/api/v1/catalog/sites/{id}/authorization",
            put(set_authorization),
        )
        .route("/api/v1/catalog/sites/{id}/groups", post(create_group))
        .route("/api/v1/catalog/groups/{id}/suggestions", post(suggest))
        .route("/api/v1/catalog/groups/{group_id}/lines", post(insert_line));
    let admin = admin.route_layer(middleware::from_fn_with_state(state.clone(), require_admin));
    Router::new()
        .route("/api/v1/health/live", get(live))
        .route("/api/v1/health/ready", get(ready))
        .route("/api/v1/operations/home", get(operations_home::home))
        .route("/api/v1/finance/home", get(finance_http::home))
        .route("/api/v1/finance/targets", get(finance_http::targets))
        .route(
            "/api/v1/finance/targets/{target}",
            get(finance_http::detail),
        )
        .merge(admin)
        .merge(metadata_http::routes(state.clone()))
        .with_state(state)
        .merge(site_api_connection::routes(pool.clone(), config.clone()))
        .merge(traffic_history::router(
            pool.clone(),
            config.clone(),
            traffic_history::TrafficHistoryConfig::from_env(),
        ))
        .merge(knowledge_http::router(config.clone()))
        .merge(ops_agent_http::router(pool.clone(), config.clone()))
        .merge(consultation_http::router(config.clone()))
        .merge(agent_model_connection::router(config.clone()))
        .merge(auth::router(pool.clone(), config.clone()))
        .merge(setup_http::router(pool, config, credential_writes))
}

/// 受信进程组装入口；默认 router 不启用任何凭据验证器。
pub fn router_with_trusted_credentials(
    pool: PgPool,
    config: auth::AuthConfig,
    keys: api_manger_access::credentials::KeyRing,
    validators: credential_commands::TrustedValidators,
) -> Result<Router, api_manger_access::credentials::Reason> {
    let writes = credential_commands::CredentialCommands::registered(
        api_manger_access::postgres::PostgresStore::new(pool.clone()),
        keys,
        validators,
    )?;
    Ok(router_with_configuration(
        pool,
        config,
        Some(Arc::new(writes)),
        std::env::var("API_MANGER_FINANCE_READ_ENABLED").as_deref() == Ok("true"),
    ))
}

/// 显式可信安装组装：默认 main 不调用；KeyRing 必须由受保护部署配置传入。
/// 安装配置更新只能经 PostgresPatAuthority，不暴露新的 HTTP 路由。
pub fn router_with_installed_upstream_pat(
    pool: PgPool,
    config: auth::AuthConfig,
    keys: api_manger_access::credentials::KeyRing,
) -> Result<Router, api_manger_access::credentials::Reason> {
    let authority =
        api_manger_access::credentials::installation::PostgresPatAuthority::new(pool.clone());
    let validator = api_manger_discovery::upstream_admin::InstalledPatValidator::new(authority);
    let writes = credential_commands::CredentialCommands::installed_upstream(
        api_manger_access::postgres::PostgresStore::new(pool.clone()),
        keys,
        validator,
    )?;
    Ok(router_with_configuration(
        pool,
        config,
        Some(Arc::new(writes)),
        std::env::var("API_MANGER_FINANCE_READ_ENABLED").as_deref() == Ok("true"),
    ))
}

async fn import_discovery(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    Json(request): Json<api_manger_discovery::ImportRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let config = state
        .discovery_sources
        .iter()
        .find(|s| s.id == id)
        .ok_or(Error::NotFound)?;
    let receipt = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        state.discovery.import(config, request),
    )
    .await
    .map_err(|_| Error::Unavailable)??;
    Ok(Json(receipt))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefreshDiscoveryInput {
    operation_id: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct SiteSourcesQuery {
    source_id: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
}

async fn discovery_capabilities(
    Extension(state): Extension<AppState>,
) -> Result<impl IntoResponse, HttpError> {
    let sources = state
        .discovery_sources
        .iter()
        .map(|source| {
            let config_version = state.discovery_fetcher.config_version(&source.id);
            let icon_available = config_version.as_deref().is_some_and(|version| {
                state
                    .discovery_fetcher
                    .icon_permissioned(&source.id, version)
            });
            serde_json::json!({
                "id":source.id,
                "kind":source.kind,
                "enabled":source.enabled,
                "permission_configured":source.permission!=api_manger_discovery::Permission::Missing
                    && !source.permission_reference.trim().is_empty()
                    && source.permission_expires_at.is_none_or(|expires|expires>chrono::Utc::now()),
                "acquisition":source.acquisition,
                "refresh_available":config_version.is_some(),
                "icon_available":icon_available,
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(
        serde_json::json!({"providers":api_manger_discovery::fetch::provider_capabilities(),"sources":sources}),
    ))
}

async fn refresh_discovery(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    body: Result<Json<RefreshDiscoveryInput>, axum::extract::rejection::JsonRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Json(input) = body.map_err(|_| HttpError(Error::Invalid))?;
    let config = state
        .discovery_sources
        .iter()
        .find(|source| source.id == id)
        .ok_or(Error::NotFound)?;
    let config_version = state
        .discovery_fetcher
        .config_version(&id)
        .ok_or(Error::NotFound)?;
    let reservation = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        state
            .discovery
            .reserve_fetch(config, &input.operation_id, &config_version),
    )
    .await
    .map_err(|_| HttpError(Error::Unavailable))??;
    if reservation.should_execute() {
        let start = state
            .discovery
            .start_fetch(config, &input.operation_id, &config_version)
            .await?;
        if start {
            let fetched = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                state.discovery_fetcher.collect(&id, &input.operation_id),
            )
            .await;
            match fetched {
                Ok(Ok(collected)) => {
                    let icon = collected.icon.cached.as_ref().map(|meta| {
                        (
                            meta.cache_reference.clone(),
                            meta.sha256.clone(),
                            meta.width,
                            meta.height,
                        )
                    });
                    let stable_id = collected.stable_id().map(str::to_owned);
                    let receipt = collected.import(&state.discovery).await?;
                    if let (
                        Some((reference, sha256, width, height)),
                        Some(stable_id),
                        Some(snapshot),
                    ) = (icon, stable_id, receipt.snapshots.first())
                        && let Some(bytes) = state.discovery_fetcher.icon_cache().read(&reference)
                        && api_manger_discovery::fetch::icon_digest(&bytes) == sha256
                    {
                        let _ = state
                            .catalog
                            .store_site_icon(api_manger_catalog::StoreSiteIcon {
                                site_id: &snapshot.site_id,
                                source_id: &id,
                                stable_id: &stable_id,
                                config_version: &config_version,
                                bytes: &bytes,
                                width,
                                height,
                            })
                            .await;
                    }
                }
                Ok(Err(failure)) => {
                    state
                        .discovery
                        .fail_fetch(config, &input.operation_id, &config_version, failure)
                        .await?;
                }
                Err(_) => { /* 已记 unknown；不重发可能已发送的请求。 */ }
            }
        }
    }
    let receipt = state
        .discovery
        .fetch_operation(&id, &input.operation_id)
        .await?;
    // 导入或失败回执事务已记录 discovery_fetch，不在 HTTP 层重复写成功审计。
    Ok(Json(receipt))
}

async fn discovery_fetch_operation(
    Extension(state): Extension<AppState>,
    Path((id, operation_id)): Path<(String, String)>,
) -> Result<impl IntoResponse, HttpError> {
    if !state.discovery_sources.iter().any(|source| source.id == id) {
        return Err(Error::NotFound.into());
    }
    Ok(Json(
        state.discovery.fetch_operation(&id, &operation_id).await?,
    ))
}

async fn site_source_history(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    Query(query): Query<SiteSourcesQuery>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(
        state
            .catalog
            .source_history(
                &id,
                query.source_id.as_deref(),
                query.cursor.as_deref(),
                query.limit.unwrap_or(10),
            )
            .await?,
    ))
}

async fn site_icon(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<Response, HttpError> {
    let site = state.catalog.site(&id).await?;
    let fallback = site.name.chars().next().unwrap_or('?').to_string();
    if let Some(bytes) = state.catalog.manual_site_icon(&id).await? {
        return Ok(icon_response(bytes));
    }
    let Some(icon) = state.catalog.site_icon(&id).await? else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"fallback_initial":fallback,"state":"unavailable"})),
        )
            .into_response());
    };
    if !state
        .discovery_fetcher
        .icon_permissioned(&icon.source_id, &icon.config_version)
        || api_manger_discovery::fetch::icon_digest(&icon.bytes) != icon.sha256
    {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"fallback_initial":fallback,"state":"unavailable"})),
        )
            .into_response());
    }
    Ok(icon_response(icon.bytes))
}

fn icon_response(bytes: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("image/png"),
    );
    response.headers_mut().insert(
        axum::http::header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    response
}
async fn discovery_receipts(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, HttpError> {
    if !state.discovery_sources.iter().any(|s| s.id == id) {
        return Err(Error::NotFound.into());
    }
    Ok(Json(state.discovery.receipts(&id).await?))
}

async fn require_admin(
    State(mut state): State<AppState>,
    headers: HeaderMap,
    mut request: axum::extract::Request,
    next: Next,
) -> Response {
    // 静态令牌仅编入单元测试；正式路由永远先要求 Cookie，不做失败降级。
    #[cfg(any(test, feature = "m1-path-fixture"))]
    if let Some(expected) = &state.admin_token {
        if headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            == Some(expected.as_ref())
        {
            request.extensions_mut().insert(state);
            return next.run(request).await;
        }
        return auth_error(StatusCode::UNAUTHORIZED, "unauthorized", "需要有效会话");
    }
    let identity = match state.auth.session(&headers).and_then(|token| {
        api_manger_access::authorization::RequestIdentity::from_cookie(&token)
            .map_err(auth::HttpError)
    }) {
        Ok(identity) => identity,
        Err(error) => return error.into_response(),
    };
    let write = !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    );
    if write && let Err(error) = state.auth.check_origin(&headers) {
        return error.into_response();
    }
    // 此处只做提前拒绝；写入模块在其自身事务内重新锁定全部权威权限。
    let intake_request = request.uri().path().starts_with("/api/v1/intake/");
    let favorite_request = request.uri().path().starts_with("/api/v1/catalog/sites/")
        && request.uri().path().ends_with("/favorite");
    let taxonomy_analysis_request = *request.method() == axum::http::Method::POST
        && request
            .extensions()
            .get::<axum::extract::MatchedPath>()
            .is_some_and(|path| path.as_str() == "/api/v1/catalog/groups/{id}/taxonomy/analyses");
    let result = async {
        let mut tx = state
            .pool
            .begin()
            .await
            .map_err(|_| api_manger_access::Error::Unavailable)?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await
            .map_err(|_| api_manger_access::Error::Unavailable)?;
        if taxonomy_analysis_request {
            let actor = identity.lock(&mut tx).await?;
            if actor.role != api_manger_access::Role::Administrator {
                return Err(api_manger_access::Error::Forbidden);
            }
        } else if intake_request {
            identity.lock(&mut tx).await?;
        } else {
            identity
                .installation(&mut tx, write && !favorite_request)
                .await?;
        }
        tx.commit()
            .await
            .map_err(|_| api_manger_access::Error::Unavailable)
    }
    .await;
    if let Err(error) = result {
        if error == api_manger_access::Error::Unavailable
            && request.uri().path() == "/api/v1/catalog/sites"
        {
            return auth_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "site_session_unavailable",
                "站点目录会话校验暂不可用",
            );
        }
        return auth::HttpError(error).into_response();
    }
    request.extensions_mut().insert(identity.clone());
    state.catalog = Catalog::authorized(state.pool.clone(), identity.clone());
    state.discovery =
        api_manger_discovery::Discovery::authorized(state.pool.clone(), identity.clone());
    state.quality =
        api_manger_quality_jobs::QualityJobs::authorized(state.pool.clone(), identity.clone());
    state.intake = api_manger_intake::Intake::authorized(state.pool.clone(), identity);
    request.extensions_mut().insert(state);
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

fn auth_error(status: StatusCode, code: &'static str, message: &'static str) -> Response {
    (
        status,
        Json(ErrorBody {
            error: ErrorDetail { code, message },
        }),
    )
        .into_response()
}

async fn live() -> Json<Health> {
    Json(Health { status: "live" })
}
async fn ready(State(state): State<AppState>) -> (StatusCode, Json<Health>) {
    if api_manger_runtime::database_ready(&state.pool).await {
        (StatusCode::OK, Json(Health { status: "ready" }))
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(Health {
                status: "not_ready",
            }),
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportedChannelsQuery {
    page: u32,
}

async fn imported_channels(
    Extension(state): Extension<AppState>,
    Query(q): Query<ImportedChannelsQuery>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.imported_channels(q.page).await?))
}

async fn site_accounts(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.site_accounts(&id).await?))
}

async fn token_history(
    Extension(state): Extension<AppState>,
    Path((id, account_id)): Path<(String, String)>,
    Query(query): Query<api_manger_catalog::TokenHistoryQuery>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(
        state.catalog.token_history(&id, &account_id, query).await?,
    ))
}

async fn add_account(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<api_manger_catalog::AccountEdit>,
) -> Result<impl IntoResponse, HttpError> {
    let account_id = String::new();
    Ok((
        StatusCode::CREATED,
        Json(state.catalog.edit_account(&id, account_id, input).await?),
    ))
}

async fn resolve_legacy_account(
    Extension(state): Extension<AppState>,
    Path((id, account_id)): Path<(String, String)>,
    Json(input): Json<api_manger_catalog::LegacyAccountResolve>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(
        state
            .catalog
            .resolve_legacy_account(&id, &account_id, input.expected_account_version)
            .await?,
    ))
}

async fn rename_account(
    Extension(state): Extension<AppState>,
    Path((id, account_id)): Path<(String, String)>,
    Json(input): Json<api_manger_catalog::AccountEdit>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(
        state.catalog.edit_account(&id, account_id, input).await?,
    ))
}

async fn account_group(
    Extension(state): Extension<AppState>,
    Path((id, account_id)): Path<(String, String)>,
    Json(input): Json<api_manger_catalog::ManualCreate>,
) -> Result<impl IntoResponse, HttpError> {
    let result = state
        .catalog
        .create_account_group(&id, &account_id, &input)
        .await?;
    Ok((StatusCode::CREATED, Json(result)))
}

async fn set_model_vendor(
    Extension(state): Extension<AppState>,
    Json(input): Json<SaveModelVendorRule>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.save_model_vendor_rule(input).await?))
}
async fn save_model_vendor_rule(
    Extension(state): Extension<AppState>,
    Json(input): Json<SaveModelVendorRule>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.save_model_vendor_rule(input).await?))
}
async fn model_vendor_rule(
    Extension(state): Extension<AppState>,
    Query(query): Query<ModelVendorRuleQuery>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.model_vendor_rule(&query).await?))
}

async fn sites(
    Extension(state): Extension<AppState>,
    Query(q): Query<SiteSearch>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.sites(&q).await?))
}
async fn model_directory(
    Extension(state): Extension<AppState>,
    Query(q): Query<GroupCatalogQuery>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.model_directory(&q).await?))
}
async fn group_ranking(
    Extension(state): Extension<AppState>,
    Query(q): Query<GroupCatalogQuery>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.group_catalog(&q).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveIndexSettings {
    expected_version: i64,
    rules: CatalogIndexRules,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewIndexSettings {
    page: u32,
    rules: CatalogIndexRules,
}

async fn index_settings(
    Extension(state): Extension<AppState>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.index_settings().await?))
}

async fn save_index_settings(
    Extension(state): Extension<AppState>,
    Json(input): Json<SaveIndexSettings>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(
        state
            .catalog
            .save_index_settings(input.expected_version, input.rules)
            .await?,
    ))
}

async fn preview_index_settings(
    Extension(state): Extension<AppState>,
    Json(input): Json<PreviewIndexSettings>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(
        state
            .catalog
            .preview_index_settings(input.rules, input.page)
            .await?,
    ))
}

async fn vendors(Extension(state): Extension<AppState>) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.vendors().await?))
}
async fn create_vendor(
    Extension(state): Extension<AppState>,
    Json(input): Json<CreateVendor>,
) -> Result<impl IntoResponse, HttpError> {
    Ok((
        StatusCode::CREATED,
        Json(state.catalog.create_vendor(input).await?),
    ))
}
async fn group_vendor_attributions(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.group_vendor_attributions(&id).await?))
}
async fn save_group_vendor_attribution(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<SaveGroupModelVendor>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(
        state.catalog.save_group_model_vendor(&id, input).await?,
    ))
}
async fn site_detail(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.site_detail(&id).await?))
}
async fn create_site(
    Extension(state): Extension<AppState>,
    Json(input): Json<CreateSite>,
) -> Result<impl IntoResponse, HttpError> {
    Ok((
        StatusCode::CREATED,
        Json(state.catalog.create_site(input).await?),
    ))
}
async fn collect_site(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.collect_site(&id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(any(test, feature = "m1-path-fixture"))]
struct Authorization {
    state: String,
}
#[cfg(any(test, feature = "m1-path-fixture"))]
async fn set_authorization(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<Authorization>,
) -> Result<impl IntoResponse, HttpError> {
    if !state.allow_authorization_fixture {
        return Err(HttpError(Error::NotFound));
    }
    state.catalog.set_authorization(&id, &input.state).await?;
    Ok(Json(state.catalog.site(&id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(any(test, feature = "m1-path-fixture"))]
struct NewGroup {
    upstream_key: String,
    name: String,
    description: String,
    listed: bool,
}
#[cfg(any(test, feature = "m1-path-fixture"))]
async fn create_group(
    Extension(state): Extension<AppState>,
    Path(site_id): Path<String>,
    Json(input): Json<NewGroup>,
) -> Result<impl IntoResponse, HttpError> {
    let id = state
        .catalog
        .insert_group(
            &site_id,
            &input.upstream_key,
            &input.name,
            &input.description,
            input.listed,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(serde_json::json!({ "id": id }))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Alias {
    site_id: String,
    entry_url: String,
}
async fn add_alias(
    Extension(state): Extension<AppState>,
    Json(input): Json<Alias>,
) -> Result<impl IntoResponse, HttpError> {
    state
        .catalog
        .add_alias(&input.site_id, &input.entry_url)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resolve {
    entry_url: String,
}
async fn resolve_ambiguity(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<Resolve>,
) -> Result<impl IntoResponse, HttpError> {
    state
        .catalog
        .resolve_ambiguity(&id, &input.entry_url)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn tags(Extension(state): Extension<AppState>) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(
        serde_json::json!({"items":state.catalog.tags().await?}),
    ))
}
async fn create_tag(
    Extension(state): Extension<AppState>,
    Json(input): Json<CreateTag>,
) -> Result<impl IntoResponse, HttpError> {
    Ok((
        StatusCode::CREATED,
        Json(state.catalog.create_tag(input).await?),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClassificationInput {
    expected_policy_version: Option<i64>,
    #[serde(deserialize_with = "Option::deserialize")]
    category_key: Option<String>,
    tag_keys: Vec<String>,
    expected_version: i64,
}
async fn classify(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<ClassificationInput>,
) -> Result<impl IntoResponse, HttpError> {
    let classification = api_manger_catalog::Classification {
        category_key: input.category_key,
        tag_keys: input.tag_keys,
    };
    state
        .catalog
        .classify_with_policy(
            &id,
            input.expected_version,
            classification,
            input.expected_policy_version,
        )
        .await?;
    Ok(Json(state.catalog.site_detail_for_group(&id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(any(test, feature = "m1-path-fixture"))]
struct Suggestion {
    tag_key: String,
    verdict: String,
    confidence: u8,
    reason: String,
    evidence: String,
}
#[cfg(any(test, feature = "m1-path-fixture"))]
async fn suggest(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<Suggestion>,
) -> Result<impl IntoResponse, HttpError> {
    state
        .catalog
        .suggest(
            &id,
            &input.tag_key,
            &input.verdict,
            input.confidence,
            &input.reason,
            &input.evidence,
        )
        .await?;
    Ok(StatusCode::CREATED)
}

async fn lines(
    Extension(state): Extension<AppState>,
    Query(q): Query<LineSearch>,
) -> Result<impl IntoResponse, HttpError> {
    Ok(Json(state.catalog.lines(&q).await?))
}
async fn eligibility(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<impl IntoResponse, HttpError> {
    let max = q
        .get("max_multiplier")
        .map(|v| v.parse().map_err(|_| Error::Invalid))
        .transpose()?;
    Ok(Json(state.catalog.eligibility(&id, max).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QuoteRequest {
    expected_version: i64,
    quote: QuoteInput,
}
async fn add_quote(
    Extension(state): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<QuoteRequest>,
) -> Result<impl IntoResponse, HttpError> {
    state
        .catalog
        .add_quote(&id, input.expected_version, input.quote)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(any(test, feature = "m1-path-fixture"))]
struct NewLine {
    model_key: String,
    model_name: String,
    listed: bool,
}
#[cfg(any(test, feature = "m1-path-fixture"))]
async fn insert_line(
    Extension(state): Extension<AppState>,
    Path(group_id): Path<String>,
    Json(input): Json<NewLine>,
) -> Result<impl IntoResponse, HttpError> {
    Ok((
        StatusCode::CREATED,
        Json(
            serde_json::json!({"id":state.catalog.insert_line(&group_id,&input.model_key,&input.model_name,input.listed).await?}),
        ),
    ))
}

/// 可信宿主显式安装；默认 router/main 不调用，不从环境、浏览器或网络发现后端。
pub fn install_taxonomy_inference(
    router: Router,
    adapter: api_manger_catalog::taxonomy::provider::StructuredAdapter,
) -> Router {
    router.layer(Extension(Arc::new(adapter)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "postgres-integration")]
    use api_manger_catalog::{Classification, Snapshot};
    use api_manger_runtime::DatabaseConfig;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;
    #[cfg(feature = "postgres-integration")]
    use {chrono::Utc, rust_decimal::Decimal, serde_json::json};

    async fn response(app: Router, path: &str, authorization: Option<&str>, status: StatusCode) {
        let mut builder = Request::builder().uri(path);
        if let Some(token) = authorization {
            builder = builder.header("authorization", token)
        }
        let response = app
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), status);
        if status == StatusCode::UNAUTHORIZED {
            let body = to_bytes(response.into_body(), 1024).await.unwrap();
            assert!(!String::from_utf8_lossy(&body).contains("secret"));
        }
    }

    #[tokio::test]
    async fn discovery_http_is_admin_only_bounded_and_requires_configured_source() {
        let pool = DatabaseConfig::parse("postgres://dev:fixture@127.0.0.1/dev")
            .unwrap()
            .pool();
        pool.close().await;
        let app = router_with_admin(pool, Some(Arc::from("discovery-fixture")));
        let req = |token: &str, body: String| {
            Request::builder()
                .method("POST")
                .uri("/api/v1/discovery/sources/missing/imports")
                .header("authorization", token)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap()
        };
        let body = serde_json::json!({"operation_id":"one","captured_at":"2026-12-01T00:00:00Z","status":"forbidden"}).to_string();
        assert_eq!(
            app.clone()
                .oneshot(req("Bearer wrong", body.clone()))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            app.clone()
                .oneshot(req("Bearer discovery-fixture", body))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        let custom_target = Request::builder()
            .method("POST")
            .uri("/api/v1/discovery/sources/missing/refresh")
            .header("authorization", "Bearer discovery-fixture")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"operation_id":"one","url":"https://127.0.0.1/"}"#,
            ))
            .unwrap();
        assert_eq!(
            app.clone().oneshot(custom_target).await.unwrap().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let no_target = Request::builder()
            .method("POST")
            .uri("/api/v1/discovery/sources/missing/refresh")
            .header("authorization", "Bearer discovery-fixture")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"operation_id":"one"}"#))
            .unwrap();
        assert_eq!(
            app.clone().oneshot(no_target).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        let capabilities = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/discovery/sources")
                    .header("authorization", "Bearer discovery-fixture")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(capabilities.status(), StatusCode::OK);
        assert_eq!(
            app.oneshot(req("Bearer discovery-fixture", "x".repeat(1_048_577)))
                .await
                .unwrap()
                .status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }

    #[tokio::test]
    async fn health_stays_public_and_catalog_requires_configured_admin() {
        let pool = DatabaseConfig::parse("postgres://dev:secret_marker@127.0.0.1/dev")
            .unwrap()
            .pool();
        pool.close().await;
        let app = router_with_admin(pool, None);
        response(app.clone(), "/api/v1/health/live", None, StatusCode::OK).await;
        response(
            app.clone(),
            "/api/v1/catalog/sites",
            None,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        let app = router_with_admin(
            DatabaseConfig::parse("postgres://dev:secret_marker@127.0.0.1/dev")
                .unwrap()
                .pool(),
            Some(Arc::from("test-secret")),
        );
        response(
            app,
            "/api/v1/catalog/sites",
            Some("Bearer wrong-secret"),
            StatusCode::UNAUTHORIZED,
        )
        .await;
    }

    #[tokio::test]
    async fn retired_snapshot_route_has_no_database_access() {
        let pool = DatabaseConfig::parse("postgres://dev:secret_marker@127.0.0.1/dev")
            .unwrap()
            .pool();
        pool.close().await;
        let app = router_with_admin(pool, Some(Arc::from("source-test-token")));
        for source_url in [
            "javascript:alert(1)",
            "data:text/html,<script>",
            "//source.example.test/item",
            "https://user@source.example.test/item",
            "https://user:password@source.example.test/item",
            "https://@source.example.test/item",
            "https:///missing-host",
            "not a url",
        ] {
            let body = serde_json::json!({
                "source": "discovery:configured_source",
                "stable_id": "unsafe-url-test",
                "revision_key": "1",
                "name": "仅测试",
                "entry_url": "https://site.example.test",
                "source_url": source_url,
                "captured_at": chrono::Utc::now(),
                "ambiguous": false,
                "payload": {}
            });
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/v1/catalog/snapshots")
                        .header("authorization", "Bearer source-test-token")
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{source_url}");
        }
    }

    #[cfg(feature = "postgres-integration")]
    #[tokio::test]
    async fn managed_source_writes_require_import_permission_and_receipt() {
        let pool = DatabaseConfig::from_env()
            .expect("CI 必须提供隔离 PostgreSQL")
            .pool();
        let config: api_manger_discovery::SourceConfig = serde_json::from_value(json!({
            "id":"http_boundary_fixture","kind":"administrator","enabled":true,
            "permission":"administrator_owned","permission_reference":"fixture-owned-data",
            "acquisition":"administrator_import"
        }))
        .unwrap();
        let app = router_with_discovery(
            pool.clone(),
            Some(Arc::from("http-boundary-fixture")),
            vec![config.clone()],
        );
        let request = |path: &str, body: serde_json::Value| {
            Request::builder()
                .method("POST")
                .uri(path)
                .header("authorization", "Bearer http-boundary-fixture")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        for phase in 0..2_i64 {
            let forged = json!({"source":"discovery:http_boundary_fixture","stable_id":"stable",
                "revision_key":format!("forged_{phase}"),"name":"伪造受管来源站点",
                "entry_url":"https://forged-boundary.example.test","source_url":"https://forged-feed.example.test/item",
                "captured_at":"2026-12-01T00:00:00Z","payload":{"unapproved":true}});
            let response = app
                .clone()
                .oneshot(request("/api/v1/catalog/snapshots", forged))
                .await
                .unwrap();
            let counts: (i64,i64,i64) = sqlx::query_as("SELECT (SELECT count(*) FROM catalog_sites WHERE entry_url='https://forged-boundary.example.test'), (SELECT count(*) FROM catalog_sources WHERE source='discovery:http_boundary_fixture'), (SELECT count(*) FROM catalog_snapshots s JOIN catalog_sources c ON c.id=s.source_id WHERE c.source='discovery:http_boundary_fixture')")
                .fetch_one(&pool).await.unwrap();
            assert_eq!(
                counts,
                (0, phase, phase),
                "通用入口不能预占身份或追加无回执证据"
            );
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            if phase == 0 {
                let input = json!({"operation_id":"allowed","captured_at":"2026-12-01T00:00:00Z","status":"success","items":[{
                    "stable_id":"stable","detail_url":"https://owned.example.test/evidence",
                    "record":{"kind":"administrator","name":"获准受管来源站点","website_url":"https://owned-boundary.example.test"}
                }]});
                let mut disabled = config.clone();
                disabled.enabled = false;
                let disabled_app = router_with_discovery(
                    pool.clone(),
                    Some(Arc::from("http-boundary-fixture")),
                    vec![disabled],
                );
                let mut denied_input = input.clone();
                denied_input["operation_id"] = json!("disabled");
                let denied = disabled_app
                    .oneshot(request(
                        "/api/v1/discovery/sources/http_boundary_fixture/imports",
                        denied_input,
                    ))
                    .await
                    .unwrap();
                assert_eq!(denied.status(), StatusCode::OK);
                let denied: serde_json::Value =
                    serde_json::from_slice(&to_bytes(denied.into_body(), 8192).await.unwrap())
                        .unwrap();
                assert_eq!(denied["status"], "disabled");
                assert_eq!(denied["snapshots"], json!([]));
                let imported = app
                    .clone()
                    .oneshot(request(
                        "/api/v1/discovery/sources/http_boundary_fixture/imports",
                        input,
                    ))
                    .await
                    .unwrap();
                assert_eq!(imported.status(), StatusCode::OK);
                let receipt: serde_json::Value =
                    serde_json::from_slice(&to_bytes(imported.into_body(), 8192).await.unwrap())
                        .unwrap();
                assert_eq!(receipt["status"], "success");
                assert_eq!(receipt["permission"], "administrator_owned");
                assert_eq!(receipt["permission_reference"], "fixture-owned-data");
                let stored: serde_json::Value = sqlx::query_scalar("SELECT receipt FROM discovery_operations WHERE source_id='http_boundary_fixture' AND operation_id='allowed'").fetch_one(&pool).await.unwrap();
                assert_eq!(stored, receipt);
                let site_id = receipt["snapshots"][0]["site_id"].as_str().unwrap();
                let site = Catalog::new(pool.clone()).site(site_id).await.unwrap();
                assert_eq!(site.entry_url, "https://owned-boundary.example.test");
                assert_eq!(site.authorization_state, "unconfigured");
            }
        }
        pool.close().await;
    }

    #[cfg(feature = "postgres-integration")]
    #[tokio::test]
    async fn group_ranking_sorts_raw_values_before_paging_and_keeps_unlinked_groups() {
        let pool = DatabaseConfig::from_env()
            .expect("CI 必须提供隔离 PostgreSQL")
            .pool();
        let catalog = Catalog::new(pool.clone());
        let marker = format!("groupread{}", Utc::now().timestamp_nanos_opt().unwrap());
        let source = catalog
            .record_snapshot(Snapshot {
                source: marker.clone(),
                stable_id: "ranking".into(),
                revision_key: "1".into(),
                name: marker.clone(),
                entry_url: format!("https://{marker}.example.test"),
                source_url: "https://source.example.test/groups".into(),
                captured_at: Utc::now(),
                ambiguous: false,
                payload: json!({"groups":{"state":"reported","value":[
                    {"key":"a","name":"A","multiplier":"10"},
                    {"key":"b","name":"B","multiplier":"2"},
                    {"key":"c"}
                ]}}),
            })
            .await
            .unwrap();
        let mut query = GroupCatalogQuery {
            site_id: Some(source.site_id),
            sort: Some("multiplier".into()),
            limit: Some(1),
            ..Default::default()
        };
        for (page, name) in [(1, "B"), (2, "A"), (3, "c")] {
            query.page = Some(page);
            let response = catalog.group_catalog(&query).await.unwrap();
            assert_eq!(response["total"], 3);
            assert_eq!(response["counts"]["uncollected"], 3);
            assert_eq!(response["items"][0]["group_name"], name);
        }
        query.page = Some(1);
        query.sort = Some("group".into());
        query.section = Some("all".into());
        let response = catalog.group_catalog(&query).await.unwrap();
        assert_eq!(response["sections"][0]["count"], 3);
        assert_eq!(response["items"][0]["raw_multiplier"], "10");
        query.section = None;
        query.category_key = Some("codex".into());
        assert_eq!(catalog.group_catalog(&query).await.unwrap()["total"], 0);
        api_manger_runtime::close_pool(&pool).await.unwrap();
    }

    #[cfg(feature = "postgres-integration")]
    #[tokio::test]
    async fn site_collection_filter_preserves_totals_order_and_pagination() {
        let pool = DatabaseConfig::from_env()
            .expect("CI 必须提供隔离 PostgreSQL")
            .pool();
        let catalog = Catalog::new(pool.clone());
        let marker = format!("sitefilter{}", Utc::now().timestamp_nanos_opt().unwrap());
        let mut collected = Vec::new();
        let mut uncollected = Vec::new();
        // 故意逆序插入且交错状态，验证先筛选再排序、分页。
        for index in (0..4).rev() {
            let snapshot = catalog
                .record_snapshot(Snapshot {
                    source: marker.clone(),
                    stable_id: index.to_string(),
                    revision_key: "1".into(),
                    name: format!("{marker}-{index}"),
                    entry_url: format!("https://{marker}-{index}.example.test"),
                    source_url: "https://source.example.test/catalog".into(),
                    captured_at: Utc::now(),
                    ambiguous: false,
                    payload: json!({"fixture": true}),
                })
                .await
                .unwrap();
            catalog
                .insert_group(
                    &snapshot.site_id,
                    "group",
                    &format!("group-only-{marker}"),
                    "",
                    false,
                )
                .await
                .unwrap();
            if index % 2 == 0 {
                let account: String = sqlx::query_scalar(
                    "INSERT INTO catalog_upstream_accounts(site_id,display_name) VALUES($1,'fixture account') RETURNING id",
                )
                .bind(&snapshot.site_id)
                .fetch_one(&pool)
                .await
                .unwrap();
                sqlx::query("INSERT INTO catalog_site_api_connections(site_id,account_id,envelope_scope,version,api_base_url,method,sealed,verified_at) VALUES($1,$2,'account',1,'https://connected.example.test','key',decode(repeat('ab',33),'hex'),clock_timestamp())")
                    .bind(&snapshot.site_id).bind(account).execute(&pool).await.unwrap();
                catalog.collect_site(&snapshot.site_id).await.unwrap();
                collected.push(snapshot.site_id);
            } else {
                uncollected.push(snapshot.site_id);
            }
        }
        collected.reverse();
        uncollected.reverse();
        let app = router_with_admin(pool.clone(), Some(Arc::from("filter-test-token")));
        for (state, expected) in [("collected", collected), ("uncollected", uncollected)] {
            for query in [&marker, &format!("group-only-{marker}")] {
                for page in 1..=3 {
                    let path = format!(
                        "/api/v1/catalog/sites?q={query}&collection_state={state}&page={page}&limit=1"
                    );
                    let result = app
                        .clone()
                        .oneshot(
                            Request::builder()
                                .uri(path)
                                .header("authorization", "Bearer filter-test-token")
                                .body(Body::empty())
                                .unwrap(),
                        )
                        .await
                        .unwrap();
                    assert_eq!(result.status(), StatusCode::OK);
                    let body = to_bytes(result.into_body(), 16384).await.unwrap();
                    let data: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(data["total"], 2);
                    assert_eq!(data["page"], page);
                    assert_eq!(data["limit"], 1);
                    if page <= 2 {
                        assert_eq!(data["items"].as_array().unwrap().len(), 1);
                        assert_eq!(data["items"][0]["id"], expected[page as usize - 1]);
                        assert_eq!(data["items"][0]["collection_state"], state);
                    } else {
                        assert!(data["items"].as_array().unwrap().is_empty());
                    }
                }
            }
        }
        let all = catalog
            .sites(&SiteSearch {
                q: Some(marker),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(all.total, 4);
        assert_eq!(all.items.len(), 4);
        assert_strict_catalog_queries(app).await;
        api_manger_runtime::close_pool(&pool).await.unwrap();
    }

    async fn assert_strict_catalog_queries(app: Router) {
        for path in [
            "/api/v1/catalog/sites?collection_state=invalid",
            "/api/v1/catalog/sites?collection_state=",
            "/api/v1/catalog/sites?collection_state=Collected",
            "/api/v1/catalog/sites?collection_state=true",
            "/api/v1/catalog/sites?model_key=gpt-5",
            "/api/v1/catalog/lines?collection_state=collected",
            "/api/v1/catalog/lines?collection_state=uncollected",
            "/api/v1/catalog/lines?unknown=1",
        ] {
            response(
                app.clone(),
                path,
                Some("Bearer filter-test-token"),
                StatusCode::BAD_REQUEST,
            )
            .await;
        }
    }

    #[tokio::test]
    async fn catalog_query_rejection_does_not_need_database_access() {
        let pool = DatabaseConfig::parse("postgres://dev:secret_marker@127.0.0.1/dev")
            .unwrap()
            .pool();
        pool.close().await;
        assert_strict_catalog_queries(router_with_admin(
            pool,
            Some(Arc::from("filter-test-token")),
        ))
        .await;
    }

    #[cfg(feature = "postgres-integration")]
    #[tokio::test]
    async fn line_pages_are_database_sorted_with_decimal_quote_semantics() {
        let pool = DatabaseConfig::from_env()
            .expect("CI 必须提供隔离 PostgreSQL")
            .pool();
        let catalog = Catalog::new(pool.clone());
        let now = Utc::now();
        let marker = format!("linepage{}", now.timestamp_nanos_opt().unwrap());
        let mut ids = Vec::new();
        for index in 0..5 {
            let site = catalog
                .create_site(CreateSite {
                    name: format!("{marker}-{index}"),
                    entry_url: format!("https://{marker}-{index}.example.test"),
                })
                .await
                .unwrap();
            let group = catalog
                .insert_group(&site.id, "group", "group", "", true)
                .await
                .unwrap();
            let line_id = catalog
                .insert_line(
                    &group,
                    &format!("{marker}-model"),
                    &format!("{marker}-{index}"),
                    true,
                )
                .await
                .unwrap();
            match index {
                0 => catalog
                    .add_quote(
                        &line_id,
                        1,
                        QuoteInput {
                            nominal_multiplier: Some(Decimal::ONE),
                            paid_cny: Some(Decimal::ONE),
                            credited_usd: Some(Decimal::TEN),
                            currency: Some("CNY".into()),
                            billing_unit: Some("token_reference".into()),
                            checked_at: Some(now),
                            valid_until: Some(now + chrono::Duration::days(2)),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap(),
                1 | 2 => catalog
                    .add_quote(
                        &line_id,
                        1,
                        QuoteInput {
                            nominal_multiplier: Some(Decimal::from(2)),
                            paid_cny: Some(Decimal::ONE),
                            credited_usd: Some(Decimal::TEN),
                            currency: Some("CNY".into()),
                            billing_unit: Some("token_reference".into()),
                            checked_at: Some(now),
                            valid_until: Some(now + chrono::Duration::days(2)),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap(),
                3 => catalog
                    .add_quote(
                        &line_id,
                        1,
                        QuoteInput {
                            nominal_multiplier: Some(Decimal::new(1, 1)),
                            paid_cny: Some(Decimal::ONE),
                            credited_usd: Some(Decimal::ONE),
                            currency: Some("CNY".into()),
                            billing_unit: Some("token_reference".into()),
                            checked_at: Some(now - chrono::Duration::days(2)),
                            valid_until: Some(now - chrono::Duration::days(1)),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap(),
                _ => {}
            }
            ids.push(line_id);
        }
        let other_site = catalog
            .create_site(CreateSite {
                name: "unrelated line search row".into(),
                entry_url: format!("https://other-{marker}.example.test"),
            })
            .await
            .unwrap();
        let other_group = catalog
            .insert_group(&other_site.id, "group", "group", "", true)
            .await
            .unwrap();
        catalog
            .insert_line(
                &other_group,
                &format!("{marker}-model"),
                "outside search",
                true,
            )
            .await
            .unwrap();

        sqlx::query("UPDATE catalog_quotes SET rank_multiplier=NULL,rank_ready=false WHERE id=(SELECT current_quote_id FROM catalog_lines WHERE id=$1)")
            .bind(&ids[0]).execute(&pool).await.unwrap();
        catalog.backfill_quote_rank_keys().await.unwrap();
        let backfilled_rank: String = sqlx::query_scalar(
            "SELECT rank_multiplier::text FROM catalog_quotes WHERE id=(SELECT current_quote_id FROM catalog_lines WHERE id=$1)",
        ).bind(&ids[0]).fetch_one(&pool).await.unwrap();
        assert_eq!(backfilled_rank, "0.1");

        let mut ordered = Vec::new();
        for page in 1..=4 {
            let result = catalog
                .lines(&LineSearch {
                    model_key: Some(format!("{marker}-model")),
                    q: Some(marker.clone()),
                    sort: Some("multiplier".into()),
                    page: Some(page),
                    limit: Some(2),
                    ..Default::default()
                })
                .await
                .unwrap();
            assert_eq!(result.total, 5);
            assert_eq!(result.page, page as i64);
            assert_eq!(
                result.items.len(),
                if page <= 2 {
                    2
                } else if page == 3 {
                    1
                } else {
                    0
                }
            );
            ordered.extend(result.items);
        }
        assert_eq!(ordered[0].id, ids[0]);
        assert_eq!(
            ordered[0].quote.effective_multiplier.as_deref(),
            Some("0.1")
        );
        let mut tied_ids = vec![ids[1].clone(), ids[2].clone()];
        tied_ids.sort();
        assert_eq!(vec![ordered[1].id.clone(), ordered[2].id.clone()], tied_ids);
        assert_eq!(
            ordered[1].quote.effective_multiplier.as_deref(),
            Some("0.2")
        );
        assert_eq!(
            ordered[2].quote.effective_multiplier.as_deref(),
            Some("0.2")
        );
        assert!(matches!(ordered[3].quote.state, "stale" | "unverified"));
        assert!(matches!(ordered[4].quote.state, "stale" | "unverified"));
        let mut non_comparable_ids = vec![ordered[3].id.clone(), ordered[4].id.clone()];
        non_comparable_ids.sort();
        assert_eq!(
            vec![ordered[3].id.clone(), ordered[4].id.clone()],
            non_comparable_ids
        );
        assert_ne!(ordered[3].quote.state, ordered[4].quote.state);
        assert!(
            ordered[3..]
                .iter()
                .all(|item| item.quote.effective_multiplier.is_none())
        );

        let names = catalog
            .lines(&LineSearch {
                model_key: Some(format!("{marker}-model")),
                q: Some(marker),
                sort: Some("name".into()),
                limit: Some(10),
                ..Default::default()
            })
            .await
            .unwrap();
        let mut expected_names: Vec<_> = names
            .items
            .iter()
            .map(|item| {
                (
                    item.site_name.clone(),
                    item.group_name.clone(),
                    item.model_name.clone(),
                    item.id.clone(),
                )
            })
            .collect();
        expected_names.sort();
        let actual_names: Vec<_> = names
            .items
            .iter()
            .map(|item| {
                (
                    item.site_name.clone(),
                    item.group_name.clone(),
                    item.model_name.clone(),
                    item.id.clone(),
                )
            })
            .collect();
        assert_eq!(actual_names, expected_names);
        api_manger_runtime::close_pool(&pool).await.unwrap();
    }

    #[cfg(feature = "postgres-integration")]
    #[tokio::test]
    async fn catalog_requires_a_migrated_isolated_database() {
        let pool = DatabaseConfig::from_env()
            .expect("CI 必须提供隔离 PostgreSQL")
            .pool();
        let catalog = Catalog::new(pool.clone());
        let stamp = Utc::now().timestamp_nanos_opt().unwrap_or_default();
        let concurrent_url = format!("https://parallel-{stamp}.example.test");
        let (left, right) = tokio::join!(
            catalog.create_site(CreateSite {
                name: "并发收录".into(),
                entry_url: concurrent_url.clone()
            }),
            catalog.create_site(CreateSite {
                name: "并发收录".into(),
                entry_url: concurrent_url
            }),
        );
        assert_eq!(left.unwrap().id, right.unwrap().id);
        let site = catalog
            .create_site(CreateSite {
                name: "夹具站点".into(),
                entry_url: "https://fixture.example.test/api".into(),
            })
            .await
            .unwrap();
        let duplicate = catalog
            .create_site(CreateSite {
                name: "名称不覆盖".into(),
                entry_url: "https://FIXTURE.example.test:443/api/".into(),
            })
            .await
            .unwrap();
        assert_eq!(site.id, duplicate.id);
        assert_eq!(duplicate.name, "夹具站点");
        let second = catalog
            .create_site(CreateSite {
                name: "夹具站点".into(),
                entry_url: "https://other.example.test".into(),
            })
            .await
            .unwrap();
        assert_ne!(site.id, second.id);
        let tag = catalog
            .create_tag(CreateTag {
                key: "codex_plus".into(),
                name: "Codex Plus".into(),
                category_key: "codex".into(),
                description: String::new(),
                match_prompt: String::new(),
                exclude_prompt: String::new(),
            })
            .await
            .unwrap();
        let group = catalog
            .insert_group(&site.id, "g1", "标准组", "管理员说明", true)
            .await
            .unwrap();
        let line = catalog
            .insert_line(&group, "gpt-5", "GPT-5", true)
            .await
            .unwrap();
        catalog
            .classify(
                &group,
                1,
                Classification {
                    category_key: Some("codex".into()),
                    tag_keys: vec![tag.key.clone()],
                },
            )
            .await
            .unwrap();
        catalog
            .suggest(
                &group,
                &tag.key,
                "insufficient",
                55,
                "公开描述不足",
                "公开原文",
            )
            .await
            .unwrap();
        let detail = catalog.site_detail(&site.id).await.unwrap();
        assert_eq!(detail["groups"][0]["confirmed_tag_keys"][0], "codex_plus");
        assert_eq!(
            detail["groups"][0]["suggested_tag_keys"][0]["key"],
            "codex_plus"
        );
        assert_eq!(detail["groups"][0]["name"], "标准组");
        let now = Utc::now();
        let quote = QuoteInput {
            nominal_multiplier: Some(Decimal::from(2)),
            paid_cny: Some(Decimal::ONE),
            credited_usd: Some(Decimal::TEN),
            currency: Some("CNY".into()),
            billing_unit: Some("token_reference".into()),
            checked_at: Some(now),
            valid_until: Some(now + chrono::Duration::days(1)),
            ..Default::default()
        };
        catalog.add_quote(&line, 1, quote).await.unwrap();
        let ineligible = catalog
            .eligibility(&line, Some(Decimal::new(3, 1)))
            .await
            .unwrap();
        assert!(!ineligible.eligible);
        assert!(ineligible.reasons.contains(&"site_unauthorized"));
        assert!(ineligible.reasons.contains(&"site_uncollected"));
        catalog.fixture_authorize(&site.id).await.unwrap();
        let public_only = catalog.eligibility(&line, None).await.unwrap();
        assert!(!public_only.eligible);
        assert!(public_only.reasons.contains(&"site_uncollected"));
        catalog.fixture_connect(&site.id).await.unwrap();
        let eligible = catalog
            .eligibility(&line, Some(Decimal::new(2, 1)))
            .await
            .unwrap();
        assert!(eligible.eligible);
        assert_eq!(eligible.quote.effective_multiplier.as_deref(), Some("0.2"));
        let first = catalog
            .record_snapshot(Snapshot {
                source: "fixture".into(),
                stable_id: "same".into(),
                revision_key: "r1".into(),
                name: "夹具站点".into(),
                entry_url: "https://fixture.example.test/api".into(),
                source_url: "https://source.example.test/item?source=fixture&view=full#price"
                    .into(),
                captured_at: now,
                ambiguous: false,
                payload: json!({"source":"fixture"}),
            })
            .await
            .unwrap();
        let again = catalog
            .record_snapshot(Snapshot {
                source: "fixture".into(),
                stable_id: "same".into(),
                revision_key: "r1".into(),
                name: "新公开名称".into(),
                entry_url: "https://fixture.example.test/api".into(),
                source_url: "https://source.example.test/item".into(),
                captured_at: now,
                payload: json!({"source":"updated"}),
                ambiguous: false,
            })
            .await
            .unwrap();
        assert_eq!(first.snapshot_id, again.snapshot_id);
        let detail = catalog.site_detail(&site.id).await.unwrap();
        assert_eq!(
            detail["sources"][0]["url"],
            "https://source.example.test/item?source=fixture&view=full#price"
        );
        assert_eq!(catalog.site(&site.id).await.unwrap().name, "夹具站点");
        for (index, source_url) in [
            "javascript:alert(1)",
            "data:text/html,<script>",
            "//source.example.test/item",
            "https://user@source.example.test/item",
            "https://user:password@source.example.test/item",
            "https:///missing-host",
            "not a url",
        ]
        .into_iter()
        .enumerate()
        {
            let result = catalog
                .record_snapshot(Snapshot {
                    source: "unsafe-url-fixture".into(),
                    stable_id: format!("unsafe-{index}"),
                    revision_key: "1".into(),
                    name: format!("拒绝-{index}"),
                    entry_url: format!("https://rejected-{index}.example.test"),
                    source_url: source_url.into(),
                    captured_at: now,
                    ambiguous: false,
                    payload: json!({}),
                })
                .await;
            assert!(matches!(result, Err(api_manger_catalog::Error::Invalid)));
        }
        let rejected_snapshots: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM catalog_snapshots s JOIN catalog_sources c ON c.id=s.source_id WHERE c.source='unsafe-url-fixture'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rejected_snapshots, 0);
        catalog
            .add_alias(&site.id, "https://alias.example.test")
            .await
            .unwrap();
        assert!(matches!(
            catalog
                .add_alias(&second.id, "https://alias.example.test")
                .await,
            Err(Error::Conflict)
        ));
        api_manger_runtime::close_pool(&pool).await.unwrap();
    }
}
