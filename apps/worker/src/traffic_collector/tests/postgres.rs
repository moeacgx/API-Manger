//! 仅在显式 postgres-integration 且 CI=true 时连接一次性 CI 库。
//! 本模块使用正式迁移和真实 Attempt SQL；传输和时钟全部是合成夹具。
use super::*;
use api_manger_traffic_store::{
    Disposition, HistoryRegistration, PageQuery, State, Suitability, read_history_on,
};
use sqlx::postgres::PgPoolOptions;
use tokio::sync::Notify;

#[derive(Clone, Default)]
struct Gate {
    entered: Arc<Notify>,
    release: Arc<Notify>,
}
struct PausedMemory {
    inner: Memory,
    gate: Gate,
}
impl Transport for PausedMemory {
    async fn get(
        &self,
        policy: &Policy,
        request: &StabilityRequest,
    ) -> Result<ReadResponse<Cursor<Vec<u8>>>, Error> {
        self.gate.entered.notify_one();
        tokio::time::timeout(Duration::from_secs(3), self.gate.release.notified())
            .await
            .map_err(|_| Error::Protocol(ReadError::Timeout))?;
        self.inner.get(policy, request).await
    }
}
fn configured(instance: i64, target: &str) -> InstalledCollector {
    let mut permission = grant(instance, 1);
    permission.target = id(target);
    InstalledCollector::install(
        ServiceSubject::new(id("collector-service")),
        permission,
        "https://fixture.invalid",
        credential(),
    )
    .unwrap()
}
async fn seed_target(pool: &PgPool, instance: i64, target: &str) {
    sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
        .bind(target)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO traffic_history_targets(target_key,instance_id,ledger_instance_id,channel_id,group_code,requested_model,upstream_model,binding_generation,source_ref,registration_revision,bucket_level,bucket_seconds,max_age_seconds,enabled) VALUES($1,$2,$3,7,'Paid+组','Model,A','Up/Model?B',1,'fixed-source',1,'5m',300,600,true)")
        .bind(target).bind(instance).bind(format!("ledger-{instance}")).execute(pool).await.unwrap();
}
async fn sample_count(pool: &PgPool, target: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM traffic_observation_samples WHERE target_id=$1")
        .bind(target)
        .fetch_one(pool)
        .await
        .unwrap()
}
async fn assert_no_fence(pool: &PgPool, target: &str) {
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM traffic_observation_fences WHERE target_id=$1"
        )
        .bind(target)
        .fetch_one(pool)
        .await
        .unwrap(),
        0
    );
}
async fn reject_before_transport(
    pool: &PgPool,
    config: InstalledCollector,
    target: &str,
    want: Error,
) {
    let memory = Memory::fixture();
    let calls = memory.calls.clone();
    let attempt = Attempt::start(&config, memory, TestClock::at(1210))
        .await
        .unwrap();
    let result = ObservationStore::new(pool.clone(), Some(attempt))
        .collect(&(), &id(target))
        .await;
    assert_eq!(result.err(), Some(want));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(sample_count(pool, target).await, 0);
    assert_no_fence(pool, target).await;
}
async fn contracts(pool: PgPool, expected_schema: String) {
    let current_schema: String = sqlx::query_scalar("SELECT current_schema()")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(current_schema, expected_schema);
    // 真正迁移整个仓库，不复制表定义；重复运行验证与现有 schema 契约兼容。
    sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
    sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
    let a: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('相同合成实例名') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let b: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('相同合成实例名') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_ne!(a, b);
    let labels: Vec<String> = sqlx::query_scalar(
        "SELECT display_name FROM access_instances WHERE id=ANY($1) ORDER BY id",
    )
    .bind(vec![a, b])
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(labels, vec!["相同合成实例名", "相同合成实例名"]);
    for (instance, target) in [
        (a, "target-a"),
        (b, "target-b"),
        (a, "mismatch"),
        (a, "disabled"),
        (a, "instance-disabled"),
        (a, "cross-bucket"),
        (a, "grant-revoked"),
        (a, "registration-disabled"),
        (a, "registration-rebound"),
    ] {
        seed_target(&pool, instance, target).await;
    }
    // 同名实例不能借另一个实例的稳定键；无映射、禁用实例或登记均在传输前拒绝。
    reject_before_transport(
        &pool,
        configured(b, "mismatch"),
        "mismatch",
        Error::Unauthorized,
    )
    .await;
    reject_before_transport(
        &pool,
        configured(a, "unknown"),
        "unknown",
        Error::Unauthorized,
    )
    .await;
    sqlx::query("UPDATE traffic_history_targets SET enabled=false,registration_revision=2 WHERE target_key='disabled'").execute(&pool).await.unwrap();
    reject_before_transport(
        &pool,
        configured(a, "disabled"),
        "disabled",
        Error::Unauthorized,
    )
    .await;
    sqlx::query("UPDATE access_instances SET enabled=false WHERE id=$1")
        .bind(a)
        .execute(&pool)
        .await
        .unwrap();
    reject_before_transport(
        &pool,
        configured(a, "instance-disabled"),
        "instance-disabled",
        Error::Unauthorized,
    )
    .await;
    sqlx::query("UPDATE access_instances SET enabled=true WHERE id=$1")
        .bind(a)
        .execute(&pool)
        .await
        .unwrap();
    // 每个安装预期维度分别与真正SQL读出的当前登记比较。
    for field in 0..10 {
        let mut permission = grant(a, 1);
        permission.target = id("mismatch");
        match field {
            0 => permission.expected.proof.key.instance = id("other-ledger"),
            1 => permission.expected.proof.key.channel_id = 8,
            2 => permission.expected.proof.key.group_code = id("other-group"),
            3 => permission.expected.proof.key.requested_model = id("other-request"),
            4 => permission.expected.proof.key.upstream_model = id("other-upstream"),
            5 => permission.expected.proof.key.binding_generation = 2,
            6 => permission.expected.proof.source = id("other-source"),
            7 => permission.expected.revision = 2,
            8 => permission.expected.bucket_level = "different".into(),
            _ => permission.expected.max_age_seconds = 601,
        }
        let config = InstalledCollector::install(
            ServiceSubject::new(id("collector-service")),
            permission,
            "https://fixture.invalid",
            credential(),
        )
        .unwrap();
        reject_before_transport(&pool, config, "mismatch", Error::Changed).await;
    }
    for (instance, target) in [(a, "target-a"), (b, "target-b")] {
        let config = configured(instance, target);
        let memory = Memory::fixture();
        let calls = memory.calls.clone();
        let attempt = Attempt::start(&config, memory, TestClock::at(1210))
            .await
            .unwrap();
        let expected = HistoryRegistration::from(&attempt.expected());
        let store = ObservationStore::new(pool.clone(), Some(attempt));
        assert_eq!(
            store.collect(&(), &id(target)).await.unwrap().disposition,
            Disposition::Inserted
        );
        let before: Value = sqlx::query_scalar(
            "SELECT to_jsonb(s) FROM traffic_observation_samples s WHERE target_id=$1",
        )
        .bind(target)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            store.collect(&(), &id(target)).await.unwrap().disposition,
            Disposition::Replay
        );
        let after: Value = sqlx::query_scalar(
            "SELECT to_jsonb(s) FROM traffic_observation_samples s WHERE target_id=$1",
        )
        .bind(target)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(before, after);
        assert_eq!(sample_count(&pool, target).await, 1);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(after["instance_id"], format!("ledger-{instance}"));
        assert_eq!(after["generation"], 1);
        assert_eq!(after["window_start"], 900);
        assert_eq!(after["window_end"], 1200);
        assert_eq!(after["complete"], false);
        assert_eq!(after["suitability"], "AggregateOnly");
        let mut tx = pool.begin().await.unwrap();
        let page = read_history_on(
            &mut tx,
            &id(target),
            &expected,
            PageQuery {
                limit: 10,
                cursor: None,
            },
            1210,
        )
        .await
        .unwrap();
        assert_eq!(page.state, State::Observed);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.suitability, Suitability::AggregateOnly);
        assert!(!page.complete);
        let item = &page.items[0];
        assert!(!item.complete);
        assert_eq!(item.source, "fixed-source");
        let metrics = item.sample.metrics.as_ref().unwrap();
        assert_eq!(metrics.channel_attempt_count, 20);
        assert_eq!(metrics.attempt_success_count, 20);
        assert_eq!(metrics.upstream_429_count, 0);
        assert_eq!(metrics.avg_latency_ms, Some(100.0));
        assert!(
            item.sample
                .reasons
                .contains(&newapi::ObservationReason::NonAtomicAggregates)
        );
        tx.rollback().await.unwrap();
    }
    // 暂停网络阶段再跨桶、撤权、禁用或重绑；join内没有遗留子任务，所有等待限时。
    for action in 0..4 {
        let target = [
            "cross-bucket",
            "grant-revoked",
            "registration-disabled",
            "registration-rebound",
        ][action];
        let config = configured(a, target);
        let clock = TestClock::at(1210);
        let gate = Gate::default();
        let memory = Memory::fixture();
        let calls = memory.calls.clone();
        let attempt = Attempt::start(
            &config,
            PausedMemory {
                inner: memory,
                gate: gate.clone(),
            },
            clock.clone(),
        )
        .await
        .unwrap();
        let store = ObservationStore::new(pool.clone(), Some(attempt));
        let key = id(target);
        let collect = store.collect(&(), &key);
        let mutate = async {
            tokio::time::timeout(Duration::from_secs(3), gate.entered.notified())
                .await
                .expect("采集应到达内存传输屏障");
            // 事务一已提交既有fence记账，尚无样本；这不是观察写入。
            let fence: Value = sqlx::query_scalar(
                "SELECT to_jsonb(f) FROM traffic_observation_fences f WHERE target_id=$1",
            )
            .bind(target)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(fence["revision"], 1);
            assert_eq!(fence["generation"], 1);
            assert!(fence["latest_end"].is_null());
            assert_eq!(sample_count(&pool, target).await, 0);
            // 此处能在屏障释放前提交，证明网络阶段没有持有实例/登记事务锁。
            tokio::time::timeout(Duration::from_secs(2),async {
                match action {
                    0=>clock.0.store(1501,Ordering::SeqCst),
                    1=>config.revoke().await,
                    2=>{sqlx::query("UPDATE traffic_history_targets SET enabled=false,registration_revision=2 WHERE target_key=$1").bind(target).execute(&pool).await.unwrap();},
                    _=>{sqlx::query("UPDATE traffic_history_targets SET registration_revision=2,binding_generation=2,source_ref='rebound-source',requested_model='other-model' WHERE target_key=$1").bind(target).execute(&pool).await.unwrap();},
                }
            }).await.expect("网络阶段修改登记或撤权不能被采集事务阻塞");
            gate.release.notify_one();
            fence
        };
        let (result, before) = tokio::join!(collect, mutate);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        if action == 0 {
            assert_eq!(result.unwrap().disposition, Disposition::Inserted);
            let row=sqlx::query("SELECT window_start,window_end,received_at FROM traffic_observation_samples WHERE target_id=$1").bind(target).fetch_one(&pool).await.unwrap();
            assert_eq!(row.get::<i64, _>("window_start"), 900);
            assert_eq!(row.get::<i64, _>("window_end"), 1200);
            assert_eq!(row.get::<i64, _>("received_at"), 1501);
            assert_eq!(sample_count(&pool, target).await, 1);
        } else {
            assert_eq!(
                result.err(),
                Some(if action == 3 {
                    Error::Changed
                } else {
                    Error::Unauthorized
                })
            );
            assert_eq!(sample_count(&pool, target).await, 0);
            let after: Value = sqlx::query_scalar(
                "SELECT to_jsonb(f) FROM traffic_observation_fences f WHERE target_id=$1",
            )
            .bind(target)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(before, after, "被丢弃的响应不能推进原有fence或写样本");
        }
    }
}

