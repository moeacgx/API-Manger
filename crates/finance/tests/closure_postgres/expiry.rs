//! 仅既有隔离schema内安装等待夹具；生产迁移及触发器保持不变。
use super::*;
use std::time::Duration;

struct CountSigned {
    inner: closure::signed::SignedStatements,
    calls: Arc<AtomicUsize>,
}
impl NativeStatementVerifier for CountSigned {
    fn verifier_id(&self) -> &str {
        self.inner.verifier_id()
    }
    fn verify(&self, material: &Material, proof: &SealProof) -> Result<(), closure::Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.verify(material, proof)
    }
}

async fn db_micros(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp())*1000000)::bigint")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn next_deadline(pool: &PgPool) -> i64 {
    // 给预检/验签留下接近一秒；等待依据数据库时钟，不把休眠当作阻塞或到期证据。
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let now = db_micros(pool).await;
            if now.rem_euclid(1_000_000) < 100_000 {
                return now.div_euclid(1_000_000) + 1;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("有界等待数据库秒边界")
}

async fn blocked_by(pool: &PgPool, writer: i32, blocker: i32) -> bool {
    sqlx::query_scalar("SELECT $2=ANY(pg_blocking_pids($1))")
        .bind(writer)
        .bind(blocker)
        .fetch_one(pool)
        .await
        .unwrap()
}

pub(super) async fn insert_wait_and_expired_replay(pool: &PgPool, identity: &RequestIdentity) {
    let material = prepare(pool, identity, "one").await.unwrap();
    // AFTER INSERT在WHERE选入且行已插入事务内之后触发，只有本用例两种键进入栅栏。
    sqlx::query(
        "CREATE FUNCTION fixture_seal_insert_wait() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             PERFORM pg_advisory_xact_lock(TG_RELID::bigint);
             RETURN NEW;
         END $$",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER fixture_seal_insert_wait AFTER INSERT ON finance_window_seals
         FOR EACH ROW WHEN (NEW.seal_key IN ('insert-wait-valid','insert-wait-expired'))
         EXECUTE FUNCTION fixture_seal_insert_wait()",
    )
    .execute(pool)
    .await
    .unwrap();
    let barrier: i64 = sqlx::query_scalar("SELECT 'finance_window_seals'::regclass::oid::bigint")
        .fetch_one(pool)
        .await
        .unwrap();
    let writer_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let writer_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&writer_pool)
        .await
        .unwrap();
    let mut successful = None;
    for expire in [false, true] {
        let mut blocker = pool.begin().await.unwrap();
        let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *blocker)
            .await
            .unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(barrier)
            .execute(&mut *blocker)
            .await
            .unwrap();
        let key = if expire {
            "insert-wait-expired"
        } else {
            "insert-wait-valid"
        };
        let mut receipt = proof(&material, key);
        receipt.expires_at = next_deadline(pool).await;
        let calls = Arc::new(AtomicUsize::new(0));
        let writer = ClosureWriter::new(
            writer_pool.clone(),
            Some(Arc::new(CountSigned {
                inner: signed_verifier(&material, &receipt),
                calls: calls.clone(),
            })),
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1, "提交前复核不重跑验签");
        let before = fingerprint(pool).await;
        let (result, ()) = tokio::join!(writer.seal(identity, "one", &receipt), async {
            tokio::time::timeout(Duration::from_millis(1500), async {
                while !blocked_by(pool, writer_pid, blocker_pid).await {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                if expire {
                    while db_micros(pool).await < receipt.expires_at * 1_000_000 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                } else {
                    assert!(db_micros(pool).await < receipt.expires_at * 1_000_000);
                }
                assert!(
                    blocked_by(pool, writer_pid, blocker_pid).await,
                    "释放前必须仍由另一个事务阻塞，不能由锁超时冒充到期回滚"
                );
            })
            .await
            .expect("INSERT确定性等待必须在原有2秒lock_timeout内释放");
            blocker.rollback().await.unwrap();
        });
        if expire {
            assert_eq!(result, Err(closure::Error::Invalid));
            // 同一连接池仅1条连接，等ROLLBACK处理后再核对事务外状态。
            sqlx::query("SELECT 1").execute(&writer_pool).await.unwrap();
            assert_eq!(
                before,
                fingerprint(pool).await,
                "封窗/会话/审计/账本均无写入"
            );
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM finance_window_seals WHERE seal_key=$1")
                    .bind(key)
                    .fetch_one(pool)
                    .await
                    .unwrap();
            assert_eq!(count, 0);
        } else {
            assert_eq!(result, Ok(()), "同一阻塞路径在期限内释放可提交");
            let mut expected = before;
            expected[2] = json!(expected[2].as_i64().unwrap() + 1);
            assert_eq!(
                expected,
                fingerprint(pool).await,
                "有效写入只追加一条封窗，会话/审计/账本不变化"
            );
            successful = Some(receipt);
        }
    }
    let receipt = successful.unwrap();
    assert!(db_micros(pool).await >= receipt.expires_at * 1_000_000);
    let before = fingerprint(pool).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let writer = ClosureWriter::new(
        writer_pool.clone(),
        Some(Arc::new(CountSigned {
            inner: signed_verifier(&material, &receipt),
            calls: calls.clone(),
        })),
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0, "到期重放在前置判定即拒绝");
    assert_eq!(
        writer.seal(identity, "one", &receipt).await,
        Err(closure::Error::Invalid),
        "已存在的同内容封窗过期后不得伪报重放成功"
    );
    sqlx::query("SELECT 1").execute(&writer_pool).await.unwrap();
    assert_eq!(before, fingerprint(pool).await);
    writer_pool.close().await;
    sqlx::query("DROP TRIGGER fixture_seal_insert_wait ON finance_window_seals")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DROP FUNCTION fixture_seal_insert_wait()")
        .execute(pool)
        .await
        .unwrap();
}
