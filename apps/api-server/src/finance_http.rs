//! 通过同源 Cookie GET 读取受权且有界的财务投影。
use api_manger_access::{Permission, authorization::RequestIdentity};
use api_manger_finance::ledger::FinanceEvent;
use api_manger_finance::{
    Attempt, AttemptCoverage, Bill, BillingRule, Input, Provenance, Request, Scope, Side, Unit,
    Window,
    home::{
        self, Basis, Error as FinanceError, Namespace, Registration, Snapshot, TrustedHomePorts,
    },
};
use axum::{
    Json,
    extract::{Path, RawQuery, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use sqlx::{PgConnection, Row};
use std::collections::BTreeSet;

mod traffic;

const TARGET_PAGE_DEFAULT: usize = 20;
const TARGET_PAGE_MAX: usize = 50;
const TARGET_SCAN_MAX: usize = 50;
const TARGET_SCAN_CHUNK: usize = 25;

#[derive(Serialize)]
struct TargetPage {
    items: Vec<TargetChoice>,
    next_cursor: Option<String>,
}

#[derive(Serialize)]
struct TargetChoice {
    selector: String,
    instance_label: String,
    group_label: String,
    requested_model_label: String,
    purpose: String,
    billing_unit: String,
    currency: String,
    comparison_window: ComparisonWindow,
}

#[derive(Serialize)]
struct ComparisonWindow {
    start: i64,
    end: i64,
}

#[derive(Clone)]
struct TargetPosition {
    anchor: Option<String>,
    skipped_after_anchor: i64,
}

fn target_page_query(query: Option<&str>) -> Result<(usize, Option<TargetPosition>), FinanceError> {
    let mut limit = None;
    let mut cursor = None;
    if let Some(query) = query {
        if query.len() > 1024 {
            return Err(FinanceError::Limit);
        }
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            match key.as_ref() {
                "limit" if limit.is_none() => {
                    let parsed = value.parse::<usize>().map_err(|_| FinanceError::Invalid)?;
                    if !(1..=TARGET_PAGE_MAX).contains(&parsed) || parsed.to_string() != value {
                        return Err(FinanceError::Invalid);
                    }
                    limit = Some(parsed);
                }
                "cursor" if cursor.is_none() => {
                    cursor = Some(decode_target_cursor(&value)?);
                }
                _ => return Err(FinanceError::Invalid),
            }
        }
    }
    Ok((limit.unwrap_or(TARGET_PAGE_DEFAULT), cursor))
}

fn encode_target_cursor(position: &TargetPosition) -> String {
    let anchor = position
        .anchor
        .as_deref()
        .map(encode_selector)
        .unwrap_or_else(|| "-".into());
    format!("v2:{anchor}:{}", position.skipped_after_anchor)
}

fn decode_target_cursor(value: &str) -> Result<TargetPosition, FinanceError> {
    if value.len() > 600 {
        return Err(FinanceError::Limit);
    }
    let mut parts = value.split(':');
    let version = parts.next().ok_or(FinanceError::Invalid)?;
    if version == "v1" {
        let key_hex = parts.next().ok_or(FinanceError::Invalid)?;
        if parts.next().is_some() {
            return Err(FinanceError::Invalid);
        }
        return Ok(TargetPosition {
            anchor: Some(decode_selector(key_hex)?),
            skipped_after_anchor: 0,
        });
    }
    if version != "v2" {
        return Err(FinanceError::Invalid);
    }
    let anchor = parts.next().ok_or(FinanceError::Invalid)?;
    let skipped = parts.next().ok_or(FinanceError::Invalid)?;
    if parts.next().is_some()
        || skipped.is_empty()
        || !skipped.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(FinanceError::Invalid);
    }
    let skipped_after_anchor = skipped.parse::<i64>().map_err(|_| FinanceError::Invalid)?;
    if skipped_after_anchor < 0 || skipped_after_anchor.to_string() != skipped {
        return Err(FinanceError::Invalid);
    }
    let anchor = if anchor == "-" {
        None
    } else {
        Some(decode_selector(anchor)?)
    };
    if anchor.is_none() && skipped_after_anchor == 0 {
        return Err(FinanceError::Invalid);
    }
    Ok(TargetPosition {
        anchor,
        skipped_after_anchor,
    })
}

