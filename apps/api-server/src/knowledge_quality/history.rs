//! 目录试测的附属命令审计；不参与证据资格、模型输入或知识修订。
use super::*;
use api_manger_ops_assistant::store::{
    OperationEvent, OperationHistory, OperationHistoryStatus, OperationWindow, QualityOperation,
};

const WINDOW_US: i64 = 30 * 24 * 60 * 60 * 1_000_000;
const MAX_ROWS: usize = 20;

async fn permission(
    conn: &mut PgConnection,
    r: &Registration,
    actor: i64,
) -> Result<Option<i64>, Error> {
    // 来源锁已经持有。独立新许可最后加锁；所有时限按数据库真实时间复核。
    sqlx::query_scalar(
        "SELECT floor(extract(epoch FROM least(g.expires_at,q.expires_at,a.expires_at,v.expires_at))*1000000)::bigint
         FROM ops_knowledge_quality_operation_grants g
         JOIN ops_knowledge_quality_grants q ON q.selector=g.selector AND q.actor_id=g.actor_id AND q.purpose='disclose'
         JOIN ops_knowledge_catalog_activation a ON a.selector=g.selector
         JOIN ops_knowledge_catalog_targets t ON t.selector=g.selector
         JOIN quality_target_versions v ON v.line_id=t.line_id AND v.version=t.target_version
         WHERE g.selector::text=$1 AND g.actor_id=$2 AND g.purpose='disclose_quality_operations'
           AND g.enabled AND q.enabled AND a.enabled
           AND least(g.expires_at,q.expires_at,a.expires_at,v.expires_at)>clock_timestamp()
         FOR SHARE OF g",
    )
    .bind(&r.selector).bind(actor).fetch_optional(conn).await.map_err(db)
}

pub(super) async fn read(
    conn: &mut PgConnection,
    target: &Target,
    access: &EvidenceAccess,
    window: Option<OperationWindow>,
) -> Result<OperationHistory, Error> {
    if access.purpose() != EvidencePurpose::Consultation {
        return Err(Error::Forbidden);
    }
    let r = source_access(conn, target, access, "disclose").await?;
    let Principal::Human(actor) = access.principal() else {
        return Err(Error::Forbidden);
    };
    let actor = actor.as_str().parse().map_err(|_| Error::Forbidden)?;
    let Some(until) = permission(conn, &r, actor).await? else {
        return Ok(OperationHistory {
            status: OperationHistoryStatus::NotAuthorized,
            ..OperationHistory::unavailable()
        });
    };
    // 仅许可成立后查操作；作业的完整目录/计划/快照关系已由 lock_consultation 核验。
    let row = sqlx::query(
        "SELECT o.id FROM quality_jobs j JOIN quality_operations o ON o.id=j.operation_id
         WHERE j.id=$1 AND j.plan_key=$2 AND j.plan_version=$3 AND j.line_id=$4 AND j.target_version=$5
           AND o.plan_key=j.plan_key AND o.plan_version=j.plan_version
           AND (SELECT count(*) FROM (SELECT 1 FROM quality_jobs peer WHERE peer.operation_id=o.id LIMIT 2) bounded)=1
         FOR SHARE OF j,o",
    ).bind(&r.job_id).bind(&r.plan_key).bind(r.plan_version).bind(&r.line_id).bind(r.target_version)
        .fetch_optional(&mut *conn).await.map_err(db)?.ok_or(Error::Conflict)?;
    let operation: String = row.try_get("id").map_err(db)?;
    let now: i64 =
        sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp())*1000000)::bigint")
            .fetch_one(&mut *conn)
            .await
            .map_err(db)?;
    let window = window.unwrap_or(OperationWindow {
        start_us: now - WINDOW_US,
        end_us: now,
    });
    if window.start_us < 0
        || window.end_us > now
        || window.end_us.checked_sub(window.start_us) != Some(WINDOW_US)
    {
        return Err(Error::Invalid);
    }
    let start = chrono::DateTime::from_timestamp_micros(window.start_us).ok_or(Error::Invalid)?;
    let end = chrono::DateTime::from_timestamp_micros(window.end_us).ok_or(Error::Invalid)?;
    // 原窗口之外出现本目标的新事件须刷新，不能把等待前的历史称为当前历史。
    let newer: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM quality_audit WHERE plan_key=$1 AND version=$2
         AND ((operation='enqueue' AND resource_id=$3) OR (operation='cancel' AND resource_id=$4))
         AND occurred_at>$5 AND occurred_at<=clock_timestamp())",
    )
    .bind(&r.plan_key)
    .bind(r.plan_version)
    .bind(&operation)
    .bind(&r.job_id)
    .bind(end)
    .fetch_one(&mut *conn)
    .await
    .map_err(db)?;
    if newer {
        return Err(Error::Conflict);
    }
    let rows = sqlx::query(
        "SELECT id,operation,floor(extract(epoch FROM occurred_at)*1000000)::bigint AS occurred,
          md5($7 || ':' || operation || ':' || resource_id) AS reference
         FROM quality_audit WHERE plan_key=$1 AND version=$2
           AND ((operation='enqueue' AND resource_id=$3) OR (operation='cancel' AND resource_id=$4))
           AND occurred_at >= $5 AND occurred_at <= $6
         ORDER BY occurred_at,id LIMIT 21 FOR SHARE",
    )
    .bind(&r.plan_key)
    .bind(r.plan_version)
    .bind(&operation)
    .bind(&r.job_id)
    .bind(start)
    .bind(end)
    .bind(&r.selector)
    .fetch_all(&mut *conn)
    .await
    .map_err(db)?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let action = match row.try_get::<&str, _>("operation").map_err(db)? {
            "enqueue" => QualityOperation::Enqueue,
            "cancel" => QualityOperation::Cancel,
            _ => return Err(Error::Unavailable),
        };
        items.push((
            row.try_get("id").map_err(db)?,
            OperationEvent {
                reference: Id::new(&format!(
                    "quality-operation:{}",
                    row.try_get::<String, _>("reference").map_err(db)?
                ))?,
                action,
                occurred_at_us: row.try_get("occurred").map_err(db)?,
            },
        ));
    }
    if permission(conn, &r, actor).await? != Some(until) {
        return Err(Error::Forbidden);
    }
    Ok(project(items, window, until))
}

