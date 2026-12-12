//! 可选本地观察，来源许可独立于账单。任何未知/范围不符均不影响财务已知小计。
use api_manger_access::authorization::RequestIdentity;
use api_manger_finance::{
    Evidence, Side,
    home::{Error as FinanceError, Registration, TRAFFIC_SOURCE_PREFIX, TrafficObservation},
};
use api_manger_traffic::{Id, Window, newapi::ObservationReason};
use api_manger_traffic_store::{
    Error, HistoryRegistration, ObservationView, State, read_exact_window_on,
};
use sqlx::{PgConnection, Row};

pub(super) async fn load_optional(
    conn: &mut PgConnection,
    identity: &RequestIdentity,
    target: &str,
    finance: &Registration,
    now: i64,
) -> Result<Option<TrafficObservation>, FinanceError> {
    // 可选观察的语句/锁超时不能污染既有财务读取事务；无业务写入或会话刷新。
    sqlx::query("SAVEPOINT finance_observation_read")
        .execute(&mut *conn)
        .await?;
    let result = load(conn, identity, target, finance, now).await;
    match result {
        Ok(value) => {
            sqlx::query("RELEASE SAVEPOINT finance_observation_read")
                .execute(conn)
                .await?;
            Ok(value)
        }
        Err(_) => {
            sqlx::query("ROLLBACK TO SAVEPOINT finance_observation_read")
                .execute(&mut *conn)
                .await?;
            sqlx::query("RELEASE SAVEPOINT finance_observation_read")
                .execute(conn)
                .await?;
            Ok(None)
        }
    }
}
async fn load(
    conn: &mut PgConnection,
    identity: &RequestIdentity,
    target: &str,
    finance: &Registration,
    now: i64,
) -> Result<Option<TrafficObservation>, Error> {
    let link=sqlx::query("SELECT l.*,f.instance_id FROM finance_traffic_observation_links l JOIN finance_read_targets f ON f.target_key=l.finance_target WHERE l.finance_target=$1 AND l.enabled AND l.finance_revision=f.registration_revision FOR SHARE OF l,f")
        .bind(target).fetch_optional(&mut *conn).await?;
    let Some(link) = link else { return Ok(None) };
    if link.try_get::<i64, _>("finance_revision")? != finance.revision as i64 {
        return Ok(None);
    }
    let traffic_target =
        Id::new(link.try_get::<String, _>("traffic_target")?).map_err(|_| Error::Invalid)?;
    let service: String = link.try_get("service_id")?;
    let version: i64 = link.try_get("authority_version")?;
    let traffic = crate::traffic_history::resolve_observation_on(
        conn,
        identity,
        &traffic_target,
        link.try_get("instance_id")?,
        &service,
        version,
    )
    .await?;
    if traffic.revision != link.try_get::<i64, _>("traffic_revision")? as u64
        || !exact_basis(finance, &traffic)
    {
        return Ok(None);
    }
    let window = Window {
        start: finance
            .basis
            .scope
            .window
            .start
            .try_into()
            .map_err(|_| Error::Invalid)?,
        end: finance
            .basis
            .scope
            .window
            .end
            .try_into()
            .map_err(|_| Error::Invalid)?,
    };
    let views = read_exact_window_on(
        conn,
        &traffic_target,
        &traffic,
        window,
        now.try_into().map_err(|_| Error::Invalid)?,
    )
    .await?;
    // 查询等锁后再核验许可期限；服务行共享锁防止版本/启停变化，时间仍会流逝。
    if !crate::traffic_history::observation_authority_current(conn, &service, version).await? {
        return Ok(None);
    }
    Ok(project(finance, &traffic_target, views, now))
}
fn exact_basis(finance: &Registration, traffic: &HistoryRegistration) -> bool {
    let scope = &finance.basis.scope;
    let key = &traffic.proof.key;
    scope.instance_id == key.instance.as_str()
        && scope.channel_id == key.channel_id.to_string()
        && scope.group_id == key.group_code.as_str()
        && scope.model == key.requested_model.as_str()
        && finance.basis.upstream_model == key.upstream_model.as_str()
        && scope.binding_generation == key.binding_generation
}
fn project(
    finance: &Registration,
    _target: &Id,
    mut views: Vec<ObservationView>,
    now: i64,
) -> Option<TrafficObservation> {
    // 重复/矛盾行没有可解释的单条观察；绝不通过最近值、最大值或相加消除不确定性。
    if views.len() != 1 {
        return None;
    }
    let item = views.pop()?;
    let metrics = item.sample.metrics?;
    let received_at = i64::try_from(item.received_at).ok()?;
    let source = format!("{TRAFFIC_SOURCE_PREFIX}{}", item.source);
    if finance.namespaces.iter().any(|n| n.source == source)
        || item.window.start != finance.basis.scope.window.start as u64
        || item.window.end != finance.basis.scope.window.end as u64
        || metrics.start_timestamp != item.window.start
        || metrics.end_timestamp != item.window.end
        || item.generation != finance.basis.scope.binding_generation
    {
        return None;
    }
    if received_at > now
        || item.sample.metadata.generated_at > now as u64
        || metrics.upstream_429_count > metrics.upstream_status_sample_count
        || metrics.upstream_status_sample_count > metrics.upstream_call_count
        || metrics.failure_count > metrics.channel_attempt_count
    {
        return None;
    }
    let uncertain = item.sample.reasons.iter().any(|r| {
        matches!(
            r,
            ObservationReason::UnknownSource
                | ObservationReason::LegacyBackfill
                | ObservationReason::Partial
                | ObservationReason::DataLoss
                | ObservationReason::UnknownTimestamp
                | ObservationReason::ReportedRateMismatch
                | ObservationReason::CoverageInsufficient
                | ObservationReason::WatermarkLag
                | ObservationReason::PendingFlush
                | ObservationReason::FlushFailure
        )
    });
    Some(TrafficObservation {
        basis: finance.basis.clone(),
        evidence: Evidence {
            side: Side::Downstream,
            source,
            instance_id: finance.basis.scope.instance_id.clone(),
            binding_generation: item.generation,
            record_id: format!("observation-{}", item.id),
        },
        received_at,
        window: finance.basis.scope.window.clone(),
        upstream_calls: metrics.upstream_call_count,
        upstream_status_samples: metrics.upstream_status_sample_count,
        upstream_429: metrics.upstream_429_count,
        failed_attempts: metrics.failure_count,
        channel_attempts: metrics.channel_attempt_count,
        conflicting: item.conflicting || uncertain,
        stale: item.late || matches!(item.state, State::Stale | State::Expired),
        // 目录试测与线上模型没有正式关联；此路径永远不推断试测通过。
        trial_passed: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_manger_finance::{Provenance, Scope, Unit, home::Basis};
    use api_manger_traffic::{BindingProof, ModelKey};
    use api_manger_traffic_store::{Sample, Suitability};
    fn fixtures() -> (Registration, HistoryRegistration) {
        let finance = Registration {
            basis: Basis {
                scope: Scope {
                    instance_id: "ledger".into(),
                    channel_id: "7".into(),
                    group_id: "group".into(),
                    model: "request".into(),
                    purpose: "chat".into(),
                    binding_generation: 1,
                    unit: Unit::MillionTokens,
                    window: api_manger_finance::Window {
                        start: 900,
                        end: 1200,
                    },
                },
                upstream_model: "upstream".into(),
                currency: "CNY".into(),
            },
            revision: 1,
            namespaces: Default::default(),
            provenance: Provenance::Observed,
            max_age_seconds: 600,
            billing_rules: vec![],
            exchange_rates: vec![],
            low_margin: Default::default(),
            cache_deviation: Default::default(),
            minimum_samples: 3,
        };
        let traffic = HistoryRegistration {
            proof: BindingProof {
                key: ModelKey {
                    instance: Id::new("ledger").unwrap(),
                    channel_id: 7,
                    group_code: Id::new("group").unwrap(),
                    requested_model: Id::new("request").unwrap(),
                    upstream_model: Id::new("upstream").unwrap(),
                    binding_generation: 1,
                },
                source: Id::new("observation").unwrap(),
                permitted: true,
                expires_at: 9999,
            },
            revision: 1,
            bucket_level: "5m".into(),
            bucket_seconds: 300,
            max_age_seconds: 600,
        };
        (finance, traffic)
    }
    fn view() -> ObservationView {
        let body: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../crates/traffic/tests/fixtures/newapi-16e54faa-stability.json"
        ))
        .unwrap();
        ObservationView {
            id: 1,
            window: Window {
                start: 900,
                end: 1200,
            },
            generation: 1,
            source: "fixture".into(),
            source_commit: api_manger_traffic::newapi::SOURCE_COMMIT,
            requested_source: "live/relay",
            complete: false,
            suitability: Suitability::AggregateOnly,
            conflicting: false,
            late: false,
            state: State::Observed,
            received_at: 1210,
            sample: Sample {
                metrics: Some(
                    serde_json::from_value(body["data"]["items"][0]["windows"][0].clone()).unwrap(),
                ),
                metadata: serde_json::from_value(body["data"]["meta"].clone()).unwrap(),
                reasons: vec![],
            },
        }
    }
    #[test]
    fn exact_binding_rejects_same_names_and_numeric_aliases() {
        let (finance, traffic) = fixtures();
        assert!(exact_basis(&finance, &traffic));
        for case in 0..7 {
            let mut wrong = finance.clone();
            match case {
                0 => wrong.basis.scope.channel_id = "07".into(),
                1 => wrong.basis.scope.instance_id = "other".into(),
                2 => wrong.basis.scope.group_id = "Group".into(),
                3 => wrong.basis.scope.model = "Request".into(),
                4 => wrong.basis.upstream_model = "UPSTREAM".into(),
                5 => wrong.basis.scope.binding_generation = 2,
                _ => wrong.basis.scope.channel_id = "channel-7".into(),
            };
            assert!(!exact_basis(&wrong, &traffic));
        }
    }
    #[test]
    fn ambiguous_unknown_late_and_stale_samples_never_become_current_success() {
        let (finance, _) = fixtures();
        let id = Id::new("target").unwrap();
        assert!(project(&finance, &id, vec![], 1210).is_none());
        assert!(project(&finance, &id, vec![view(), view()], 1210).is_none());
        let mut missing = view();
        missing.sample.metrics = None;
        assert!(project(&finance, &id, vec![missing], 1210).is_none());
        let mut late = view();
        late.late = true;
        let late = project(&finance, &id, vec![late], 1210).unwrap();
        assert!(late.stale);
        assert!(!late.trial_passed);
        let mut stale = view();
        stale.state = State::Stale;
        assert!(project(&finance, &id, vec![stale], 1210).unwrap().stale);
        let mut unknown = view();
        unknown
            .sample
            .reasons
            .push(ObservationReason::UnknownSource);
        assert!(
            project(&finance, &id, vec![unknown], 1210)
                .unwrap()
                .conflicting
        );
        let observation = project(&finance, &id, vec![view()], 1210).unwrap();
        assert!(
            observation
                .evidence
                .source
                .starts_with(TRAFFIC_SOURCE_PREFIX)
        );
        assert!(!observation.trial_passed);
    }
}