fn encode_selector(selector: &str) -> String {
    selector
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn decode_selector(key_hex: &str) -> Result<String, FinanceError> {
    if key_hex.is_empty()
        || key_hex.len() > 400
        || !key_hex.len().is_multiple_of(2)
        || !key_hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(FinanceError::Invalid);
    }
    let bytes = key_hex
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let text = std::str::from_utf8(pair).map_err(|_| FinanceError::Invalid)?;
            u8::from_str_radix(text, 16).map_err(|_| FinanceError::Invalid)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let target_key = String::from_utf8(bytes).map_err(|_| FinanceError::Invalid)?;
    if !safe_target_key(&target_key) {
        return Err(FinanceError::Invalid);
    }
    Ok(target_key)
}

fn safe_target_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:/".contains(&byte))
}

pub(super) async fn targets(
    State(state): State<super::AppState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    let response = async {
        state
            .auth
            .check_read_origin(&headers)
            .map_err(|e| e.into_response())?;
        let identity = identity(&state, &headers).map_err(|e| e.into_response())?;
        if !state.finance_enabled {
            return Err(http_error(FinanceError::Disabled));
        }
        let (limit, cursor) = target_page_query(query.as_deref()).map_err(http_error)?;
        list_targets(&state, &identity, limit, cursor)
            .await
            .map(Json)
            .map(IntoResponse::into_response)
            .map_err(http_error)
    }
    .await;
    no_store(response.unwrap_or_else(|response| response))
}

