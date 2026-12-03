#![cfg(feature = "postgres-integration")]

use api_manger_traffic::{
    BindingProof, Id, ModelKey, Window,
    newapi::{ReadResponse, StabilityRequest},
};
use api_manger_traffic_store::*;
use sqlx::{PgConnection, PgPool, Row};
use std::{
    io::Cursor,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

const FIXTURE: &str = include_str!("../../traffic/tests/fixtures/newapi-16e54faa-stability.json");
struct Subject(&'static str);
#[derive(Clone)]
struct Ports {
    pool: PgPool,
    now: Arc<AtomicU64>,
    body: Arc<Mutex<serde_json::Value>>,
    change_during_fetch: Arc<AtomicBool>,
    fetches: Arc<AtomicU64>,
    pause_after_fetch: Arc<AtomicBool>,
    gate_next_resolve: Arc<AtomicBool>,
    gate_arrived: Arc<tokio::sync::Notify>,
    gate_release: Arc<tokio::sync::Notify>,
}
impl Ports {
    async fn new(pool: PgPool) -> Self {
        sqlx::raw_sql("CREATE TABLE fixture_registration(target text PRIMARY KEY, instance text NOT NULL, generation bigint NOT NULL, revision bigint NOT NULL, permitted boolean NOT NULL, start_at bigint NOT NULL, end_at bigint NOT NULL, source text NOT NULL DEFAULT 'fixture-source'); INSERT INTO fixture_registration (target,instance,generation,revision,permitted,start_at,end_at) VALUES ('line-a','instance-a',1,1,true,900,1200),('line-b','instance-b',1,1,true,900,1200)").execute(&pool).await.unwrap();
        Self {
            pool,
            now: Arc::new(AtomicU64::new(1210)),
            body: Arc::new(Mutex::new(serde_json::from_str(FIXTURE).unwrap())),
            change_during_fetch: Arc::new(AtomicBool::new(false)),
            fetches: Arc::new(AtomicU64::new(0)),
            pause_after_fetch: Arc::new(AtomicBool::new(false)),
            gate_next_resolve: Arc::new(AtomicBool::new(false)),
            gate_arrived: Arc::new(tokio::sync::Notify::new()),
            gate_release: Arc::new(tokio::sync::Notify::new()),
        }
    }
    async fn window(&self, start: u64, end: u64) {
        sqlx::query("UPDATE fixture_registration SET start_at=$1,end_at=$2 WHERE target='line-a'")
            .bind(start as i64)
            .bind(end as i64)
            .execute(&self.pool)
            .await
            .unwrap();
        let mut body = self.body.lock().unwrap();
        let m = &mut body["data"]["items"][0]["windows"][0];
        m["start_timestamp"] = start.into();
        m["end_timestamp"] = end.into();
        m["window_seconds"] = (end - start).into();
        body["data"]["meta"]["generated_at"] = self.now.load(Ordering::SeqCst).into();
    }
}
impl TrustedPorts for Ports {
    type Subject = Subject;
    type Body = Cursor<Vec<u8>>;
    fn now(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    async fn resolve(
        &self,
        tx: &mut PgConnection,
        subject: &Subject,
        target: &Id,
    ) -> Result<Registration, Error> {
        // 合成服务端登记：权限和实例由会话匹配，锁在调用方事务中保持到提交。
        let row = sqlx::query("SELECT * FROM fixture_registration WHERE target=$1 FOR UPDATE")
            .bind(target.as_str())
            .fetch_optional(tx)
            .await?
            .ok_or(Error::Unauthorized)?;
        if self.gate_next_resolve.swap(false, Ordering::SeqCst) {
            self.gate_arrived.notify_one();
            self.gate_release.notified().await;
        }
        let instance: String = row.get("instance");
        if instance != subject.0 {
            return Err(Error::Unauthorized);
        }
        Ok(Registration {
            proof: BindingProof {
                key: ModelKey {
                    instance: Id::new(instance).unwrap(),
                    channel_id: 7,
                    group_code: Id::new("Paid+组").unwrap(),
                    requested_model: Id::new("Model,A").unwrap(),
                    upstream_model: Id::new("Up/Model?B").unwrap(),
                    binding_generation: row.get::<i64, _>("generation") as u64,
                },
                source: Id::new(row.get::<String, _>("source")).unwrap(),
                permitted: row.get("permitted"),
                expires_at: self.now() + 10000,
            },
            revision: row.get::<i64, _>("revision") as u64,
            window: Window {
                start: row.get::<i64, _>("start_at") as u64,
                end: row.get::<i64, _>("end_at") as u64,
            },
            bucket_level: "5m".into(),
            bucket_seconds: 300,
            max_age_seconds: 60,
        })
    }
    async fn fetch(
        &self,
        _: &Registration,
        request: &StabilityRequest,
    ) -> Result<ReadResponse<Self::Body>, Error> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        assert_eq!(request.method(), "GET");
        assert!(request.relative_target().contains("traffic_source=relay"));
        if self.change_during_fetch.swap(false, Ordering::SeqCst) {
            sqlx::query("UPDATE fixture_registration SET generation=generation+1, revision=revision+1 WHERE target='line-a'").execute(&self.pool).await?;
        }
        if self.pause_after_fetch.swap(false, Ordering::SeqCst) {
            self.gate_next_resolve.store(true, Ordering::SeqCst);
        }
        Ok(ReadResponse {
            status: 200,
            decoded_length: None,
            body: Cursor::new(serde_json::to_vec(&*self.body.lock().unwrap()).unwrap()),
        })
    }
}
fn target() -> Id {
    Id::new("line-a").unwrap()
}
fn query(limit: u16) -> PageQuery {
    PageQuery {
        limit,
        cursor: None,
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn round_trip_replay_conflict_late_generation_and_isolation(pool: PgPool) {
    let ports = Ports::new(pool.clone()).await;
    let store = ObservationStore::new(pool.clone(), Some(ports.clone()));
    let subject = Subject("instance-a");
    assert_eq!(
        store
            .page(&subject, &target(), query(10))
            .await
            .unwrap()
            .state,
        State::NeverObserved
    );
    let first = store.collect(&subject, &target()).await.unwrap();
    assert_eq!(first.disposition, Disposition::Inserted);
    assert_eq!(
        store
            .collect(&subject, &target())
            .await
            .unwrap()
            .disposition,
        Disposition::Replay
    );
    let page = store.page(&subject, &target(), query(10)).await.unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(
        page.items[0]
            .sample
            .metrics
            .as_ref()
            .unwrap()
            .channel_attempt_count,
        20
    );
    assert_eq!(
        page.items[0]
            .sample
            .metrics
            .as_ref()
            .unwrap()
            .avg_latency_ms,
        Some(100.0)
    );
    assert!(!page.items[0].complete);
    assert_eq!(page.items[0].suitability, Suitability::AggregateOnly);
    ports.body.lock().unwrap()["data"]["items"][0]["windows"][0]["avg_latency_ms"] = 101.into();
    assert_eq!(
        store
            .collect(&subject, &target())
            .await
            .unwrap()
            .disposition,
        Disposition::WindowChanged
    );
    assert!(
        store
            .page(&subject, &target(), query(10))
            .await
            .unwrap()
            .items
            .iter()
            .all(|r| r.conflicting)
    );
    ports.now.store(1510, Ordering::SeqCst);
    ports.window(1200, 1500).await;
    assert!(!store.collect(&subject, &target()).await.unwrap().late);
    ports.window(600, 900).await;
    assert!(store.collect(&subject, &target()).await.unwrap().late);
    let page = store.page(&subject, &target(), query(1)).await.unwrap();
    assert_eq!(page.items[0].window.end, 1500);
    let next = store
        .page(
            &subject,
            &target(),
            PageQuery {
                limit: 1,
                cursor: page.next.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(next.items[0].window.end, 1200);
    assert_eq!(
        store
            .page(&Subject("instance-b"), &target(), query(10))
            .await
            .unwrap_err(),
        Error::Unauthorized
    );
    assert_eq!(
        store
            .collect(&Subject("instance-b"), &target())
            .await
            .unwrap_err(),
        Error::Unauthorized
    );
    assert_eq!(
        store
            .page(
                &Subject("instance-b"),
                &Id::new("line-b").unwrap(),
                PageQuery {
                    limit: 1,
                    cursor: page.next
                }
            )
            .await
            .unwrap_err(),
        Error::InvalidCursor
    );
    ports.change_during_fetch.store(true, Ordering::SeqCst);
    assert_eq!(
        store.collect(&subject, &target()).await.unwrap_err(),
        Error::Changed
    );
    assert_eq!(
        store
            .page(&subject, &target(), query(10))
            .await
            .unwrap()
            .state,
        State::NeverObserved
    );
    ports.window(1200, 1500).await;
    store.collect(&subject, &target()).await.unwrap();
    sqlx::query("UPDATE fixture_registration SET revision=1,generation=1 WHERE target='line-a'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store.collect(&subject, &target()).await.unwrap_err(),
        Error::Changed
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn absent_expired_bounded_variants_pages_retention_and_disabled(pool: PgPool) {
    let ports = Ports::new(pool.clone()).await;
    let subject = Subject("instance-a");
    let disabled = ObservationStore::<Ports>::new(pool.clone(), None);
    assert_eq!(
        disabled.collect(&subject, &target()).await.unwrap_err(),
        Error::Disabled
    );
    let store = ObservationStore::new(pool.clone(), Some(ports.clone()));
    for latency in 100..104 {
        ports.body.lock().unwrap()["data"]["items"][0]["windows"][0]["avg_latency_ms"] =
            latency.into();
        store.collect(&subject, &target()).await.unwrap();
    }
    ports.body.lock().unwrap()["data"]["items"][0]["windows"][0]["avg_latency_ms"] = 104.into();
    assert_eq!(
        store
            .collect(&subject, &target())
            .await
            .unwrap()
            .disposition,
        Disposition::WindowCapacity
    );
    assert_eq!(
        store
            .page(&subject, &target(), query(100))
            .await
            .unwrap()
            .items
            .len(),
        4
    );
    for limit in [0, 101, u16::MAX] {
        assert_eq!(
            store
                .page(&subject, &target(), query(limit))
                .await
                .unwrap_err(),
            Error::Invalid
        );
    }
    ports.now.store(1300, Ordering::SeqCst);
    ports.body.lock().unwrap()["data"]["items"][0]["windows"][0]["avg_latency_ms"] = 103.into();
    assert_eq!(
        store
            .collect(&subject, &target())
            .await
            .unwrap()
            .disposition,
        Disposition::Replay
    );
    assert_eq!(
        store
            .page(&subject, &target(), query(1))
            .await
            .unwrap()
            .state,
        State::Stale
    );
    ports.now.store(1510, Ordering::SeqCst);
    ports.window(1200, 1500).await;
    ports.body.lock().unwrap()["data"]["items"] = serde_json::json!([]);
    ports.body.lock().unwrap()["data"]["total"] = 0.into();
    store.collect(&subject, &target()).await.unwrap();
    assert_eq!(
        store
            .page(&subject, &target(), query(1))
            .await
            .unwrap()
            .state,
        State::NoMatchingRow
    );
    assert!(
        store
            .page(&subject, &target(), query(1))
            .await
            .unwrap()
            .items[0]
            .sample
            .metrics
            .is_none()
    );
    let fetches = ports.fetches.load(Ordering::SeqCst);
    ports
        .now
        .store(1500 + RETENTION_SECONDS + 1, Ordering::SeqCst);
    assert_eq!(
        store
            .page(&subject, &target(), query(1))
            .await
            .unwrap()
            .state,
        State::Expired
    );
    assert_eq!(store.prune(&subject, &target()).await.unwrap(), 5);
    assert_eq!(
        store
            .page(&subject, &target(), query(1))
            .await
            .unwrap()
            .state,
        State::Expired
    );
    assert_eq!(ports.fetches.load(Ordering::SeqCst), fetches);
    sqlx::query("UPDATE fixture_registration SET permitted=false WHERE target='line-a'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store.page(&subject, &target(), query(1)).await.unwrap_err(),
        Error::Unauthorized
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn retention_cap_and_pagination_snapshot_do_not_resurrect_evicted_windows(pool: PgPool) {
    let ports = Ports::new(pool.clone()).await;
    let store = ObservationStore::new(pool.clone(), Some(ports.clone()));
    let subject = Subject("instance-a");
    store.collect(&subject, &target()).await.unwrap();
    let first = store.page(&subject, &target(), query(1)).await.unwrap();
    assert_eq!(first.items.len(), 1);
    // 独立合成桶补齐容量边界，然后真实调用 collect 验证截断和拒绝复活。
    sqlx::query("INSERT INTO traffic_observation_samples(instance_id,target_id,scope_hash,generation,window_start,window_end,received_at,sample_hash,sample,late) SELECT instance_id,target_id,scope_hash,generation,1200+n*300,1500+n*300,160000,repeat('b',64),sample,false FROM traffic_observation_samples CROSS JOIN generate_series(0,510) n WHERE id=$1")
        .bind(first.items[0].id).execute(&pool).await.unwrap();
    sqlx::query("UPDATE traffic_observation_fences SET latest_end=154500 WHERE target_id='line-a'")
        .execute(&pool)
        .await
        .unwrap();
    ports.now.store(155110, Ordering::SeqCst);
    ports.window(154800, 155100).await;
    store.collect(&subject, &target()).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM traffic_observation_samples")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 512);
    ports.window(900, 1200).await;
    assert_eq!(
        store.collect(&subject, &target()).await.unwrap_err(),
        Error::HistoryEvicted
    );
    let page = store.page(&subject, &target(), query(100)).await.unwrap();
    assert_eq!(page.items[0].window.end, 155100);
    let cursor = page.next.unwrap();
    ports.now.store(155410, Ordering::SeqCst);
    ports.window(155100, 155400).await;
    store.collect(&subject, &target()).await.unwrap();
    let next = store
        .page(
            &subject,
            &target(),
            PageQuery {
                limit: 100,
                cursor: Some(cursor),
            },
        )
        .await
        .unwrap();
    assert!(next.items.iter().all(|r| r.window.end < 155100));
    ports
        .now
        .store(155400 + RETENTION_SECONDS + 1, Ordering::SeqCst);
    assert_eq!(store.prune(&subject, &target()).await.unwrap(), 64);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM traffic_observation_samples")
            .fetch_one(&pool)
            .await
            .unwrap(),
        448
    );
    assert!(
        store
            .page(&subject, &target(), query(100))
            .await
            .unwrap()
            .items
            .is_empty()
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn protocol_errors_zero_samples_and_changed_identity_are_explicit(pool: PgPool) {
    let ports = Ports::new(pool.clone()).await;
    let store = ObservationStore::new(pool.clone(), Some(ports.clone()));
    let subject = Subject("instance-a");
    ports.body.lock().unwrap()["data"]["items"][0]["channel_id"] = 8.into();
    assert!(matches!(
        store.collect(&subject, &target()).await,
        Err(Error::Protocol(_))
    ));
    assert_eq!(
        store
            .page(&subject, &target(), query(1))
            .await
            .unwrap()
            .state,
        State::NeverObserved
    );
    *ports.body.lock().unwrap() = serde_json::from_str(FIXTURE).unwrap();
    {
        let mut body = ports.body.lock().unwrap();
        let metrics = body["data"]["items"][0]["windows"][0]
            .as_object_mut()
            .unwrap();
        metrics.insert("sample_sufficient".into(), false.into());
        for (key, value) in metrics {
            if value.is_number()
                && ![
                    "window_seconds",
                    "start_timestamp",
                    "end_timestamp",
                    "minimum_sample_count",
                ]
                .contains(&key.as_str())
            {
                *value = 0.into();
            }
        }
    }
    store.collect(&subject, &target()).await.unwrap();
    let page = store.page(&subject, &target(), query(1)).await.unwrap();
    assert_eq!(page.state, State::NoSamples);
    assert_eq!(
        page.items[0]
            .sample
            .metrics
            .as_ref()
            .unwrap()
            .channel_attempt_count,
        0
    );
    assert!(
        serde_json::from_value::<PageQuery>(
            serde_json::json!({"limit":10,"cursor":null,"permitted":true,"instance":"instance-a"})
        )
        .is_err()
    );
    sqlx::query("UPDATE fixture_registration SET source='other-source' WHERE target='line-a'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store.collect(&subject, &target()).await.unwrap_err(),
        Error::Changed
    );
    sqlx::query("UPDATE fixture_registration SET revision=2 WHERE target='line-a'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store
            .page(&subject, &target(), query(1))
            .await
            .unwrap()
            .state,
        State::NeverObserved
    );
    store.collect(&subject, &target()).await.unwrap();
    assert_eq!(
        store
            .page(&subject, &target(), query(1))
            .await
            .unwrap()
            .items[0]
            .source,
        "other-source"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn authoritative_version_lock_covers_the_actual_ledger_commit(pool: PgPool) {
    let ports = Ports::new(pool.clone()).await;
    ports.pause_after_fetch.store(true, Ordering::SeqCst);
    let store = ObservationStore::new(pool.clone(), Some(ports.clone()));
    let collect =
        tokio::spawn(async move { store.collect(&Subject("instance-a"), &target()).await });
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        ports.gate_arrived.notified(),
    )
    .await
    .unwrap();
    let mut competing = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL lock_timeout='100ms'")
        .execute(&mut *competing)
        .await
        .unwrap();
    let error=sqlx::query("UPDATE fixture_registration SET revision=revision+1,generation=generation+1 WHERE target='line-a'").execute(&mut *competing).await.unwrap_err();
    assert_eq!(
        error.as_database_error().unwrap().code().as_deref(),
        Some("55P03")
    );
    competing.rollback().await.unwrap();
    ports.gate_release.notify_one();
    assert_eq!(
        collect.await.unwrap().unwrap().disposition,
        Disposition::Inserted
    );
    sqlx::query("UPDATE fixture_registration SET revision=revision+1,generation=generation+1 WHERE target='line-a'").execute(&pool).await.unwrap();
    let store = ObservationStore::new(pool, Some(ports));
    assert_eq!(
        store
            .page(&Subject("instance-a"), &target(), query(1))
            .await
            .unwrap()
            .state,
        State::NeverObserved
    );
}

#[sqlx::test(migrations = false)]
async fn independent_migration_and_existing_database_upgrade_repeat(pool: PgPool) {
    use std::borrow::Cow;
    let all = sqlx::migrate!("../../migrations");
    let versions: std::collections::BTreeSet<_> =
        all.iter().map(|migration| migration.version).collect();
    assert_eq!(versions.len(), all.iter().count());
    let mut independent = sqlx::migrate!("../../migrations");
    independent.migrations = Cow::Owned(
        independent
            .iter()
            .filter(|migration| migration.version == 202612070118)
            .cloned()
            .collect(),
    );
    independent.run(&pool).await.unwrap();
    independent.run(&pool).await.unwrap();
    let columns:i64=sqlx::query_scalar("SELECT count(*) FROM information_schema.tables WHERE table_schema='public' AND table_name LIKE 'traffic_observation_%'").fetch_one(&pool).await.unwrap();
    assert_eq!(columns, 2);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM _sqlx_migrations WHERE version=202612070118 AND success"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
}

#[sqlx::test(migrations = false)]
async fn old_m1_schema_upgrades_without_duplicate_migration_or_data_loss(pool: PgPool) {
    use std::borrow::Cow;
    let mut old = sqlx::migrate!("../../migrations");
    old.migrations = Cow::Owned(
        old.iter()
            .filter(|migration| migration.version < 202612070118)
            .cloned()
            .collect(),
    );
    old.run(&pool).await.unwrap();
    sqlx::query("INSERT INTO catalog_sites(id,name,entry_url,collected,authorization_state) VALUES ('fixture-old','原目录','https://example.test',true,'authorized')").execute(&pool).await.unwrap();
    let all = sqlx::migrate!("../../migrations");
    all.run(&pool).await.unwrap();
    all.run(&pool).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM catalog_sites WHERE id='fixture-old'")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM traffic_observation_samples")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn readonly_history_never_creates_a_fence_or_repairs_changed_scope(pool: PgPool) {
    let ports = Ports::new(pool.clone()).await;
    let subject = Subject("instance-a");
    let store = ObservationStore::new(pool.clone(), Some(ports.clone()));
    let mut tx = pool.begin().await.unwrap();
    let registration = ports.resolve(&mut tx, &subject, &target()).await.unwrap();
    let scope = HistoryRegistration::from(&registration);
    let empty = read_history_on(&mut tx, &target(), &scope, query(1), 1210)
        .await
        .unwrap();
    assert_eq!(empty.state, State::NeverObserved);
    assert!(empty.items.is_empty());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM traffic_observation_fences")
            .fetch_one(&mut *tx)
            .await
            .unwrap(),
        0
    );
    tx.commit().await.unwrap();
    store.collect(&subject, &target()).await.unwrap();
    let before: serde_json::Value =
        sqlx::query_scalar("SELECT to_jsonb(f) FROM traffic_observation_fences f")
            .fetch_one(&pool)
            .await
            .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let page = read_history_on(&mut tx, &target(), &scope, query(1), 1210)
        .await
        .unwrap();
    assert_eq!(
        page.items[0]
            .sample
            .metrics
            .as_ref()
            .unwrap()
            .channel_attempt_count,
        20
    );
    let mut changed = scope.clone();
    changed.revision += 1;
    assert_eq!(
        read_history_on(&mut tx, &target(), &changed, query(1), 1210)
            .await
            .unwrap_err(),
        Error::Changed
    );
    changed = scope.clone();
    changed.proof.key.binding_generation += 1;
    assert_eq!(
        read_history_on(&mut tx, &target(), &changed, query(1), 1210)
            .await
            .unwrap_err(),
        Error::Changed
    );
    tx.commit().await.unwrap();
    let after: serde_json::Value =
        sqlx::query_scalar("SELECT to_jsonb(f) FROM traffic_observation_fences f")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(before, after);
    assert_eq!(ports.fetches.load(Ordering::SeqCst), 1);
}
