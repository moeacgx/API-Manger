use crate::*;
use api_manger_traffic::{
    Id, Window,
    newapi::{self, ObservationReason, ReadOutcome},
};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};

pub struct ObservationStore<P> {
    pool: PgPool,
    ports: Option<P>,
}
impl<P: TrustedPorts> ObservationStore<P> {
    pub fn new(pool: PgPool, ports: Option<P>) -> Self {
        Self { pool, ports }
    }
    fn ports(&self) -> Result<&P, Error> {
        self.ports.as_ref().ok_or(Error::Disabled)
    }

    /// 目标只是登记选择器；主体、实例、来源、窗口和许可均通过受信端口解析。
    pub async fn collect(&self, subject: &P::Subject, target: &Id) -> Result<Receipt, Error> {
        let ports = self.ports()?;
        let authority = ports.lock_authority().await?;
        let mut tx = begin(&self.pool).await?;
        let before = ports.resolve(&mut tx, subject, target).await?;
        before.validate(ports.now())?;
        fence(&mut tx, target, &before).await?;
        check_evicted(&mut tx, target, &before).await?;
        ports.before_commit(&mut tx, subject, target).await?;
        tx.commit().await?;
        drop(authority);
        let now = ports.now();
        before.validate(now)?;
        if now.saturating_sub(before.window.end) > RETENTION_SECONDS {
            return Err(Error::ExpiredInput);
        }
        let request = before.request(now)?;
        // 网络阶段不占数据库事务；端口只返回原始有界正文，不能提交自造 Observation。
        let response = ports.fetch(&before, &request).await?;
        let outcome =
            newapi::decode_stability(&request, response, ports.now(), before.max_age_seconds)
                .map_err(Error::Protocol)?;
        let sample = match outcome {
            ReadOutcome::Observed(observation) => Sample {
                metrics: Some(observation.metrics),
                metadata: observation.metadata,
                reasons: observation.reasons,
            },
            ReadOutcome::NoMatchingRow { metadata } => Sample {
                metrics: None,
                metadata: *metadata,
                reasons: vec![
                    ObservationReason::NonAtomicAggregates,
                    ObservationReason::NoTargetClosureWatermark,
                    ObservationReason::FiltersNotEchoed,
                    ObservationReason::UpstreamOriginNotReported,
                ],
            },
        };
        let authority = ports.lock_authority().await?;
        let mut tx = begin(&self.pool).await?;
        let current = ports.resolve(&mut tx, subject, target).await?;
        let now = ports.now();
        current.validate(now)?;
        if current.scope() != before.scope() || current.window != before.window {
            return Err(Error::Changed);
        }
        if now.saturating_sub(current.window.end) > RETENTION_SECONDS {
            return Err(Error::ExpiredInput);
        }
        let latest = fence(&mut tx, target, &current).await?;
        check_evicted(&mut tx, target, &current).await?;
        let scope = current.scope();
        let instance = current.proof.key.instance.as_str();
        let start = current.window.start as i64;
        let end = current.window.end as i64;
        let payload = serde_json::to_value(&sample).map_err(|_| Error::Invalid)?;
        let encoded = serde_json::to_vec(&payload).map_err(|_| Error::Invalid)?;
        if encoded.len() > newapi::MAX_RESPONSE_BYTES {
            return Err(Error::Invalid);
        }
        // 新鲜度是读取时状态，不参与样本身份；相同响应随时间变旧仍然是重放。
        let identity =
            serde_json::to_vec(&(&sample.metrics, &sample.metadata)).map_err(|_| Error::Invalid)?;
        let hash = format!("{:x}", Sha256::digest(identity));
        let existing=sqlx::query("SELECT sample_hash,late,conflicting FROM traffic_observation_samples WHERE instance_id=$1 AND target_id=$2 AND scope_hash=$3 AND window_end=$4 AND window_start=$5 ORDER BY id LIMIT 4")
            .bind(instance).bind(target.as_str()).bind(&scope).bind(end).bind(start).fetch_all(&mut *tx).await?;
        if let Some(row) = existing
            .iter()
            .find(|row| row.get::<String, _>("sample_hash") == hash)
        {
            return Ok(Receipt {
                disposition: Disposition::Replay,
                late: row.get("late"),
                conflicting: row.get("conflicting"),
            });
        }
        let late = latest.is_some_and(|latest| end < latest);
        let conflicting = !existing.is_empty();
        if existing.len() as i64 >= MAX_WINDOW_VARIANTS {
            return Ok(Receipt {
                disposition: Disposition::WindowCapacity,
                late,
                conflicting: true,
            });
        }
        if conflicting {
            sqlx::query("UPDATE traffic_observation_samples SET conflicting=true WHERE instance_id=$1 AND target_id=$2 AND scope_hash=$3 AND window_end=$4 AND window_start=$5")
                .bind(instance).bind(target.as_str()).bind(&scope).bind(end).bind(start).execute(&mut *tx).await?;
        }
        sqlx::query("INSERT INTO traffic_observation_samples (instance_id,target_id,scope_hash,generation,window_start,window_end,received_at,sample_hash,sample,conflicting,late) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)")
            .bind(instance).bind(target.as_str()).bind(&scope).bind(current.proof.key.binding_generation as i64).bind(start).bind(end).bind(now as i64).bind(hash).bind(payload).bind(conflicting).bind(late).execute(&mut *tx).await?;
        sqlx::query("UPDATE traffic_observation_fences SET latest_end=GREATEST(latest_end,$3) WHERE instance_id=$1 AND target_id=$2")
            .bind(instance).bind(target.as_str()).bind(end).execute(&mut *tx).await?;
        prune_on(&mut tx, instance, target, now).await?;
        // 每次最多新增一行；索引顺序截断到固定数量，不遍历其他实例或目标。
        sqlx::query("WITH removed AS (DELETE FROM traffic_observation_samples WHERE id IN (SELECT id FROM traffic_observation_samples WHERE instance_id=$1 AND target_id=$2 ORDER BY window_end DESC,window_start DESC,id DESC OFFSET $3 LIMIT 1) RETURNING window_end) UPDATE traffic_observation_fences SET evicted_through_end=GREATEST(evicted_through_end,(SELECT max(window_end) FROM removed)) WHERE instance_id=$1 AND target_id=$2")
            .bind(instance).bind(target.as_str()).bind(MAX_ROWS_PER_TARGET).execute(&mut *tx).await?;
        ports.before_commit(&mut tx, subject, target).await?;
        tx.commit().await?;
        drop(authority);
        Ok(Receipt {
            disposition: if conflicting {
                Disposition::WindowChanged
            } else {
                Disposition::Inserted
            },
            late,
            conflicting,
        })
    }