async fn list_targets(
    state: &super::AppState,
    identity: &RequestIdentity,
    limit: usize,
    cursor: Option<TargetPosition>,
) -> Result<TargetPage, FinanceError> {
    tokio::time::timeout(api_manger_finance::home::READ_TIMEOUT, async {
        let mut tx = state.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '4000ms'")
            .execute(&mut *tx)
            .await?;
        // 复用正式身份锁：用户、会话、实例升序、grant；只读时不触碰 last_seen。
        let readable_instances = identity
            .instances(&mut tx, Permission::Read)
            .await
            .map_err(map_access)?;
        let mut items = Vec::with_capacity(limit);
        let mut item_positions: Vec<String> = Vec::with_capacity(limit);
        let mut more_visible = false;
        let mut scanned = 0;
        let mut exhausted = readable_instances.is_empty();
        let mut anchor = cursor.as_ref().and_then(|position| position.anchor.clone());
        let mut skipped_after_anchor = cursor
            .as_ref()
            .map_or(0, |position| position.skipped_after_anchor);

        while scanned < TARGET_SCAN_MAX && !exhausted {
            let fetch = (TARGET_SCAN_CHUNK).min(TARGET_SCAN_MAX - scanned);
            let rows = if let Some(anchor_key) = anchor.as_ref() {
                sqlx::query("SELECT t.target_key,t.instance_id,a.display_name,t.group_id,t.requested_model,t.purpose,t.billing_unit,t.currency,t.period_start,t.period_end FROM finance_read_targets t JOIN access_instance_targets at ON at.stable_key=t.target_key AND at.instance_id=t.instance_id JOIN access_instances a ON a.id=t.instance_id AND a.enabled WHERE t.instance_id=ANY($1) AND t.target_key>$2 ORDER BY t.target_key LIMIT $3 OFFSET $4")
                    .bind(&readable_instances).bind(anchor_key).bind(fetch as i64).bind(skipped_after_anchor)
                    .fetch_all(&mut *tx).await?
            } else {
                sqlx::query("SELECT t.target_key,t.instance_id,a.display_name,t.group_id,t.requested_model,t.purpose,t.billing_unit,t.currency,t.period_start,t.period_end FROM finance_read_targets t JOIN access_instance_targets at ON at.stable_key=t.target_key AND at.instance_id=t.instance_id JOIN access_instances a ON a.id=t.instance_id AND a.enabled WHERE t.instance_id=ANY($1) ORDER BY t.target_key LIMIT $2 OFFSET $3")
                    .bind(&readable_instances).bind(fetch as i64).bind(skipped_after_anchor)
                    .fetch_all(&mut *tx).await?
            };
            exhausted = rows.len() < fetch;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                let target_key: String = row.try_get("target_key")?;
                scanned += 1;
                if !safe_target_key(&target_key) {
                    skipped_after_anchor = skipped_after_anchor.checked_add(1).ok_or(FinanceError::Limit)?;
                    continue;
                }
                match FinancePorts::default()
                    .resolve(&mut tx, identity, &target_key)
                    .await
                {
                    Ok(registration) if home::registration_is_valid(&registration) => {
                        if items.len() == limit {
                            more_visible = true;
                            break;
                        }
                        items.push(TargetChoice {
                            selector: target_key.clone(),
                            instance_label: row.try_get("display_name")?,
                            group_label: row.try_get("group_id")?,
                            requested_model_label: row.try_get("requested_model")?,
                            purpose: row.try_get("purpose")?,
                            billing_unit: row.try_get("billing_unit")?,
                            currency: row.try_get::<String, _>("currency")?.trim().to_owned(),
                            comparison_window: ComparisonWindow {
                                start: row.try_get("period_start")?,
                                end: row.try_get("period_end")?,
                            },
                        });
                        anchor = Some(target_key.clone());
                        skipped_after_anchor = 0;
                        item_positions.push(target_key);
                    }
                    Ok(_) | Err(FinanceError::Denied) => {
                        skipped_after_anchor = skipped_after_anchor
                            .checked_add(1)
                            .ok_or(FinanceError::Limit)?;
                    }
                    Err(error) => return Err(error),
                }
                if scanned >= TARGET_SCAN_MAX {
                    break;
                }
            }
            if more_visible || scanned >= TARGET_SCAN_MAX {
                break;
            }
        }

        let next = if more_visible {
            item_positions.last().map(|target_key| TargetPosition {
                anchor: Some(target_key.clone()),
                skipped_after_anchor: 0,
            })
        } else if scanned >= TARGET_SCAN_MAX && !exhausted {
            Some(TargetPosition {
                anchor,
                skipped_after_anchor,
            })
        } else {
            None
        };
        let page = TargetPage {
            items,
            next_cursor: next.as_ref().map(encode_target_cursor),
        };
        // 来源fence/登记等待结束后再按原Cookie和数据库实际时钟核验，不更新活动。
        identity.lock(&mut tx).await.map_err(map_access)?;
        tx.commit().await?;
        Ok(page)
    })
    .await
    .map_err(|_| FinanceError::Unavailable)?
}

fn selected_targets(query: Option<&str>) -> Result<Vec<String>, FinanceError> {
    let query = query.ok_or(FinanceError::Invalid)?;
    if query.len() > 4096 {
        return Err(FinanceError::Limit);
    }
    let mut targets = Vec::new();
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if key != "target" || targets.len() >= home::MAX_TARGETS {
            return Err(FinanceError::Invalid);
        }
        targets.push(value.into_owned());
    }
    if targets.is_empty() {
        return Err(FinanceError::Invalid);
    }
    Ok(targets)
}

pub(super) async fn home(
    State(state): State<super::AppState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
    #[cfg(feature = "isolated-loss-fixture")] isolated: Option<
        axum::Extension<api_manger_finance::closure::isolated_loss::Capability>,
    >,
) -> Response {
    let response = async {
        state
            .auth
            .check_read_origin(&headers)
            .map_err(|e| e.into_response())?;
        let identity = identity(&state, &headers).map_err(|e| e.into_response())?;
        let targets = selected_targets(query.as_deref()).map_err(http_error)?;
        #[cfg(feature = "isolated-loss-fixture")]
        let isolated_reader = isolated.map(|axum::Extension(capability)| {
            home::HomeReader::new(
                capability.pool().clone(),
                Some(FinancePorts {
                    isolated: Some(capability),
                }),
            )
        });
        #[cfg(feature = "isolated-loss-fixture")]
        let finance = isolated_reader.as_ref().unwrap_or(&state.finance);
        #[cfg(not(feature = "isolated-loss-fixture"))]
        let finance = &state.finance;
        finance
            .home(&identity, &targets)
            .await
            .map(Json)
            .map(IntoResponse::into_response)
            .map_err(http_error)
    }
    .await;
    no_store(response.unwrap_or_else(|response| response))
}

