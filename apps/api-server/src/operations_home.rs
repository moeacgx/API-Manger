//! 正式会话下的运营首页权威读取；全请求一个事务，不刷新会话、不调用提供者。
use super::AppState;
use api_manger_access::authorization::RequestIdentity;
use api_manger_catalog::Error;
use axum::{
    Json,
    extract::{RawQuery, State},
    http::{HeaderMap, HeaderValue, header},
    response::{IntoResponse, Response},
};
use serde_json::json;

fn query_scope(query: Option<&str>) -> Result<(String, String), Error> {
    let query = query.ok_or(Error::Invalid)?;
    if query.len() > 1024 {
        return Err(Error::Invalid);
    }
    let mut category = None;
    let mut model = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "category_key" if category.is_none() => category = Some(value.into_owned()),
            "model_key" if model.is_none() => model = Some(value.into_owned()),
            _ => return Err(Error::Invalid),
        }
    }
    let category = category.ok_or(Error::Invalid)?;
    let model = model.ok_or(Error::Invalid)?;
    if !api_manger_catalog::domain::valid_key(&category)
        || model.is_empty()
        || model.len() > 200
        || model.chars().any(char::is_control)
    {
        return Err(Error::Invalid);
    }
    Ok((category, model))
}
fn intake_error(error: api_manger_intake::Error) -> Error {
    match error {
        api_manger_intake::Error::Unauthenticated => Error::Unauthenticated,
        api_manger_intake::Error::Forbidden => Error::Forbidden,
        _ => Error::Unavailable,
    }
}
pub(super) async fn home(
    State(state): State<AppState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    let result = async {
        state.auth.check_read_origin(&headers).map_err(IntoResponse::into_response)?;
        let token = state.auth.session(&headers).map_err(IntoResponse::into_response)?;
        let identity = RequestIdentity::from_cookie(&token).map_err(|e| super::auth::HttpError(e).into_response())?;
        let scope = query_scope(query.as_deref()).map_err(|e| super::HttpError(e).into_response())?;
        let value = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            let mut tx = state.pool.begin().await?;
            sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED").execute(&mut *tx).await?;
            sqlx::query("SET LOCAL statement_timeout='4s'").execute(&mut *tx).await?;
            sqlx::query("SET LOCAL lock_timeout='2s'").execute(&mut *tx).await?;
            identity.installation(&mut tx, false).await?;
            let as_of: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT transaction_timestamp()").fetch_one(&mut *tx).await?;
            // 审批实例栅栏先于目录锁；所有读取保持到相同事务提交。
            let mut pending = api_manger_intake::home_read::pending_on(&mut tx, &identity, as_of).await.map_err(intake_error)?;
            let minima = api_manger_catalog::home_read::minima_on(&mut tx, &identity, &scope.0, &scope.1, as_of).await?;
            // 最终决定快照仅筛选 shortlist，不阻塞独立审批头写入。
            pending.recheck_decisions_on(&mut tx).await.map_err(intake_error)?;
            let output = json!({"schema_version":"operations.home.v1", "as_of":as_of, "pending_approvals":pending, "saved_site_groups":minima,
                "recent_listing":{"state":"unavailable","reason":"verified_first_publication_source_missing","provenance":"catalog_listing_state_only","historic_coverage":"unknown"}});
            tx.commit().await?;
            Ok::<_,Error>(output)
        }).await.map_err(|_| super::HttpError(Error::Unavailable).into_response())?.map_err(|e| super::HttpError(e).into_response())?;
        Ok::<_,Response>(Json(value).into_response())
    }.await;
    let mut response = result.unwrap_or_else(|e| e);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn home_scope_requires_one_exact_category_and_model() {
        assert!(query_scope(Some("category_key=codex&model_key=exact-model")).is_ok());
        for input in [
            "category_key=codex",
            "category_key=codex&model_key=",
            "category_key=codex&model_key=m&actor_id=1",
            "category_key=codex&category_key=claude&model_key=m",
            "category_key=codex&model_key=m&currency=USD",
        ] {
            assert!(query_scope(Some(input)).is_err());
        }
    }
}