    /// 目录/运营首页只读；无样本绝不触发 GET 或补采。每次只查询一个已授权登记。
    pub async fn page(
        &self,
        subject: &P::Subject,
        target: &Id,
        query: PageQuery,
    ) -> Result<ObservationPage, Error> {
        let ports = self.ports()?;
        if !(1..=100).contains(&query.limit) {
            return Err(Error::Invalid);
        }
        let mut tx = begin(&self.pool).await?;
        let registration = ports.resolve(&mut tx, subject, target).await?;
        let now = ports.now();
        registration.validate(now)?;
        let latest = fence(&mut tx, target, &registration).await?;
        let page = history_page_on(
            &mut tx,
            target,
            &HistoryRegistration::from(&registration),
            query,
            now,
            latest,
        )
        .await?;
        tx.commit().await?;
        Ok(page)
    }
    /// 按受信目标分批清理，最多64行；无全表清理、无下游请求。
    pub async fn prune(&self, subject: &P::Subject, target: &Id) -> Result<u64, Error> {
        let ports = self.ports()?;
        let mut tx = begin(&self.pool).await?;
        let registration = ports.resolve(&mut tx, subject, target).await?;
        registration.validate(ports.now())?;
        fence(&mut tx, target, &registration).await?;
        let deleted = prune_on(
            &mut tx,
            registration.proof.key.instance.as_str(),
            target,
            ports.now(),
        )
        .await?;
        tx.commit().await?;
        Ok(deleted)
    }
}