pub(super) async fn detail(
    State(state): State<super::AppState>,
    headers: HeaderMap,
    Path(target): Path<String>,
    RawQuery(query): RawQuery,
    #[cfg(feature = "isolated-loss-fixture")] isolated: Option<
        axum::Extension<api_manger_finance::closure::isolated_loss::Capability>,
    >,
) -> Response {
    let response = async {
        state
            .auth
            .check_read_origin(&headers)
            .map_err(|e| e.into_response())?;
        let identity = identity(&state, &headers).map_err(|e| e.into_response())?;
        if query.is_some() {
            return Err(http_error(FinanceError::Invalid));
        }
        #[cfg(feature = "isolated-loss-fixture")]
        let isolated_reader = isolated.map(|axum::Extension(capability)| {
            home::HomeReader::new(
                capability.pool().clone(),
                Some(FinancePorts {
                    isolated: Some(capability),
                }),
            )
        });
        #[cfg(feature = "isolated-loss-fixture")]
        let finance = isolated_reader.as_ref().unwrap_or(&state.finance);
        #[cfg(not(feature = "isolated-loss-fixture"))]
        let finance = &state.finance;
        finance
            .detail(&identity, &target)
            .await
            .map(Json)
            .map(IntoResponse::into_response)
            .map_err(http_error)
    }
    .await;
    no_store(response.unwrap_or_else(|response| response))
}

fn identity(
    state: &super::AppState,
    headers: &HeaderMap,
) -> Result<RequestIdentity, super::Response> {
    let token = state.auth.session(headers).map_err(|e| e.into_response())?;
    RequestIdentity::from_cookie(&token).map_err(|e| access_error(e).into_response())
}
fn access_error(error: api_manger_access::Error) -> super::auth::HttpError {
    super::auth::HttpError(error)
}
fn http_error(error: FinanceError) -> Response {
    let status = match error {
        FinanceError::Unauthenticated => StatusCode::UNAUTHORIZED,
        FinanceError::Denied | FinanceError::ScopeMismatch | FinanceError::OverlappingScopes => {
            StatusCode::FORBIDDEN
        }
        FinanceError::Disabled | FinanceError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        FinanceError::Invalid | FinanceError::Limit => StatusCode::UNPROCESSABLE_ENTITY,
        FinanceError::Calculation(_) => StatusCode::SERVICE_UNAVAILABLE,
    };
    (status, Json(serde_json::json!({"error":{"code":"finance_unavailable","message":"财务数据暂不可用"}}))).into_response()
}
fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[derive(Clone, Default)]
pub(super) struct FinancePorts {
    #[cfg(feature = "isolated-loss-fixture")]
    isolated: Option<api_manger_finance::closure::isolated_loss::Capability>,
}

impl FinancePorts {
    async fn current_seal_on(
        &self,
        tx: &mut PgConnection,
        subject: &RequestIdentity,
        target: &str,
    ) -> Result<bool, FinanceError> {
        #[cfg(feature = "isolated-loss-fixture")]
        if target == api_manger_finance::closure::isolated_loss::TARGET
            && let Some(capability) = &self.isolated
        {
            return capability
                .current_seal_on(tx, subject, target)
                .await
                .map_err(|_| FinanceError::Denied);
        }
        let _ = subject;
        api_manger_finance::closure::current_seal_on(tx, target)
            .await
            .map_err(|_| FinanceError::Unavailable)
    }
}

