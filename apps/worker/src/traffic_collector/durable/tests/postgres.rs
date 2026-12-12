//! 仅编译/list，待授权CI隔离PostgreSQL执行；没有HTTP或真实凭据。
use super::*;
use api_manger_traffic_store::Disposition;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::Notify;
struct Stub {
    reads: Arc<AtomicU64>,
}
impl CredentialProvider for Stub {
    async fn read(&self, r: &CredentialRequest) -> Result<DedicatedReadCredential, Error> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        assert_eq!(r.reference(), "opaque-ref");
        assert_eq!(r.version(), 1);
        assert_eq!(r.origin(), "https://fixture.invalid");
        assert_eq!(r.service(), "service");
        DedicatedReadCredential::new("synthetic-dedicated-read".into(), 7)
    }
}
#[derive(Clone, Default)]
struct Gate {
    entered: Arc<Notify>,
    release: Arc<Notify>,
}
struct Memory {
    end: u64,
    calls: Arc<AtomicU64>,
    gate: Option<Gate>,
}
impl Transport for Memory {
    async fn get(
        &self,
        _: &Policy,
        request: &StabilityRequest,
    ) -> Result<ReadResponse<Cursor<Vec<u8>>>, Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(request.method(), "GET");
        if let Some(gate) = &self.gate {
            gate.entered.notify_one();
            tokio::time::timeout(Duration::from_secs(3), gate.release.notified())
                .await
                .map_err(|_| Error::Unavailable)?;
        }
        let mut v: Value = serde_json::from_str(include_str!(
            "../../../../../../crates/traffic/tests/fixtures/newapi-16e54faa-stability.json"
        ))
        .unwrap();
        v["data"]["items"][0]["windows"][0]["start_timestamp"] = (self.end - 300).into();
        v["data"]["items"][0]["windows"][0]["end_timestamp"] = self.end.into();
        v["data"]["meta"]["generated_at"] = self.end.into();
        Ok(ReadResponse {
            status: 200,
            decoded_length: None,
            body: Cursor::new(serde_json::to_vec(&v).unwrap()),
        })
    }
}
async fn count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM traffic_observation_samples")
        .fetch_one(pool)
        .await
        .unwrap()
}
async fn body(pool: PgPool, other: PgPool) {
    sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
    let instance: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('同名') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let second: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('同名') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for (target, i) in [("target", instance), ("other", second)] {
        sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
            .bind(target)
            .bind(i)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO traffic_history_targets(target_key,instance_id,ledger_instance_id,channel_id,group_code,requested_model,upstream_model,binding_generation,source_ref,registration_revision,bucket_level,bucket_seconds,max_age_seconds,enabled) VALUES($1,$2,$3,7,'Paid+组','Model,A','Up/Model?B',1,'fixed-source',1,'5m',300,600,true)").bind(target).bind(i).bind(format!("ledger-{i}")).execute(&pool).await.unwrap();
    }
    let time = now(&mut pool.acquire().await.unwrap()).await.unwrap();
    let end = time / 300 * 300;
    let mut c = config();
    c.instance_id = instance;
    c.expected = grant(instance, 1).expected;
    c.expected.proof.expires_at = time + 3600;
    c.expected.window = Window {
        start: end - 300,
        end,
    };
    let service = ServiceSubject(id("service"));
    let reads = Arc::new(AtomicU64::new(0));
    let calls = Arc::new(AtomicU64::new(0));
    let stub = Stub {
        reads: reads.clone(),
    };
    let mem = || Memory {
        end,
        calls: calls.clone(),
        gate: None,
    };
    assert!(matches!(
        prepare(
            pool.clone(),
            &service,
            &id("target"),
            &stub,
            mem(),
            SystemClock
        )
        .await,
        Err(Error::Unauthorized)
    ));
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let mut wrong = config();
    wrong.instance_id = second;
    wrong.expected = c.expected.clone();
    assert!(issue(&pool, &service, None, &[wrong], 60).await.is_err());
    let mut other_config = config();
    other_config.target = id("other");
    other_config.instance_id = second;
    other_config.expected = grant(second, 1).expected;
    other_config.expected.proof.expires_at = time + 3600;
    other_config.expected.window = Window {
        start: end - 300,
        end,
    };
    let mut stamp = issue(&pool, &service, None, &[c, other_config], 60)
        .await
        .unwrap();
    let mut tx = other.begin().await.unwrap();
    let selected = load(&mut tx, &service, &id("other"), Some(stamp))
        .await
        .unwrap();
    assert_eq!(selected.instance, second);
    assert_eq!(
        selected.reg.proof.key.instance,
        id(&format!("ledger-{second}"))
    );
    tx.commit().await.unwrap();
    // 旧stamp、重复首次发放和删除重建不可复活。
    assert!(issue(&pool, &service, None, &[config()], 60).await.is_err());
    assert!(
        sqlx::query("DELETE FROM traffic_collector_authorities WHERE service_id='service'")
            .execute(&pool)
            .await
            .is_err()
    );
    assert_eq!(current_stamp(&other, &service).await.unwrap(), Some(stamp));
    assert!(sqlx::query("UPDATE traffic_collector_authority_targets SET credential_version=2 WHERE service_id='service'").execute(&pool).await.is_err());
    for _ in 0..2 {
        let attempt = prepare(
            pool.clone(),
            &service,
            &id("target"),
            &stub,
            mem(),
            SystemClock,
        )
        .await
        .unwrap();
        let receipt = ObservationStore::new(pool.clone(), Some(attempt))
            .collect(&(), &id("target"))
            .await
            .unwrap();
        assert!(matches!(
            receipt.disposition,
            Disposition::Inserted | Disposition::Replay
        ));
    }
    assert_eq!(count(&pool).await, 1);
    let row = sqlx::query("SELECT complete,suitability FROM traffic_observation_samples")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!row.get::<bool, _>("complete"));
    assert_eq!(row.get::<String, _>("suitability"), "AggregateOnly");
    let old = stamp;
    stamp = revoke(&other, &service, stamp).await.unwrap();
    assert!(revoke(&pool, &service, old).await.is_err());
    let before_reads = reads.load(Ordering::SeqCst);
    assert!(
        prepare(
            pool.clone(),
            &service,
            &id("target"),
            &stub,
            mem(),
            SystemClock
        )
        .await
        .is_err()
    );
    assert_eq!(reads.load(Ordering::SeqCst), before_reads);
    let make_config = || {
        let mut c = config();
        c.instance_id = instance;
        c.expected = grant(instance, 1).expected;
        c.expected.window = Window {
            start: end - 300,
            end,
        };
        c.expected.proof.expires_at = time + 3600;
        c
    };
    stamp = issue(&pool, &service, Some(stamp), &[make_config()], 60)
        .await
        .unwrap();
    // 在途撤权：独立池完成撤权后释放传输，原stamp不得写样本。
    let gate = Gate::default();
    let attempt = prepare(
        pool.clone(),
        &service,
        &id("target"),
        &stub,
        Memory {
            end,
            calls: calls.clone(),
            gate: Some(gate.clone()),
        },
        SystemClock,
    )
    .await
    .unwrap();
    let store = ObservationStore::new(pool.clone(), Some(attempt));
    let target = id("target");
    let mutate = async {
        tokio::time::timeout(Duration::from_secs(3), gate.entered.notified())
            .await
            .unwrap();
        let next = revoke(&other, &service, stamp).await.unwrap();
        gate.release.notify_one();
        next
    };
    let (result, next) = tokio::join!(store.collect(&(), &target), mutate);
    assert!(matches!(result, Err(Error::Changed)));
    stamp = next;
    assert_eq!(count(&pool).await, 1);
    stamp = issue(&pool, &service, Some(stamp), &[make_config()], 60)
        .await
        .unwrap();
    let attempt = prepare(pool.clone(), &service, &target, &stub, mem(), SystemClock)
        .await
        .unwrap();
    // 提交先拿许可共享锁：另一个池撤权等待，事务提交后旧stamp拒绝。
    let mut tx = pool.begin().await.unwrap();
    attempt.resolve(&mut tx, &(), &target).await.unwrap();
    let revoke_future = revoke(&other, &service, stamp);
    tokio::pin!(revoke_future);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut revoke_future)
            .await
            .is_err()
    );
    attempt.before_commit(&mut tx, &(), &target).await.unwrap();
    tx.commit().await.unwrap();
    stamp = revoke_future.await.unwrap();
    assert!(
        ObservationStore::new(pool.clone(), Some(attempt))
            .collect(&(), &target)
            .await
            .is_err()
    );
    stamp = issue(&pool, &service, Some(stamp), &[make_config()], 60)
        .await
        .unwrap();
    // 撤权先拿排他锁：读请求等待后必须检查最新版本而不是旧语句快照。
    let mut tx = other.begin().await.unwrap();
    sqlx::query("UPDATE traffic_collector_authorities SET version=version+1,enabled=false WHERE service_id='service'").execute(&mut *tx).await.unwrap();
    let mut conn = pool.acquire().await.unwrap();
    let load_future = load(&mut conn, &service, &target, Some(stamp));
    tokio::pin!(load_future);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut load_future)
            .await
            .is_err()
    );
    tx.commit().await.unwrap();
    assert!(load_future.await.is_err());
    // 凭据读取过程中由独立池撤权：读取可完成，但采集首事务必须拒绝且不发包。
    struct Revoking {
        pool: PgPool,
        stamp: Stamp,
    }
    impl CredentialProvider for Revoking {
        async fn read(&self, _: &CredentialRequest) -> Result<DedicatedReadCredential, Error> {
            revoke(&self.pool, &ServiceSubject(id("service")), self.stamp).await?;
            DedicatedReadCredential::new("synthetic-read-only".into(), 7)
        }
    }
    let latest = current_stamp(&other, &service).await.unwrap().unwrap();
    let fresh = issue(&other, &service, Some(latest), &[make_config()], 60)
        .await
        .unwrap();
    let before = calls.load(Ordering::SeqCst);
    let pending = prepare(
        pool.clone(),
        &service,
        &target,
        &Revoking {
            pool: other.clone(),
            stamp: fresh,
        },
        mem(),
        SystemClock,
    )
    .await
    .unwrap();
    assert!(
        ObservationStore::new(pool.clone(), Some(pending))
            .collect(&(), &target)
            .await
            .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), before); // 新许可及到期：测试用极短期限直接推进版本；DB真实时钟，无客户端now替代。
    let mut tx = other.begin().await.unwrap();
    let version:i64=sqlx::query_scalar("UPDATE traffic_collector_authorities SET version=version+1,enabled=true,expires_at=clock_timestamp()+interval '200 milliseconds' WHERE service_id='service' RETURNING version").fetch_one(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        load(
            &mut pool.acquire().await.unwrap(),
            &service,
            &target,
            Some(Stamp(version))
        )
        .await
        .is_err()
    );
    let last = Stamp(version);
    let current = issue(&pool, &service, Some(last), &[make_config()], 60)
        .await
        .unwrap();
    // 持久许可还有效但登记在网络暂停时重绑：尾事务拒绝，不覆盖原样本。
    let gate = Gate::default();
    let pending = prepare(
        pool.clone(),
        &service,
        &target,
        &stub,
        Memory {
            end,
            calls: calls.clone(),
            gate: Some(gate.clone()),
        },
        SystemClock,
    )
    .await
    .unwrap();
    let store = ObservationStore::new(pool.clone(), Some(pending));
    let change = async {
        tokio::time::timeout(Duration::from_secs(3), gate.entered.notified())
            .await
            .unwrap();
        sqlx::query("UPDATE traffic_history_targets SET registration_revision=2,binding_generation=2,source_ref='new-source' WHERE target_key='target'").execute(&other).await.unwrap();
        gate.release.notify_one();
    };
    let (result, ()) = tokio::join!(store.collect(&(), &target), change);
    assert!(matches!(result, Err(Error::Changed)));
    assert_eq!(count(&pool).await, 1);
    let before = reads.load(Ordering::SeqCst);
    assert!(
        prepare(pool.clone(), &service, &target, &stub, mem(), SystemClock)
            .await
            .is_err()
    );
    assert_eq!(reads.load(Ordering::SeqCst), before);
    assert!(
        issue(&pool, &service, Some(current), &[make_config()], 60)
            .await
            .is_err()
    );
}
#[tokio::test]
async fn durable_authority_independent_pools_revocation_expiry_and_reissue() {
    assert_eq!(
        std::env::var("CI").as_deref(),
        Ok("true"),
        "仅CI一次性PostgreSQL"
    );
    let root = api_manger_runtime::DatabaseConfig::from_env()
        .unwrap()
        .pool();
    let schema = format!(
        "traffic_authority_{}_{}",
        std::process::id(),
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap()
            .unsigned_abs()
    );
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&root)
        .await
        .unwrap();
    let make_pool = || {
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(5)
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
                        Ok(())
                    })
                }
            })
            .connect_lazy_with(root.connect_options().as_ref().clone())
    };
    let pool = make_pool();
    let other = make_pool();
    let result = tokio::task::LocalSet::new()
        .run_until(async {
            let mut task = tokio::task::spawn_local(body(pool.clone(), other.clone()));
            match tokio::time::timeout(Duration::from_secs(40), &mut task).await {
                Ok(r) => r.is_ok(),
                Err(_) => {
                    task.abort();
                    let _ = task.await;
                    false
                }
            }
        })
        .await;
    tokio::time::timeout(Duration::from_secs(3), pool.close())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), other.close())
        .await
        .unwrap();
    let cleanup = sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await;
    root.close().await;
    assert!(cleanup.is_ok());
    assert!(result);
}