async fn begin(pool: &PgPool) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout='3s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout='1s'")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

async fn check_evicted(
    tx: &mut PgConnection,
    target: &Id,
    registration: &Registration,
) -> Result<(), Error> {
    let evicted:Option<i64>=sqlx::query_scalar("SELECT evicted_through_end FROM traffic_observation_fences WHERE instance_id=$1 AND target_id=$2")
        .bind(registration.proof.key.instance.as_str()).bind(target.as_str()).fetch_one(tx).await?;
    if evicted.is_some_and(|end| registration.window.end as i64 <= end) {
        Err(Error::HistoryEvicted)
    } else {
        Ok(())
    }
}

async fn prune_on(
    tx: &mut PgConnection,
    instance: &str,
    target: &Id,
    now: u64,
) -> Result<u64, Error> {
    Ok(sqlx::query("DELETE FROM traffic_observation_samples WHERE id IN (SELECT id FROM traffic_observation_samples WHERE instance_id=$1 AND target_id=$2 AND window_end<$3 ORDER BY window_end,window_start,id LIMIT $4)")
        .bind(instance).bind(target.as_str()).bind(now.saturating_sub(RETENTION_SECONDS) as i64).bind(PRUNE_BATCH).execute(tx).await?.rows_affected())
}

async fn fence(
    tx: &mut PgConnection,
    target: &Id,
    registration: &Registration,
) -> Result<Option<i64>, Error> {
    let instance = registration.proof.key.instance.as_str();
    let scope = registration.scope();
    let generation = registration.proof.key.binding_generation as i64;
    let revision = registration.revision as i64;
    sqlx::query("INSERT INTO traffic_observation_fences (instance_id,target_id,revision,generation,scope_hash) VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
        .bind(instance).bind(target.as_str()).bind(revision).bind(generation).bind(&scope).execute(&mut *tx).await?;
    let row=sqlx::query("SELECT revision,generation,scope_hash,latest_end FROM traffic_observation_fences WHERE instance_id=$1 AND target_id=$2 FOR UPDATE")
        .bind(instance).bind(target.as_str()).fetch_one(&mut *tx).await?;
    let old_revision: i64 = row.get("revision");
    let old_generation: i64 = row.get("generation");
    let old_scope: String = row.get("scope_hash");
    if revision < old_revision
        || generation < old_generation
        || (revision == old_revision && scope != old_scope)
    {
        return Err(Error::Changed);
    }
    if scope != old_scope {
        sqlx::query("UPDATE traffic_observation_fences SET revision=$3,generation=$4,scope_hash=$5,latest_end=NULL WHERE instance_id=$1 AND target_id=$2")
            .bind(instance).bind(target.as_str()).bind(revision).bind(generation).bind(scope).execute(tx).await?;
        Ok(None)
    } else {
        Ok(row.get("latest_end"))
    }
}

fn view(
    row: PgRow,
    registration: &HistoryRegistration,
    now: u64,
) -> Result<ObservationView, Error> {
    let mut sample: Sample =
        serde_json::from_value(row.try_get("sample")?).map_err(|_| Error::Unavailable)?;
    let end = row.try_get::<i64, _>("window_end")? as u64;
    let state = if now.saturating_sub(end) > registration.max_age_seconds
        || now.saturating_sub(sample.metadata.generated_at) > registration.max_age_seconds
    {
        State::Stale
    } else {
        match &sample.metrics {
            None => State::NoMatchingRow,
            Some(m) if m.channel_attempt_count == 0 => State::NoSamples,
            Some(_) => State::Observed,
        }
    };
    if state == State::Stale && !sample.reasons.contains(&ObservationReason::Stale) {
        sample.reasons.push(ObservationReason::Stale);
    }
    Ok(ObservationView {
        id: row.try_get("id")?,
        window: Window {
            start: row.try_get::<i64, _>("window_start")? as u64,
            end,
        },
        generation: row.try_get::<i64, _>("generation")? as u64,
        source: registration.proof.source.as_str().to_owned(),
        source_commit: newapi::SOURCE_COMMIT,
        requested_source: "live/relay (请求约束，源站未完整回显)",
        complete: false,
        suitability: Suitability::AggregateOnly,
        conflicting: row.try_get("conflicting")?,
        late: row.try_get("late")?,
        state,
        received_at: row.try_get::<i64, _>("received_at")? as u64,
        sample,
    })
}

/// 调用方必须先在同一事务按用户→会话→实例→授权→登记顺序锁定并核验当前范围。
/// 此入口只执行 SELECT（含行锁），绝不创建/修正栅栏、刷新会话或清理数据。
pub async fn read_history_on(
    conn: &mut PgConnection,
    target: &Id,
    registration: &HistoryRegistration,
    query: PageQuery,
    now: u64,
) -> Result<ObservationPage, Error> {
    registration.validate(now)?;
    if !(1..=100).contains(&query.limit) {
        return Err(Error::Invalid);
    }
    validate_cursor(&query, target, registration, now)?;
    let row=sqlx::query("SELECT revision,generation,scope_hash,latest_end FROM traffic_observation_fences WHERE instance_id=$1 AND target_id=$2 FOR SHARE")
        .bind(registration.proof.key.instance.as_str()).bind(target.as_str()).fetch_optional(&mut *conn).await?;
    let Some(row) = row else {
        return Ok(ObservationPage {
            items: vec![],
            next: None,
            state: State::NeverObserved,
            complete: false,
            suitability: Suitability::AggregateOnly,
        });
    };
    if row.try_get::<i64, _>("revision")? != registration.revision as i64
        || row.try_get::<i64, _>("generation")? != registration.proof.key.binding_generation as i64
        || row.try_get::<String, _>("scope_hash")? != registration.scope()
    {
        return Err(Error::Changed);
    }
    history_page_on(
        conn,
        target,
        registration,
        query,
        now,
        row.try_get("latest_end")?,
    )
    .await
}

/// 精确窗口读取与历史分页共享登记校验、当前栅栏及行codec，绝不创建栅栏或补采。
/// 调用方已锁当前用户/实例Read/服务许可/登记。返回全部有界变体，不能挑选最新一条。
pub async fn read_exact_window_on(
    conn: &mut PgConnection,
    target: &Id,
    registration: &HistoryRegistration,
    window: Window,
    now: u64,
) -> Result<Vec<ObservationView>, Error> {
    registration.validate(now)?;
    // 复用原协议的精确闭合桶/未来时间门禁，不把任意历史页拼成窗口。
    newapi::StabilityRequest::new(
        registration.proof.key.channel_id,
        registration.proof.key.group_code.as_str(),
        registration.proof.key.requested_model.as_str(),
        registration.proof.key.upstream_model.as_str(),
        (&registration.bucket_level, registration.bucket_seconds),
        window,
        now,
    )
    .map_err(Error::Protocol)?;
    if now.saturating_sub(window.end) > RETENTION_SECONDS {
        return Ok(vec![]);
    }
    let row=sqlx::query("SELECT revision,generation,scope_hash,evicted_through_end FROM traffic_observation_fences WHERE instance_id=$1 AND target_id=$2 FOR SHARE")
        .bind(registration.proof.key.instance.as_str()).bind(target.as_str()).fetch_optional(&mut *conn).await?;
    let Some(row) = row else {
        return Ok(vec![]);
    };
    if row.try_get::<i64, _>("revision")? != registration.revision as i64
        || row.try_get::<i64, _>("generation")? != registration.proof.key.binding_generation as i64
        || row.try_get::<String, _>("scope_hash")? != registration.scope()
    {
        return Err(Error::Changed);
    }
    if row
        .try_get::<Option<i64>, _>("evicted_through_end")?
        .is_some_and(|end| window.end as i64 <= end)
    {
        return Err(Error::HistoryEvicted);
    }
    let rows=sqlx::query("SELECT * FROM traffic_observation_samples WHERE instance_id=$1 AND target_id=$2 AND scope_hash=$3 AND generation=$4 AND window_start=$5 AND window_end=$6 ORDER BY id LIMIT 5")
        .bind(registration.proof.key.instance.as_str()).bind(target.as_str()).bind(registration.scope())
        .bind(registration.proof.key.binding_generation as i64).bind(window.start as i64).bind(window.end as i64)
        .fetch_all(conn).await?;
    if rows.len() as i64 > MAX_WINDOW_VARIANTS {
        return Err(Error::Invalid);
    }
    rows.into_iter()
        .map(|row| view(row, registration, now))
        .collect()
}

fn validate_cursor(
    query: &PageQuery,
    target: &Id,
    registration: &HistoryRegistration,
    now: u64,
) -> Result<(), Error> {
    if let Some(cursor) = &query.cursor
        && (cursor.scope != registration.scope()
            || cursor.target != target.as_str()
            || cursor.scope.len() != 64
            || cursor.id <= 0
            || cursor.ceiling < cursor.id
            || cursor.start <= 0
            || cursor.end <= cursor.start
            || cursor.end > now as i64)
    {
        return Err(Error::InvalidCursor);
    }
    Ok(())
}

async fn history_page_on(
    conn: &mut PgConnection,
    target: &Id,
    registration: &HistoryRegistration,
    query: PageQuery,
    now: u64,
    latest: Option<i64>,
) -> Result<ObservationPage, Error> {
    let scope = registration.scope();
    let instance = registration.proof.key.instance.as_str();
    let cutoff = now.saturating_sub(RETENTION_SECONDS) as i64;
    let continued = query.cursor.is_some();
    let (end, start, id, ceiling) = if let Some(cursor) = query.cursor {
        if cursor.scope != scope
            || cursor.target != target.as_str()
            || cursor.id <= 0
            || cursor.ceiling < cursor.id
            || cursor.start <= 0
            || cursor.end <= cursor.start
        {
            return Err(Error::InvalidCursor);
        }
        (cursor.end, cursor.start, cursor.id, cursor.ceiling)
    } else {
        // 单目标最多512行；max(id)不会扫描全账本。后续页不混入分页开始后的新行。
        let ceiling:Option<i64>=sqlx::query_scalar("SELECT max(id) FROM traffic_observation_samples WHERE instance_id=$1 AND target_id=$2 AND scope_hash=$3")
                .bind(instance).bind(target.as_str()).bind(&scope).fetch_one(&mut *conn).await?;
        (i64::MAX, i64::MAX, i64::MAX, ceiling.unwrap_or(0))
    };
    let mut rows=sqlx::query("SELECT * FROM traffic_observation_samples WHERE instance_id=$1 AND target_id=$2 AND scope_hash=$3 AND window_end >= $4 AND (window_end,window_start,id)<($5,$6,$7) AND id<=$8 AND generation=$10 ORDER BY window_end DESC,window_start DESC,id DESC LIMIT $9")
            .bind(instance).bind(target.as_str()).bind(&scope).bind(cutoff).bind(end).bind(start).bind(id).bind(ceiling).bind(i64::from(query.limit)+1).bind(registration.proof.key.binding_generation as i64).fetch_all(&mut *conn).await?;
    let has_more = rows.len() > usize::from(query.limit);
    rows.truncate(usize::from(query.limit));
    let next = if has_more {
        rows.last().map(|row| PageCursor {
            scope: scope.clone(),
            target: target.as_str().to_owned(),
            end: row.get("window_end"),
            start: row.get("window_start"),
            id: row.get("id"),
            ceiling,
        })
    } else {
        None
    };
    let items = rows
        .into_iter()
        .map(|row| view(row, registration, now))
        .collect::<Result<Vec<_>, _>>()?;
    let state =
        items
            .first()
            .map(|item| item.state)
            .unwrap_or(if latest.is_some_and(|end| end < cutoff) {
                State::Expired
            } else {
                if continued {
                    State::EndOfPage
                } else {
                    State::NeverObserved
                }
            });
    Ok(ObservationPage {
        items,
        next,
        state,
        complete: false,
        suitability: Suitability::AggregateOnly,
    })
}