impl TrustedHomePorts for FinancePorts {
    type Subject = RequestIdentity;

    fn now(&self) -> i64 {
        chrono::Utc::now().timestamp()
    }

    async fn confirm_current(
        &self,
        tx: &mut PgConnection,
        subject: &Self::Subject,
    ) -> Result<(), FinanceError> {
        subject.lock(tx).await.map_err(map_access)?;
        Ok(())
    }

    async fn resolve(
        &self,
        tx: &mut PgConnection,
        subject: &Self::Subject,
        target: &str,
    ) -> Result<Registration, FinanceError> {
        // 先锁用户和会话。登记键不可变；此处只定位实例 ID，随后由权限端口依次锁实例和授权。
        subject.lock(tx).await.map_err(map_access)?;
        let instance: Option<i64> = sqlx::query_scalar(
            "SELECT instance_id FROM access_instance_targets WHERE stable_key=$1",
        )
        .bind(target)
        .fetch_optional(&mut *tx)
        .await?;
        let instance = instance.ok_or(FinanceError::Denied)?;
        subject
            .instance(tx, instance, Permission::Read)
            .await
            .map_err(map_access)?;
        let row = sqlx::query("SELECT t.target_key,t.instance_id,t.ledger_instance_id,t.channel_id,t.group_id,t.requested_model,t.upstream_model,t.purpose,t.binding_generation,t.billing_unit,t.currency,t.period_start,t.period_end,t.registration_revision,t.max_age_seconds,CASE WHEN octet_length(t.billing_rules::text)<=65536 THEN t.billing_rules END AS billing_rules,CASE WHEN octet_length(t.exchange_rates::text)<=65536 THEN t.exchange_rates END AS exchange_rates,t.low_margin,t.cache_deviation,t.minimum_samples,t.provenance FROM finance_read_targets t JOIN access_instance_targets a ON a.stable_key=t.target_key AND a.instance_id=t.instance_id WHERE t.target_key=$1 AND t.instance_id=$2 FOR SHARE OF t,a")
            .bind(target).bind(instance).fetch_optional(&mut *tx).await?.ok_or(FinanceError::Denied)?;
        let sources = sqlx::query("SELECT source_namespace,evidence_side FROM finance_read_sources WHERE target_key=$1 ORDER BY evidence_side,source_namespace LIMIT 9 FOR SHARE")
            .bind(target).fetch_all(&mut *tx).await?;
        if sources.is_empty() || sources.len() > 8 {
            return Err(FinanceError::Denied);
        }
        let mut namespaces = BTreeSet::new();
        for source in sources {
            let side = match source.try_get::<&str, _>("evidence_side")? {
                "downstream" => Side::Downstream,
                "upstream" => Side::Upstream,
                _ => return Err(FinanceError::Unavailable),
            };
            namespaces.insert(Namespace {
                side,
                source: source.try_get("source_namespace")?,
                instance_id: row.try_get("ledger_instance_id")?,
                binding_generation: u64::try_from(row.try_get::<i64, _>("binding_generation")?)
                    .map_err(|_| FinanceError::Unavailable)?,
            });
        }
        let unit = match row.try_get::<&str, _>("billing_unit")? {
            "million_tokens" => Unit::MillionTokens,
            "image" => Unit::Image,
            _ => return Err(FinanceError::Unavailable),
        };
        let provenance = parse_provenance(row.try_get("provenance")?)?;
        let rules: Vec<BillingRule> = serde_json::from_value(row.try_get("billing_rules")?)
            .map_err(|_| FinanceError::Unavailable)?;
        let rates: Vec<api_manger_finance::ExchangeRate> =
            serde_json::from_value(row.try_get("exchange_rates")?)
                .map_err(|_| FinanceError::Unavailable)?;
        // HomeReader 会再次校验登记 JSON；表约束和目标行大小共同限制输入。
        let ledger_instance: String = row.try_get("ledger_instance_id")?;
        let binding_generation: i64 = row.try_get("binding_generation")?;
        // 锁定每个精确来源的当前 fence，并保持到事务提交。
        let fence_count: i64 = sqlx::query_scalar("SELECT count(*) FROM finance_ledger_source_fences WHERE instance_id=$1 AND binding_generation=$2 AND source_namespace=ANY($3)")
            .bind(&ledger_instance).bind(binding_generation).bind(namespaces.iter().map(|n|n.source.clone()).collect::<Vec<_>>())
            .fetch_one(&mut *tx).await?;
        if fence_count
            != namespaces
                .iter()
                .map(|n| &n.source)
                .collect::<BTreeSet<_>>()
                .len() as i64
        {
            return Err(FinanceError::Denied);
        }
        let locked: Vec<String> = sqlx::query_scalar("SELECT source_namespace FROM finance_ledger_source_fences WHERE instance_id=$1 AND binding_generation=$2 AND source_namespace=ANY($3) AND authorized ORDER BY source_namespace FOR SHARE")
            .bind(&ledger_instance).bind(binding_generation).bind(namespaces.iter().map(|n|n.source.clone()).collect::<Vec<_>>())
            .fetch_all(tx).await?;
        if locked.into_iter().collect::<BTreeSet<_>>()
            != namespaces.iter().map(|n| n.source.clone()).collect()
        {
            return Err(FinanceError::Denied);
        }
        Ok(Registration {
            basis: Basis {
                scope: Scope {
                    instance_id: ledger_instance,
                    binding_generation: u64::try_from(binding_generation)
                        .map_err(|_| FinanceError::Unavailable)?,
                    channel_id: row.try_get("channel_id")?,
                    group_id: row.try_get("group_id")?,
                    model: row.try_get("requested_model")?,
                    purpose: row.try_get("purpose")?,
                    unit,
                    window: Window {
                        start: row.try_get("period_start")?,
                        end: row.try_get("period_end")?,
                    },
                },
                upstream_model: row.try_get("upstream_model")?,
                currency: row.try_get::<String, _>("currency")?.trim().into(),
            },
            revision: u64::try_from(row.try_get::<i64, _>("registration_revision")?)
                .map_err(|_| FinanceError::Unavailable)?,
            namespaces,
            provenance,
            max_age_seconds: row.try_get("max_age_seconds")?,
            billing_rules: rules,
            exchange_rates: rates,
            low_margin: row.try_get("low_margin")?,
            cache_deviation: row.try_get("cache_deviation")?,
            minimum_samples: usize::try_from(row.try_get::<i32, _>("minimum_samples")?)
                .map_err(|_| FinanceError::Unavailable)?,
        })
    }

