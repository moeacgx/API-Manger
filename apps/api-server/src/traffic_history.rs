//! 同源 Cookie 的只读流量历史；无采集端口或下游客户端。
use api_manger_access::{Permission, authorization::RequestIdentity};
use api_manger_traffic::{BindingProof, Id, ModelKey};
use api_manger_traffic_store::{
    Error, HistoryRegistration, ObservationPage, PageQuery, read_history_on,
};
use axum::{
    Json, Router,
    extract::{Path, RawQuery, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::json;
mod targets;
use sqlx::{PgConnection, PgPool, Row};

#[derive(Clone, Copy, Default)]
pub struct TrafficHistoryConfig {
    enabled: bool,
}
impl TrafficHistoryConfig {
    /// 仅供服务端组合根配置；不是请求字段。缺省或非精确 true 均关闭。
    pub fn new(enabled: bool) -> Self {
        Self { enabled }
    }
    pub fn from_env() -> Self {
        Self::new(std::env::var("API_MANGER_TRAFFIC_HISTORY_ENABLED").as_deref() == Ok("true"))
    }
}
#[derive(Clone)]
struct HistoryState {
    pool: PgPool,
    auth: crate::auth::AuthConfig,
    config: TrafficHistoryConfig,
}
pub fn router(pool: PgPool, auth: crate::auth::AuthConfig, config: TrafficHistoryConfig) -> Router {
    Router::new()
        .route("/api/v1/traffic/targets", get(targets::list))
        .route("/api/v1/traffic/targets/{target}/history", get(history))
        .with_state(HistoryState { pool, auth, config })
}

fn page_query(raw: Option<&str>) -> Result<PageQuery, Error> {
    let raw = raw.unwrap_or("");
    if raw.len() > 4096 {
        return Err(Error::Invalid);
    }
    let mut limit = None;
    let mut cursor = None;
    for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        match key.as_ref() {
            "limit" if limit.is_none() => {
                limit = Some(value.parse::<u16>().map_err(|_| Error::Invalid)?);
            }
            "cursor" if cursor.is_none() && value.len() <= 1024 => {
                cursor = Some(serde_json::from_str(&value).map_err(|_| Error::InvalidCursor)?);
            }
            _ => return Err(Error::Invalid),
        }
    }
    let limit = limit.unwrap_or(20);
    if !(1..=50).contains(&limit) {
        return Err(Error::Invalid);
    }
    Ok(PageQuery { limit, cursor })
}
async fn history(
    State(state): State<HistoryState>,
    headers: HeaderMap,
    Path(target): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    let response = async {
        state
            .auth
            .check_read_origin(&headers)
            .map_err(|error| error.into_response())?;
        let token = state
            .auth
            .session(&headers)
            .map_err(|error| error.into_response())?;
        let identity = RequestIdentity::from_cookie(&token).map_err(access_error)?;
        if !state.config.enabled {
            return Err(error_response(Error::Disabled));
        }
        let target = Id::new(target).map_err(|_| error_response(Error::Invalid))?;
        let query = page_query(raw.as_deref()).map_err(error_response)?;
        let mut tx = state
            .pool
            .begin()
            .await
            .map_err(|_| error_response(Error::Unavailable))?;
        sqlx::query("SET LOCAL statement_timeout='3s'")
            .execute(&mut *tx)
            .await
            .map_err(|_| error_response(Error::Unavailable))?;
        sqlx::query("SET LOCAL lock_timeout='1s'")
            .execute(&mut *tx)
            .await
            .map_err(|_| error_response(Error::Unavailable))?;
        let registration = resolve(&mut tx, &identity, &target).await?;
        let now = u64::try_from(chrono::Utc::now().timestamp())
            .map_err(|_| error_response(Error::Unavailable))?;
        let page = read_history_on(&mut tx, &target, &registration, query, now)
            .await
            .map_err(error_response)?;
        let value = project(page);
        let bytes = serde_json::to_vec(&value).map_err(|_| error_response(Error::Unavailable))?;
        if bytes.len() > 524288 {
            return Err(error_response(Error::Unavailable));
        }
        tx.commit()
            .await
            .map_err(|_| error_response(Error::Unavailable))?;
        Ok(([(header::CONTENT_TYPE, "application/json")], bytes).into_response())
    }
    .await;
    let mut response = response.unwrap_or_else(|error| error);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::VARY,
        HeaderValue::from_static("Cookie, Origin, Sec-Fetch-Site"),
    );
    response
}
async fn resolve(
    conn: &mut PgConnection,
    identity: &RequestIdentity,
    target: &Id,
) -> Result<HistoryRegistration, Response> {
    // 全局顺序：用户→会话→实例→授权→不可变目标映射/当前登记→账本栅栏。
    identity.lock(conn).await.map_err(access_error)?;
    let instance: Option<i64> =
        sqlx::query_scalar("SELECT instance_id FROM access_instance_targets WHERE stable_key=$1")
            .bind(target.as_str())
            .fetch_optional(&mut *conn)
            .await
            .map_err(|_| error_response(Error::Unavailable))?;
    let instance = instance.ok_or_else(|| error_response(Error::Unauthorized))?;
    identity
        .instance(conn, instance, Permission::Read)
        .await
        .map_err(access_error)?;
    let row=sqlx::query("SELECT t.* FROM traffic_history_targets t JOIN access_instance_targets a ON a.stable_key=t.target_key AND a.instance_id=t.instance_id WHERE t.target_key=$1 AND t.instance_id=$2 AND t.enabled FOR SHARE OF t,a")
        .bind(target.as_str()).bind(instance).fetch_optional(&mut *conn).await.map_err(|_|error_response(Error::Unavailable))?.ok_or_else(||error_response(Error::Unauthorized))?;
    let string = |name| -> Result<Id, Response> {
        Id::new(
            row.try_get::<String, _>(name)
                .map_err(|_| error_response(Error::Unavailable))?,
        )
        .map_err(|_| error_response(Error::Unavailable))
    };
    let number = |name| -> Result<u64, Response> {
        u64::try_from(
            row.try_get::<i64, _>(name)
                .map_err(|_| error_response(Error::Unavailable))?,
        )
        .map_err(|_| error_response(Error::Unavailable))
    };
    Ok(HistoryRegistration {
        proof: BindingProof {
            key: ModelKey {
                instance: string("ledger_instance_id")?,
                channel_id: number("channel_id")?,
                group_code: string("group_code")?,
                requested_model: string("requested_model")?,
                upstream_model: string("upstream_model")?,
                binding_generation: number("binding_generation")?,
            },
            source: string("source_ref")?,
            // 该值只来自本事务已通过的正式 Cookie/Read grant 与 enabled 登记决定。
            permitted: true,
            expires_at: u64::MAX,
        },
        revision: number("registration_revision")?,
        bucket_level: row
            .try_get("bucket_level")
            .map_err(|_| error_response(Error::Unavailable))?,
        bucket_seconds: number("bucket_seconds")?,
        max_age_seconds: number("max_age_seconds")?,
    })
}
fn project(page: ObservationPage) -> serde_json::Value {
    let items:Vec<_>=page.items.into_iter().map(|item|{
        let metrics=item.sample.metrics.map(|m|json!({
            "attempts":m.channel_attempt_count,"attempt_eligible":m.attempt_eligible_count,"successes":m.attempt_success_count,"failures":m.failure_count,"cancelled":m.client_cancelled_count,
            "quality_eligible":m.quality_eligible_count,"quality_successes":m.quality_success_count,"upstream_calls":m.upstream_call_count,"upstream_status_samples":m.upstream_status_sample_count,"upstream_429":m.upstream_429_count,"upstream_4xx":m.upstream_4xx_count,"upstream_5xx":m.upstream_5xx_count,
            "latency_samples":m.latency_sample_count,"avg_latency_ms":m.avg_latency_ms,"p95_latency_ms":m.p95_latency_ms,"ttft_samples":m.ttft_sample_count,"avg_ttft_ms":m.avg_ttft_ms,"p95_ttft_ms":m.p95_ttft_ms,
            "live_events":m.live_event_count,"legacy_events":m.legacy_event_count,"minimum_samples":m.minimum_sample_count,"sample_sufficient":m.sample_sufficient
        }));
        json!({"id":item.id,"window":{"start":item.window.start,"end":item.window.end},"generation":item.generation,"source":item.source,"source_commit":item.source_commit,"requested_source":item.requested_source,
            "received_at":item.received_at,"state":item.state,"late":item.late,"conflicting":item.conflicting,"complete":false,"suitability":"AggregateOnly","metrics":metrics,"metadata":item.sample.metadata,"reasons":item.sample.reasons})
    }).collect();
    json!({"items":items,"next":page.next,"state":page.state,"complete":false,"suitability":"AggregateOnly"})
}
fn access_error(error: api_manger_access::Error) -> Response {
    crate::auth::HttpError(error).into_response()
}
fn error_response(error: Error) -> Response {
    let (status, code) = match error {
        Error::Unauthorized => (StatusCode::FORBIDDEN, "forbidden"),
        Error::Changed => (StatusCode::CONFLICT, "scope_changed"),
        Error::Invalid | Error::InvalidCursor => {
            (StatusCode::UNPROCESSABLE_ENTITY, "invalid_query")
        }
        Error::Disabled => (StatusCode::SERVICE_UNAVAILABLE, "traffic_history_disabled"),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            "traffic_history_unavailable",
        ),
    };
    (status, Json(json!({"error":{"code":code}}))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn query_does_not_accept_identity_status_or_unbounded_pagination() {
        for query in [
            "instance=1",
            "endpoint=https://example.test",
            "permitted=true",
            "metrics=0",
            "now=1200",
            "limit=0",
            "limit=51",
            "limit=1&limit=2",
            "cursor=null",
            "cursor={}",
        ] {
            assert!(page_query(Some(query)).is_err(), "{query}");
        }
        assert!(page_query(Some(&"x".repeat(4097))).is_err());
        assert_eq!(page_query(None).unwrap().limit, 20);
        assert_eq!(page_query(Some("limit=50")).unwrap().limit, 50);
    }
}
