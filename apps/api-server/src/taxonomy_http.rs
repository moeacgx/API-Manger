//! 正式 Cookie/Origin 中间件下的分类与个人收藏。DTO 不接受身份、来源或 Provider 输出。
use crate::{AppState, HttpError};
use api_manger_catalog::taxonomy::provider::StructuredAdapter;
use api_manger_catalog::taxonomy::*;
use axum::{
    Extension, Json, Router,
    extract::{Path, Query},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/catalog/taxonomy", get(policy))
        .route("/api/v1/catalog/taxonomy/tag-agent", put(set_tag_agent))
        .route("/api/v1/catalog/taxonomy/tag-match", post(tag_match))
        .route("/api/v1/catalog/taxonomy/rules", post(create_rule))
        .route(
            "/api/v1/catalog/taxonomy/rules/{kind}/{key}",
            put(update_rule),
        )
        .route("/api/v1/catalog/taxonomy/template", put(update_template))
        .route("/api/v1/catalog/taxonomy/history", get(history))
        .route("/api/v1/catalog/groups/{id}/taxonomy/preview", get(preview))
        .route(
            "/api/v1/catalog/groups/{id}/taxonomy/matches",
            post(match_rules),
        )
        .route(
            "/api/v1/catalog/groups/{id}/taxonomy/analyses",
            get(analyses).post(analyze),
        )
        .route(
            "/api/v1/catalog/groups/{id}/taxonomy/evidence",
            post(evidence),
        )
        .route("/api/v1/catalog/favorites", get(favorites))
        .route(
            "/api/v1/catalog/sites/{id}/favorite",
            put(favorite_add).delete(favorite_remove),
        )
}
struct TaxonomyHttpError(TaxonomyError);
impl From<TaxonomyError> for TaxonomyHttpError {
    fn from(e: TaxonomyError) -> Self {
        Self(e)
    }
}
impl IntoResponse for TaxonomyHttpError {
    fn into_response(self) -> Response {
        let (status, code) = match self.0 {
            TaxonomyError::Invalid(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_input"),
            TaxonomyError::Stale => (StatusCode::CONFLICT, "stale_context"),
            TaxonomyError::Conflict => (StatusCode::CONFLICT, "conflict"),
            TaxonomyError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            TaxonomyError::Unauthenticated => (StatusCode::UNAUTHORIZED, "unauthenticated"),
            TaxonomyError::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            TaxonomyError::Timeout => (StatusCode::GATEWAY_TIMEOUT, "provider_timeout"),
            TaxonomyError::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
        (
            status,
            Json(json!({"error":{"code":code,"message":self.0.to_string()}})),
        )
            .into_response()
    }
}
fn server_audit() -> Audit {
    Audit {
        actor: "server_identity_required".into(),
        source: "installation".into(),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRule {
    expected_policy_version: i64,
    kind: RuleKind,
    key: String,
    category_key: Option<String>,
    configuration: RuleConfiguration,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateRule {
    expected_version: i64,
    configuration: RuleConfiguration,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Template {
    expected_version: i64,
    template: String,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryQuery {
    #[serde(default)]
    after_revision: i64,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    after: Option<String>,
}
impl Cursor {
    fn validate(&self) -> Result<(), TaxonomyHttpError> {
        if self
            .after
            .as_ref()
            .is_some_and(|v| v.is_empty() || v.len() > 100)
        {
            return Err(TaxonomyError::Invalid("游标格式无效".into()).into());
        }
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Analyze {
    expected_group_version: i64,
    expected_policy_version: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MatchRules {
    expected_group_version: i64,
    expected_policy_version: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceInput {
    expected_version: i64,
    text: String,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentSwitch {
    expected_version: i64,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TagMatchInput {
    expected_policy_version: i64,
    group_id: Option<String>,
    expected_group_version: Option<i64>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    draft: Option<Rule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TagAdvice {
    key: Option<String>,
    reason: String,
}

async fn set_tag_agent(
    Extension(s): Extension<AppState>,
    Json(input): Json<AgentSwitch>,
) -> Result<StatusCode, TaxonomyHttpError> {
    s.catalog
        .set_tag_agent(input.expected_version, input.enabled)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn tag_match(
    Extension(s): Extension<AppState>,
    Extension(identity): Extension<api_manger_access::authorization::RequestIdentity>,
    model: Option<Extension<crate::agent_model_connection::TrustedModelConnection>>,
    Json(input): Json<TagMatchInput>,
) -> Result<Json<Value>, TaxonomyHttpError> {
    let target = match (input.group_id.as_deref(), input.expected_group_version) {
        (Some(group), Some(version)) if version > 0 => Some((group, version)),
        (None, None) => None,
        _ => return Err(TaxonomyError::Invalid("缺少分组版本".into()).into()),
    };
    let evaluate = || {
        s.catalog.suggest_group_tag(
            input.expected_policy_version,
            target,
            &input.name,
            &input.description,
            input.draft.clone(),
        )
    };
    let evaluation = evaluate().await?;
    let mut result = json!({"tag":evaluation["tag"],"reason":evaluation["reason"],
        "pending":evaluation["pending"],"agent":"off"});
    if evaluation["pending"] != true || evaluation["enabled"] != true {
        return Ok(Json(result));
    }
    result["agent"] = json!("unavailable");
    let Some(Extension(service)) = model else {
        return Ok(Json(result));
    };
    let facts = json!({"name":evaluation["name"],"description":evaluation["description"],
        "candidates":evaluation["candidates"]});
    // 只提交规则所需文本。拒绝包含连接地址或访问凭据特征的输入。
    let serialized = facts.to_string().to_ascii_lowercase();
    if [
        "://",
        "bearer ",
        "sk-",
        "api_key",
        "authorization:",
        "cookie:",
    ]
    .iter()
    .any(|term| serialized.contains(*term))
    {
        return Ok(Json(result));
    }
    let reply = service.suggest_tag(&identity, facts).await;
    if evaluate().await? != evaluation {
        return Err(TaxonomyError::Stale.into());
    }
    let Some(answer) = reply.and_then(|text| serde_json::from_str::<TagAdvice>(&text).ok()) else {
        return Ok(Json(result));
    };
    let allowed = evaluation["candidates"].as_array().is_some_and(|items| {
        answer
            .key
            .as_ref()
            .is_none_or(|key| items.iter().any(|item| item["key"] == key.as_str()))
    });
    if allowed && !answer.reason.trim().is_empty() && answer.reason.chars().count() <= 200 {
        result["agent"] = json!("ready");
        result["suggestion"] = json!(answer.key);
        result["reason"] = json!(answer.reason);
    }
    Ok(Json(result))
}

async fn policy(Extension(s): Extension<AppState>) -> Result<Json<Value>, TaxonomyHttpError> {
    let (policy, enabled) = s.catalog.tag_settings().await?;
    Ok(Json(
        json!({"policy":policy,"tag_agent_enabled":enabled,"public_variables":["tag_key","tag_name","tag_description","match_prompt","exclude_prompt","examples","group_name","group_description","model_names","source"],"own_variable":"每项规则仅可引用自己的稳定键","provider":"deterministic_fixture","schema":CONTEXT_VERSION}),
    ))
}
async fn create_rule(
    Extension(s): Extension<AppState>,
    Json(i): Json<CreateRule>,
) -> Result<StatusCode, TaxonomyHttpError> {
    s.catalog
        .create_taxonomy_rule(
            i.expected_policy_version,
            Rule {
                kind: i.kind,
                key: i.key,
                category_key: i.category_key,
                version: 1,
                configuration: i.configuration,
            },
            server_audit(),
        )
        .await?;
    Ok(StatusCode::CREATED)
}
async fn update_rule(
    Extension(s): Extension<AppState>,
    Path((kind, key)): Path<(RuleKind, String)>,
    Json(i): Json<UpdateRule>,
) -> Result<StatusCode, TaxonomyHttpError> {
    s.catalog
        .update_taxonomy_rule(
            kind,
            &key,
            i.expected_version,
            i.configuration,
            server_audit(),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn update_template(
    Extension(s): Extension<AppState>,
    Json(i): Json<Template>,
) -> Result<StatusCode, TaxonomyHttpError> {
    s.catalog
        .update_taxonomy_template(i.expected_version, &i.template, server_audit())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn history(
    Extension(s): Extension<AppState>,
    Query(i): Query<HistoryQuery>,
) -> Result<Json<Value>, TaxonomyHttpError> {
    if i.after_revision < 0 {
        return Err(TaxonomyError::Invalid("历史版本游标不得为负".into()).into());
    }
    let items = s.catalog.taxonomy_history(i.after_revision).await?;
    let next = if items.len() == 100 {
        items.last().map(|r| r.revision)
    } else {
        None
    };
    Ok(Json(
        json!({"items":items,"next_after_revision":next,"limit":100}),
    ))
}
async fn preview(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Query(_): Query<Empty>,
) -> Result<Json<Value>, TaxonomyHttpError> {
    let preview = s.catalog.preview_taxonomy(&id).await?;
    Ok(Json(
        json!({"preview":preview,"provider":"deterministic_fixture","measured":false}),
    ))
}
async fn match_rules(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Json(input): Json<MatchRules>,
) -> Result<Json<RuleMatchResult>, TaxonomyHttpError> {
    Ok(Json(
        s.catalog
            .match_local_purpose(
                &id,
                input.expected_group_version,
                input.expected_policy_version,
            )
            .await?,
    ))
}
async fn analyses(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Query(i): Query<Cursor>,
) -> Result<Json<Value>, TaxonomyHttpError> {
    i.validate()?;
    Ok(Json(
        s.catalog
            .taxonomy_analysis_page(&id, i.after.as_deref())
            .await?,
    ))
}
async fn analyze(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    installed: Option<Extension<std::sync::Arc<StructuredAdapter>>>,
    Json(i): Json<Analyze>,
) -> Result<Json<Value>, TaxonomyHttpError> {
    let preview = s.catalog.preview_taxonomy(&id).await?;
    // 请求键由客户端稳定重用以重放，由显式新分析生成新键。
    if headers.get_all("idempotency-key").iter().count() != 1 {
        return Err(TaxonomyError::Invalid("分析请求键格式无效".into()).into());
    }
    let request_id = headers
        .get("idempotency-key")
        .ok_or_else(|| {
            TaxonomyError::Invalid("需要 Idempotency-Key；新分析须使用新键，重试须复用原键".into())
        })?
        .to_str()
        .map_err(|_| TaxonomyError::Invalid("Idempotency-Key 格式无效".into()))?
        .to_owned();
    if preview.data.group_version != i.expected_group_version
        || preview.data.policy.version != i.expected_policy_version
    {
        return Err(TaxonomyError::Stale.into());
    }
    if let Some(saved) = s
        .catalog
        .prepare_taxonomy_inference(&preview, &request_id)
        .await?
    {
        return Ok(Json(saved));
    }
    let outcome = if let Some(Extension(adapter)) = installed {
        let output = adapter.analyze(&preview).await?;
        s.catalog
            .record_installed_analysis(&preview, &output, &request_id, adapter.identity())
            .await
    } else {
        let output = analyze_with(&DeterministicProvider, &preview).await?;
        s.catalog
            .record_taxonomy_analysis_request(&preview, &output, &request_id)
            .await
    };
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(TaxonomyError::Conflict) => {
            if let Some(saved) = s
                .catalog
                .prepare_taxonomy_inference(&preview, &request_id)
                .await?
            {
                return Ok(Json(saved));
            }
            return Err(TaxonomyError::Conflict.into());
        }
        Err(error) => return Err(error.into()),
    };
    let mut saved = s
        .catalog
        .prepare_taxonomy_inference(&preview, &request_id)
        .await?
        .ok_or(TaxonomyError::Unavailable)?;
    saved["outcome"] = serde_json::to_value(outcome).map_err(|_| TaxonomyError::Unavailable)?;
    Ok(Json(saved))
}
async fn evidence(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Json(i): Json<EvidenceInput>,
) -> Result<Json<Value>, TaxonomyHttpError> {
    Ok(Json(
        json!({"evidence_id":s.catalog.add_taxonomy_evidence(&id,i.expected_version,&i.text,server_audit()).await?}),
    ))
}
async fn favorites(
    Extension(s): Extension<AppState>,
    Query(i): Query<Cursor>,
) -> Result<Json<Value>, HttpError> {
    i.validate()
        .map_err(|_| api_manger_catalog::Error::Invalid)?;
    Ok(Json(s.catalog.favorites(i.after.as_deref()).await?))
}
async fn favorite_add(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Query(_): Query<Empty>,
    body: axum::body::Bytes,
) -> Result<StatusCode, HttpError> {
    if !body.is_empty() {
        return Err(api_manger_catalog::Error::Invalid.into());
    }
    s.catalog.set_favorite(&id, true).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn favorite_remove(
    Extension(s): Extension<AppState>,
    Path(id): Path<String>,
    Query(_): Query<Empty>,
    body: axum::body::Bytes,
) -> Result<StatusCode, HttpError> {
    if !body.is_empty() {
        return Err(api_manger_catalog::Error::Invalid.into());
    }
    s.catalog.set_favorite(&id, false).await?;
    Ok(StatusCode::NO_CONTENT)
}
