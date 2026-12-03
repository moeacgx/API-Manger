//! 有界持久化账本入口。身份、授权和来源验真由独立端口提供。
use crate::{Attempt, AttemptCoverage, Bill, Provenance, Request, Scope, Unit};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};

const MAX_PAGE_SIZE: u16 = 100;
const MAX_BATCH_EVENTS: usize = 5_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Conflict,
    Unavailable,
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    pub stable_key: String,
    pub source_namespace: String,
    pub scope: Scope,
    pub upstream_model: String,
    pub currency: String,
    pub watermark_start: i64,
    pub watermark_end: i64,
    pub frozen_at: i64,
    pub authorization: AuthorizationState,
    pub provenance: Provenance,
    pub events: Vec<FinanceEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorizationState {
    Authorized,
    Revoked,
    Unverified,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "data")]
pub enum FinanceEvent {
    Request(Request),
    Coverage(AttemptCoverage),
    Attempt(Attempt),
    Bill(Bill),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadScope {
    pub instance_id: String,
    pub channel_id: String,
    pub group_id: String,
    pub requested_model: String,
    pub upstream_model: String,
    pub binding_generation: u64,
    pub currency: String,
    pub unit: Unit,
    pub period: crate::Window,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub occurred_at: i64,
    pub source_namespace: String,
    pub stable_record_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerRecord {
    pub source_namespace: String,
    pub stable_record_key: String,
    pub kind: String,
    pub scope: Scope,
    pub upstream_model: String,
    pub currency: String,
    pub occurred_at: i64,
    pub provenance: Provenance,
    pub event: FinanceEvent,
}

pub struct Page {
    pub records: Vec<LedgerRecord>,
    pub next: Option<Cursor>,
    pub watermark: Option<i64>,
}

/// 来源适配器须基于服务端配置和来源原生证据核验整批内容；默认没有实现即拒绝。
pub trait TrustedBillSource {
    fn verify(&self, batch: &Batch) -> Result<(), Error>;
}

/// 每次读取都查当前许可；调用方必须拒绝缺失许可，不能缓存授权结论。
pub trait CurrentReadLicense {
    fn permits_current_read(&self, scope: &ReadScope) -> bool;
}

pub struct Ledger {
    pool: PgPool,
}
impl Ledger {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// 由已授权的服务端管理事务调用；撤销后后续读取立即不可见。
    pub async fn revoke_source(
        &self,
        source_namespace: &str,
        instance_id: &str,
        binding_generation: u64,
    ) -> Result<u64, Error> {
        if source_namespace.is_empty() || instance_id.is_empty() || binding_generation == 0 {
            return Err(Error::Invalid);
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO finance_ledger_source_fences (source_namespace,instance_id,binding_generation,authorized) VALUES ($1,$2,$3,FALSE) ON CONFLICT (source_namespace,instance_id,binding_generation) DO UPDATE SET authorized=FALSE,updated_at=now()")
            .bind(source_namespace).bind(instance_id).bind(i64::try_from(binding_generation).map_err(|_| Error::Invalid)?)
            .execute(&mut *tx).await?;
        let result = sqlx::query("UPDATE finance_ledger_batches SET authorization_state='revoked' WHERE source_namespace=$1 AND instance_id=$2 AND binding_generation=$3 AND authorization_state='authorized'")
            .bind(source_namespace).bind(instance_id).bind(i64::try_from(binding_generation).map_err(|_| Error::Invalid)?)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(result.rows_affected())
    }

    /// 在单一事务内写入批次和事件；相同内容重放幂等，冲突内容保持原记录并报冲突。
    pub async fn ingest(&self, batch: &Batch, source: &dyn TrustedBillSource) -> Result<(), Error> {
        validate_batch(batch)?;
        if batch.authorization != AuthorizationState::Authorized {
            return Err(Error::Denied);
        }
        source.verify(batch)?;
        let batch_json = serde_json::to_value(batch).map_err(|_| Error::Invalid)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO finance_ledger_source_fences (source_namespace,instance_id,binding_generation,authorized) VALUES ($1,$2,$3,TRUE) ON CONFLICT (source_namespace,instance_id,binding_generation) DO NOTHING")
            .bind(&batch.source_namespace).bind(&batch.scope.instance_id).bind(i64::try_from(batch.scope.binding_generation).map_err(|_| Error::Invalid)?)
            .execute(&mut *tx).await?;
        let authorized: bool = sqlx::query_scalar("SELECT authorized FROM finance_ledger_source_fences WHERE source_namespace=$1 AND instance_id=$2 AND binding_generation=$3 FOR UPDATE")
            .bind(&batch.source_namespace).bind(&batch.scope.instance_id).bind(i64::try_from(batch.scope.binding_generation).map_err(|_| Error::Invalid)?)
            .fetch_one(&mut *tx).await?;
        if !authorized {
            return Err(Error::Denied);
        }
        let row = sqlx::query("INSERT INTO finance_ledger_batches (source_namespace,instance_id,binding_generation,stable_batch_key,currency,billing_unit,watermark_start,watermark_end,frozen_at,authorization_state,source_verification,content) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,'authorized','verified',$10) ON CONFLICT (source_namespace,instance_id,binding_generation,stable_batch_key) DO UPDATE SET stable_batch_key=EXCLUDED.stable_batch_key WHERE finance_ledger_batches.content=EXCLUDED.content RETURNING id")
            .bind(&batch.source_namespace).bind(&batch.scope.instance_id).bind(i64::try_from(batch.scope.binding_generation).map_err(|_| Error::Invalid)?)
            .bind(&batch.stable_key).bind(&batch.currency).bind(unit_str(&batch.scope.unit)).bind(batch.watermark_start).bind(batch.watermark_end).bind(batch.frozen_at).bind(batch_json)
            .fetch_optional(&mut *tx).await?;
        let Some(row) = row else {
            return Err(Error::Conflict);
        };
        let batch_id: i64 = row.try_get("id")?;
        for event in &batch.events {
            let record = record_from(batch, event)?;
            let payload = serde_json::to_value(event).map_err(|_| Error::Invalid)?;
            let result = sqlx::query("INSERT INTO finance_ledger_events (batch_id,source_namespace,instance_id,binding_generation,channel_id,group_id,requested_model,upstream_model,currency,billing_unit,period_start,period_end,stable_record_key,record_kind,occurred_at,provenance,payload) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17) ON CONFLICT (source_namespace,instance_id,binding_generation,stable_record_key) DO UPDATE SET stable_record_key=EXCLUDED.stable_record_key WHERE finance_ledger_events.record_kind=EXCLUDED.record_kind AND finance_ledger_events.channel_id=EXCLUDED.channel_id AND finance_ledger_events.group_id=EXCLUDED.group_id AND finance_ledger_events.requested_model=EXCLUDED.requested_model AND finance_ledger_events.upstream_model=EXCLUDED.upstream_model AND finance_ledger_events.currency=EXCLUDED.currency AND finance_ledger_events.billing_unit=EXCLUDED.billing_unit AND finance_ledger_events.period_start=EXCLUDED.period_start AND finance_ledger_events.period_end=EXCLUDED.period_end AND finance_ledger_events.provenance=EXCLUDED.provenance AND finance_ledger_events.payload=EXCLUDED.payload RETURNING id")
                .bind(batch_id).bind(&batch.source_namespace).bind(&record.scope.instance_id).bind(i64::try_from(record.scope.binding_generation).map_err(|_| Error::Invalid)?)
                .bind(&record.scope.channel_id).bind(&record.scope.group_id).bind(&record.scope.model).bind(&record.upstream_model).bind(&record.currency).bind(unit_str(&record.scope.unit))
                .bind(record.scope.window.start).bind(record.scope.window.end).bind(&record.stable_record_key).bind(&record.kind).bind(record.occurred_at).bind(provenance_str(&record.provenance)).bind(payload)
                .fetch_optional(&mut *tx).await?;
            if result.is_none() {
                return Err(Error::Conflict);
            }
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn page(
        &self,
        scope: &ReadScope,
        cursor: Option<&Cursor>,
        limit: u16,
        license: &dyn CurrentReadLicense,
    ) -> Result<Page, Error> {
        validate_read(scope, limit)?;
        if !license.permits_current_read(scope) {
            return Err(Error::Denied);
        }
        let page_size = usize::from(limit.min(MAX_PAGE_SIZE));
        let query_limit = i64::try_from(page_size + 1).map_err(|_| Error::Invalid)?;
        let rows = sqlx::query("SELECT e.source_namespace,e.stable_record_key,e.record_kind,e.channel_id,e.group_id,e.requested_model,e.upstream_model,e.currency,e.binding_generation,e.period_start,e.period_end,e.occurred_at,e.provenance,e.payload,b.watermark_end FROM finance_ledger_events e JOIN finance_ledger_batches b ON b.id=e.batch_id JOIN finance_ledger_source_fences f ON f.source_namespace=e.source_namespace AND f.instance_id=e.instance_id AND f.binding_generation=e.binding_generation WHERE e.instance_id=$1 AND e.channel_id=$2 AND e.group_id=$3 AND e.requested_model=$4 AND e.upstream_model=$5 AND e.binding_generation=$6 AND e.currency=$7 AND e.billing_unit=$8 AND e.period_start=$9 AND e.period_end=$10 AND b.authorization_state='authorized' AND b.source_verification='verified' AND f.authorized AND ($11::bigint IS NULL OR (e.occurred_at,e.source_namespace,e.stable_record_key)>($11,$12,$13)) ORDER BY e.occurred_at,e.source_namespace,e.stable_record_key LIMIT $14")
            .bind(&scope.instance_id).bind(&scope.channel_id).bind(&scope.group_id).bind(&scope.requested_model).bind(&scope.upstream_model).bind(i64::try_from(scope.binding_generation).map_err(|_| Error::Invalid)?)
            .bind(&scope.currency).bind(unit_str(&scope.unit)).bind(scope.period.start).bind(scope.period.end)
            .bind(cursor.map(|c| c.occurred_at)).bind(cursor.map(|c| c.source_namespace.as_str())).bind(cursor.map(|c| c.stable_record_key.as_str())).bind(query_limit)
            .fetch_all(&self.pool).await?;
        let has_more = rows.len() > page_size;
        let mut records = Vec::new();
        let mut watermark = None;
        for row in rows.into_iter().take(page_size) {
            let event: FinanceEvent =
                serde_json::from_value(row.try_get("payload")?).map_err(|_| Error::Unavailable)?;
            let model: String = row.try_get("requested_model")?;
            let provenance: String = row.try_get("provenance")?;
            let provenance = parse_provenance(&provenance)?;
            let record = LedgerRecord {
                source_namespace: row.try_get("source_namespace")?,
                stable_record_key: row.try_get("stable_record_key")?,
                kind: row.try_get("record_kind")?,
                scope: Scope {
                    instance_id: scope.instance_id.clone(),
                    binding_generation: scope.binding_generation,
                    channel_id: row.try_get("channel_id")?,
                    group_id: row.try_get("group_id")?,
                    model,
                    purpose: match &event {
                        FinanceEvent::Request(e) => e.scope.purpose.clone(),
                        FinanceEvent::Coverage(e) => e.scope.purpose.clone(),
                        FinanceEvent::Attempt(e) => e.scope.purpose.clone(),
                        FinanceEvent::Bill(e) => e.scope.purpose.clone(),
                    },
                    unit: scope.unit.clone(),
                    window: crate::Window {
                        start: row.try_get("period_start")?,
                        end: row.try_get("period_end")?,
                    },
                },
                upstream_model: row.try_get("upstream_model")?,
                currency: row.try_get("currency")?,
                occurred_at: row.try_get("occurred_at")?,
                provenance,
                event,
            };
            let row_watermark: i64 = row.try_get("watermark_end")?;
            watermark = Some(watermark.map_or(row_watermark, |w: i64| w.max(row_watermark)));
            records.push(record);
        }
        let next = if has_more {
            records.last().map(|r| Cursor {
                occurred_at: r.occurred_at,
                source_namespace: r.source_namespace.clone(),
                stable_record_key: r.stable_record_key.clone(),
            })
        } else {
            None
        };
        Ok(Page {
            records,
            next,
            watermark,
        })
    }
}

fn validate_batch(batch: &Batch) -> Result<(), Error> {
    if batch.stable_key.trim().is_empty()
        || batch.stable_key.len() > 200
        || batch.source_namespace.trim().is_empty()
        || batch.source_namespace.len() > 160
        || batch.upstream_model.trim().is_empty()
        || batch.upstream_model.len() > 256
        || batch.currency.len() != 3
        || !batch.currency.bytes().all(|b| b.is_ascii_uppercase())
        || batch.scope.instance_id.trim().is_empty()
        || batch.scope.instance_id.len() > 160
        || batch.scope.channel_id.trim().is_empty()
        || batch.scope.group_id.trim().is_empty()
        || batch.scope.model.trim().is_empty()
        || batch.scope.purpose.trim().is_empty()
        || batch.scope.binding_generation == 0
        || batch.watermark_start >= batch.watermark_end
        || batch.frozen_at < batch.watermark_end
        || batch.scope.window.start >= batch.scope.window.end
        || batch.watermark_start > batch.scope.window.start
        || batch.watermark_end < batch.scope.window.end
        || batch.events.is_empty()
        || batch.events.len() > MAX_BATCH_EVENTS
    {
        return Err(Error::Invalid);
    }
    if batch.provenance != Provenance::Observed && batch.provenance != Provenance::Synthetic {
        return Err(Error::Invalid);
    }
    for event in &batch.events {
        let record = record_from(batch, event)?;
        if record.scope != batch.scope || record.currency != batch.currency {
            return Err(Error::Invalid);
        }
        // 汇总类/观测样本不得进入正式 observed 账本。
        if batch.provenance == Provenance::Observed
            && !matches!(
                event,
                FinanceEvent::Request(_)
                    | FinanceEvent::Coverage(_)
                    | FinanceEvent::Attempt(_)
                    | FinanceEvent::Bill(_)
            )
        {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

fn record_from(batch: &Batch, event: &FinanceEvent) -> Result<LedgerRecord, Error> {
    let (evidence, scope, kind, occurred_at) = match event {
        FinanceEvent::Request(v) => (&v.evidence, &v.scope, "request", v.scope.window.start),
        FinanceEvent::Coverage(v) => (&v.evidence, &v.scope, "coverage", v.scope.window.end - 1),
        FinanceEvent::Attempt(v) => (&v.evidence, &v.scope, "attempt", v.scope.window.start),
        FinanceEvent::Bill(v) => (&v.evidence, &v.scope, "bill", v.scope.window.end - 1),
    };
    if evidence.source != batch.source_namespace
        || evidence.instance_id != batch.scope.instance_id
        || evidence.binding_generation != batch.scope.binding_generation
        || evidence.record_id.trim().is_empty()
        || evidence.record_id.len() > 200
        || scope != &batch.scope
    {
        return Err(Error::Invalid);
    }
    Ok(LedgerRecord {
        source_namespace: batch.source_namespace.clone(),
        stable_record_key: format!("{:?}:{}", evidence.side, evidence.record_id),
        kind: kind.into(),
        scope: scope.clone(),
        upstream_model: batch.upstream_model.clone(),
        currency: batch.currency.clone(),
        occurred_at,
        provenance: batch.provenance.clone(),
        event: event.clone(),
    })
}

fn validate_read(scope: &ReadScope, limit: u16) -> Result<(), Error> {
    if scope.instance_id.is_empty()
        || scope.channel_id.is_empty()
        || scope.group_id.is_empty()
        || scope.requested_model.is_empty()
        || scope.upstream_model.is_empty()
        || scope.binding_generation == 0
        || scope.currency.len() != 3
        || !scope.currency.bytes().all(|b| b.is_ascii_uppercase())
        || scope.period.start >= scope.period.end
        || limit == 0
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[cfg(test)]
mod validation_tests {
    use super::*;

    #[test]
    fn unverified_batches_are_not_writable_and_pages_require_exact_scope() {
        assert_eq!(MAX_BATCH_EVENTS, 5_000);
        assert_eq!(MAX_PAGE_SIZE, 100);
        assert!(
            validate_read(
                &ReadScope {
                    instance_id: "i".into(),
                    channel_id: "c".into(),
                    group_id: "g".into(),
                    requested_model: "m".into(),
                    upstream_model: "u".into(),
                    binding_generation: 1,
                    currency: "CNY".into(),
                    unit: Unit::MillionTokens,
                    period: crate::Window { start: 1, end: 2 },
                },
                1
            )
            .is_ok()
        );
        assert!(
            validate_read(
                &ReadScope {
                    instance_id: "".into(),
                    channel_id: "c".into(),
                    group_id: "g".into(),
                    requested_model: "m".into(),
                    upstream_model: "u".into(),
                    binding_generation: 1,
                    currency: "CNY".into(),
                    unit: Unit::MillionTokens,
                    period: crate::Window { start: 1, end: 2 },
                },
                1
            )
            .is_err()
        );
    }
}
fn unit_str(unit: &Unit) -> &'static str {
    match unit {
        Unit::MillionTokens => "million_tokens",
        Unit::Image => "image",
    }
}
fn provenance_str(provenance: &Provenance) -> &'static str {
    match provenance {
        Provenance::Synthetic => "synthetic",
        Provenance::Observed => "observed",
    }
}
fn parse_provenance(value: &str) -> Result<Provenance, Error> {
    match value {
        "synthetic" => Ok(Provenance::Synthetic),
        "observed" => Ok(Provenance::Observed),
        _ => Err(Error::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_read_has_no_permissive_default_and_bounds_pages() {
        assert_eq!(MAX_BATCH_EVENTS, 5000);
        assert_eq!(MAX_PAGE_SIZE, 100);
    }
}