    async fn load_target(
        &self,
        tx: &mut PgConnection,
        subject: &Self::Subject,
        target: &str,
        registration: &Registration,
        as_of: i64,
    ) -> Result<Snapshot, FinanceError> {
        // resolve 已持有当前用户→会话→实例→许可→登记→来源锁；同事务比较完整记录摘要。
        let mut snapshot = self.load(tx, registration).await?;
        snapshot.scope_complete = self.current_seal_on(tx, subject, target).await?;
        snapshot.traffic = traffic::load_optional(tx, subject, target, registration, as_of).await?;
        Ok(snapshot)
    }

    async fn load(
        &self,
        tx: &mut PgConnection,
        registration: &Registration,
    ) -> Result<Snapshot, FinanceError> {
        let scope = &registration.basis.scope;
        let sources: Vec<String> = registration
            .namespaces
            .iter()
            .map(|n| n.source.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let rows = sqlx::query("SELECT e.record_kind,e.source_namespace,e.provenance,CASE WHEN octet_length(e.payload::text)<=32768 AND sum(octet_length(e.payload::text)::bigint) OVER ()<=2097152 THEN e.payload END AS payload,b.frozen_at,b.watermark_end,floor(extract(epoch from b.created_at))::bigint AS updated_at FROM finance_ledger_events e JOIN finance_ledger_batches b ON b.id=e.batch_id JOIN finance_ledger_source_fences f ON f.source_namespace=e.source_namespace AND f.instance_id=e.instance_id AND f.binding_generation=e.binding_generation WHERE e.instance_id=$1 AND e.channel_id=$2 AND e.group_id=$3 AND e.requested_model=$4 AND e.upstream_model=$5 AND e.binding_generation=$6 AND e.currency=$7 AND e.billing_unit=$8 AND e.period_start=$9 AND e.period_end=$10 AND e.payload->'data'->'scope'->>'purpose'=$11 AND e.source_namespace=ANY($12) AND b.authorization_state='authorized' AND b.source_verification='verified' AND f.authorized ORDER BY e.occurred_at,e.source_namespace,e.stable_record_key LIMIT 5001")
            .bind(&scope.instance_id).bind(&scope.channel_id).bind(&scope.group_id).bind(&scope.model).bind(&registration.basis.upstream_model)
            .bind(i64::try_from(scope.binding_generation).map_err(|_| FinanceError::Invalid)?).bind(&registration.basis.currency).bind(unit(&scope.unit)).bind(scope.window.start).bind(scope.window.end).bind(&scope.purpose).bind(&sources).fetch_all(&mut *tx).await?;
        if rows.len() > home::MAX_RECORDS {
            return Err(FinanceError::Limit);
        }
        let mut requests: Vec<Request> = Vec::new();
        let mut attempts: Vec<Attempt> = Vec::new();
        let mut coverage: Vec<AttemptCoverage> = Vec::new();
        let mut bills: Vec<Bill> = Vec::new();
        let mut updated_at = 0_i64;
        let mut frozen_at = 0_i64;
        let mut watermark = 0_i64;
        for row in rows {
            if parse_provenance(row.try_get("provenance")?)? != registration.provenance {
                return Err(FinanceError::ScopeMismatch);
            }
            let kind: String = row.try_get("record_kind")?;
            let payload: serde_json::Value = row.try_get("payload")?;
            match (
                kind.as_str(),
                serde_json::from_value::<FinanceEvent>(payload)
                    .map_err(|_| FinanceError::Unavailable)?,
            ) {
                ("request", FinanceEvent::Request(v)) => requests.push(v),
                ("attempt", FinanceEvent::Attempt(v)) => attempts.push(v),
                ("coverage", FinanceEvent::Coverage(v)) => coverage.push(v),
                ("bill", FinanceEvent::Bill(v)) => bills.push(v),
                _ => return Err(FinanceError::Unavailable),
            }
            updated_at = updated_at.max(row.try_get("updated_at")?);
            frozen_at = frozen_at.max(row.try_get("frozen_at")?);
            watermark = watermark.max(row.try_get("watermark_end")?);
        }
        let input = Input {
            provenance: registration.provenance.clone(),
            currency: registration.basis.currency.clone(),
            window: scope.window.clone(),
            minimum_samples: registration.minimum_samples,
            low_margin: registration.low_margin,
            cache_deviation: registration.cache_deviation,
            rules: registration.billing_rules.clone(),
            exchange_rates: registration.exchange_rates.clone(),
            requests,
            attempts,
            attempt_coverage: coverage,
            bills,
        };
        // 刷新水位不是封窗；只由 load_target 的当前原生声明证明提升完整性。
        Ok(Snapshot {
            registration: registration.clone(),
            input,
            updated_at,
            frozen_at,
            watermark,
            scope_complete: false,
            traffic: None,
        })
    }
}
fn map_access(error: api_manger_access::Error) -> FinanceError {
    match error {
        api_manger_access::Error::Unauthenticated => FinanceError::Unauthenticated,
        _ => FinanceError::Denied,
    }
}
fn unit(unit: &Unit) -> &'static str {
    match unit {
        Unit::MillionTokens => "million_tokens",
        Unit::Image => "image",
    }
}
fn parse_provenance(value: &str) -> Result<Provenance, FinanceError> {
    match value {
        "synthetic" => Ok(Provenance::Synthetic),
        "observed" => Ok(Provenance::Observed),
        _ => Err(FinanceError::Unavailable),
    }
}