#[tokio::test]
async fn real_collector_postgres_registration_replay_and_revocation_contract() {
    // --list不会执行此处；默认feature不编入本模块，仅CI显式提供一次性测试库。
    assert_eq!(
        std::env::var("CI").as_deref(),
        Ok("true"),
        "仅允许显式CI隔离数据库契约"
    );
    let root = api_manger_runtime::DatabaseConfig::from_env()
        .expect("CI必须提供一次性PostgreSQL配置")
        .pool();
    let schema = format!(
        "collector_contract_{}_{}",
        std::process::id(),
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap()
            .unsigned_abs()
    );
    assert!(
        schema
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    );
    tokio::time::timeout(
        Duration::from_secs(3),
        sqlx::query(&format!("CREATE SCHEMA {schema}")).execute(&root),
    )
    .await
    .expect("创建隔离schema超时")
    .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(2))
        .after_connect({
            let schema = schema.clone();
            move |conn, _| {
                let schema = schema.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path TO {schema}"))
                        .execute(&mut *conn)
                        .await?;
                    sqlx::query("SET statement_timeout='3s'")
                        .execute(&mut *conn)
                        .await?;
                    sqlx::query("SET lock_timeout='1s'")
                        .execute(&mut *conn)
                        .await?;
                    Ok(())
                })
            }
        })
        .connect_lazy_with(root.connect_options().as_ref().clone());
    // 失败或超时也先取消并回收测试任务，关闭专属池，再精确清理本次schema。
    let local = tokio::task::LocalSet::new();
    let outcome = local
        .run_until(async {
            let mut task = tokio::task::spawn_local(contracts(pool.clone(), schema.clone()));
            match tokio::time::timeout(Duration::from_secs(40), &mut task).await {
                Ok(result) => result.map_err(|_| "数据库契约断言失败"),
                Err(_) => {
                    task.abort();
                    let _ = task.await;
                    Err("数据库契约超过40秒")
                }
            }
        })
        .await;
    let pool_closed = tokio::time::timeout(Duration::from_secs(3), pool.close()).await;
    let cleanup = tokio::time::timeout(
        Duration::from_secs(3),
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE")).execute(&root),
    )
    .await;
    let absent = tokio::time::timeout(
        Duration::from_secs(3),
        sqlx::query_scalar::<_, bool>(
            "SELECT NOT EXISTS(SELECT 1 FROM pg_namespace WHERE nspname=$1)",
        )
        .bind(&schema)
        .fetch_one(&root),
    )
    .await;
    let root_closed = tokio::time::timeout(Duration::from_secs(3), root.close()).await;
    assert!(matches!(cleanup, Ok(Ok(_))), "本次隔离schema清理失败");
    assert!(matches!(absent, Ok(Ok(true))), "本次schema仍存在");
    assert!(
        pool_closed.is_ok() && root_closed.is_ok(),
        "关闭CI测试连接池超时"
    );
    outcome.expect("见上方真实SQL/断言失败；本次schema已清理");
}