fn project(
    items: Vec<(i64, OperationEvent)>,
    window: OperationWindow,
    until: i64,
) -> OperationHistory {
    let overflow = items.len() > MAX_ROWS;
    let checked_rows = items.clone();
    let mut events = Vec::<OperationEvent>::new();
    for (_, item) in items.into_iter().take(MAX_ROWS) {
        // enqueue 重放同一 operation 可能再次记审计；只说明同一命令，不声称又创建了作业。
        if !events.iter().any(|old| old.reference == item.reference) {
            events.push(item);
        }
    }
    let status = if overflow {
        OperationHistoryStatus::Partial
    } else if events.is_empty() {
        OperationHistoryStatus::NoMatchingEvents
    } else if !events.iter().any(|e| e.action == QualityOperation::Enqueue) {
        OperationHistoryStatus::Partial
    } else {
        OperationHistoryStatus::Available
    };
    OperationHistory {
        status,
        window: Some(window),
        events,
        checked_rows,
        valid_until_us: Some(until),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(id: i64, action: QualityOperation) -> (i64, OperationEvent) {
        (
            id,
            OperationEvent {
                reference: Id::new(match action {
                    QualityOperation::Enqueue => "quality-operation:opaque-enqueue",
                    QualityOperation::Cancel => "quality-operation:opaque-cancel",
                })
                .unwrap(),
                action,
                occurred_at_us: id,
            },
        )
    }
    fn window() -> OperationWindow {
        OperationWindow {
            start_us: 1,
            end_us: WINDOW_US + 1,
        }
    }
    #[test]
    fn replay_is_one_command_and_overflow_remains_partial() {
        let h = project(
            vec![
                event(1, QualityOperation::Enqueue),
                event(2, QualityOperation::Enqueue),
                event(3, QualityOperation::Cancel),
            ],
            window(),
            100,
        );
        assert_eq!(h.status, OperationHistoryStatus::Available);
        assert_eq!(h.events.len(), 2);
        assert_eq!(h.events[0].occurred_at_us, 1);
        let h = project(
            (1..=21)
                .map(|n| event(n, QualityOperation::Enqueue))
                .collect(),
            window(),
            100,
        );
        assert_eq!(h.status, OperationHistoryStatus::Partial);
        assert_eq!(h.events.len(), 1);
    }
    #[test]
    fn audited_periodic_enqueue_is_available_within_the_read_limit() {
        // 手动与定时都只投影精确审计，周期标记不是覆盖证明或降级理由。
        let h = project(vec![event(1, QualityOperation::Enqueue)], window(), 100);
        assert_eq!(h.status, OperationHistoryStatus::Available);
        assert_eq!(h.events.len(), 1);
        assert_eq!(h.checked_rows.len(), 1);
        for count in [20, 21] {
            let h = project(
                (1..=count)
                    .map(|n| event(n, QualityOperation::Enqueue))
                    .collect(),
                window(),
                100,
            );
            assert_eq!(
                h.status,
                if count == 20 {
                    OperationHistoryStatus::Available
                } else {
                    OperationHistoryStatus::Partial
                }
            );
            assert_eq!(h.events.len(), 1);
            assert_eq!(h.checked_rows.len(), count as usize);
        }
    }
    #[test]
    fn missing_periodic_and_partial_never_infer_creation() {
        // 无审计的旧定时作业、旧窗口都不会向投影补造 enqueue。
        assert_eq!(
            project(vec![], window(), 100).status,
            OperationHistoryStatus::NoMatchingEvents
        );
        assert_eq!(
            project(vec![event(1, QualityOperation::Cancel)], window(), 100).status,
            OperationHistoryStatus::Partial
        );
        assert_eq!(OperationHistory::unavailable().window, None);
        let json = serde_json::to_value(project(
            vec![event(1, QualityOperation::Enqueue)],
            window(),
            100,
        ))
        .unwrap();
        assert!(json.get("checked_rows").is_none());
        assert!(json.get("valid_until_us").is_none());
        assert_eq!(json["events"][0].as_object().unwrap().len(), 3);
    }
}
