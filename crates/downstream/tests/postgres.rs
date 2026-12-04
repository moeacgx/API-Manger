#![cfg(feature = "postgres-integration")]
#[path = "support/synthetic_authorization.rs"]
mod synthetic_authorization;
use api_manger_downstream::application::{
    BindingAdapter, BindingStore, ChannelSnapshot, Page, SubmitError,
};
use api_manger_downstream::domain::{
    BindingKey, ClaimMode, ExistingOwner, OwnershipProof, Reservation, StateChange,
};
use api_manger_downstream::simulation::{DeterministicAdapter, Scenario};
use api_manger_downstream::{
    BindingError, BindingRequest, BindingState, bind, postgres::PostgresBindingStore,
};
use api_manger_runtime::DatabaseConfig;
use chrono::Utc;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use synthetic_authorization::SyntheticAuthorization;
use tokio::sync::Notify;

fn request(suffix: &str) -> BindingRequest {
    BindingRequest {
        request_id: format!("request-{suffix}"),
        approval_ref: format!("approval-{suffix}"),
        approval_version: 1,
        rule_version: 1,
        plan_version: 1,
        quote_id: format!("quote-{suffix}"),
        key: BindingKey {
            downstream_instance: "isolated-instance".into(),
            target_group: "isolated-group".into(),
            upstream_line_id: format!("line-{suffix}"),
            model_id: "model-a".into(),
        },
        channel_name: "managed-model-a".into(),
        model: "vendor/model-a".into(),
        group: "isolated-group".into(),
        multiplier: "0.2".into(),
        confirmed_tags: vec!["confirmed_tag".into()],
        authorized: true,
        passed: true,
        listed: true,
        target_permission: true,
        single_model_single_group: true,
        existing_owner: ExistingOwner::None,
    }
}

struct BlockedCreate {
    entered: Notify,
    release: Notify,
    count: AtomicU32,
    request: tokio::sync::Mutex<Option<BindingRequest>>,
    owner: tokio::sync::Mutex<Option<String>>,
}
impl BlockedCreate {
    fn new() -> Self {
        Self {
            entered: Notify::new(),
            release: Notify::new(),
            count: AtomicU32::new(0),
            request: tokio::sync::Mutex::new(None),
            owner: tokio::sync::Mutex::new(None),
        }
    }
}
impl BindingAdapter for BlockedCreate {
    async fn revalidate(&self, _: &BindingRequest) -> Result<(), SubmitError> {
        Ok(())
    }
    async fn list_page(&self, _: &BindingRequest, _: u32) -> Result<Page, SubmitError> {
        Ok(Page {
            candidates: vec![],
            has_more: false,
        })
    }
    async fn read_channel(
        &self,
        id: &str,
        expected_binding_id: &str,
    ) -> Result<ChannelSnapshot, SubmitError> {
        let req = self
            .request
            .lock()
            .await
            .clone()
            .ok_or(SubmitError::RejectedConflict)?;
        let multiplier = req.normalized_multiplier().unwrap();
        Ok(ChannelSnapshot {
            channel_id: id.into(),
            instance: req.key.downstream_instance,
            group: req.group,
            models: vec![req.model],
            upstream_line_id: req.key.upstream_line_id,
            channel_name: req.channel_name,
            multiplier,
            enabled: true,
            ownership: OwnershipProof::LocalBinding(
                self.owner
                    .lock()
                    .await
                    .clone()
                    .filter(|owner| owner == expected_binding_id)
                    .unwrap_or_default(),
            ),
        })
    }
    async fn create(
        &self,
        req: &BindingRequest,
        binding_id: &str,
    ) -> Result<Option<String>, SubmitError> {
        self.count.fetch_add(1, Ordering::SeqCst);
        *self.request.lock().await = Some(req.clone());
        *self.owner.lock().await = Some(binding_id.into());
        self.entered.notify_one();
        self.release.notified().await;
        Ok(Some("fixture-remote-id".into()))
    }
    fn is_simulated(&self) -> bool {
        true
    }
}

async fn cleanup(pool: &sqlx::PgPool, id: &str) {
    sqlx::query("DELETE FROM downstream_binding_audit WHERE binding_id=$1")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM downstream_binding_intents WHERE id=$1")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn isolated_postgres_fences_concurrent_and_expired_producers() {
    let pool = DatabaseConfig::from_env()
        .expect("CI 必须提供隔离 PostgreSQL")
        .pool();
    let store = Arc::new(SyntheticAuthorization::new(PostgresBindingStore::new(
        pool.clone(),
    )));
    let suffix = Utc::now().timestamp_nanos_opt().unwrap().to_string();
    let req = request(&suffix);
    let adapter = Arc::new(BlockedCreate::new());
    let entered = adapter.entered.notified();
    tokio::pin!(entered);
    let first = {
        let store = store.clone();
        let adapter = adapter.clone();
        let req = req.clone();
        tokio::spawn(async move { bind(&*store, &*adapter, &req).await.unwrap() })
    };
    entered.await;
    let duplicate = bind(&*store, &*adapter, &req).await.unwrap();
    assert_eq!(duplicate.state, BindingState::InProgress);
    let current_operation: String = sqlx::query_scalar(
        "SELECT current_operation_id FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&req.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        duplicate.operation_id.as_deref(),
        Some(current_operation.as_str())
    );
    assert_eq!(adapter.count.load(Ordering::SeqCst), 1);
    adapter.release.notify_one();
    let first_result = first.await.unwrap();
    assert_eq!(first_result.state, BindingState::Confirmed);
    assert_eq!(adapter.count.load(Ordering::SeqCst), 1);
    let transition_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM downstream_binding_audit WHERE operation_id=$1")
            .bind(first_result.operation_id.unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(transition_count >= 4);
    let id = sqlx::query_scalar::<_, String>(
        "SELECT id FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&req.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();

    let Reservation::Claimed(old) = store.reserve(&req).await.unwrap() else {
        panic!("confirmed binding must be re-read under a new claim")
    };
    assert_eq!(old.mode, ClaimMode::Verify);
    sqlx::query(
        "UPDATE downstream_binding_intents SET claim_until=now()-interval '1 second' WHERE id=$1",
    )
    .bind(&id)
    .execute(&pool)
    .await
    .unwrap();
    let Reservation::Claimed(current) = store.reserve(&req).await.unwrap() else {
        panic!("expired verifier must be fenced and reclaimed")
    };
    assert_ne!(old.operation_id, current.operation_id);
    assert_eq!(current.mode, ClaimMode::Readback);
    assert_eq!(
        store
            .transition(
                &old,
                &StateChange {
                    state: BindingState::Conflict,
                    remote_id: None,
                    reason: Some("late".into()),
                    evidence: vec![],
                    simulated: true,
                    keep_claim: false
                }
            )
            .await
            .unwrap_err(),
        BindingError::StaleClaim
    );
    store
        .transition(
            &current,
            &StateChange {
                state: BindingState::OutcomeUnknown,
                remote_id: None,
                reason: Some("recovery_pending".into()),
                evidence: vec![],
                simulated: true,
                keep_claim: false,
            },
        )
        .await
        .unwrap();
    let state =
        sqlx::query_scalar::<_, String>("SELECT state FROM downstream_binding_intents WHERE id=$1")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "outcome_unknown");
    let mut changed = req.clone();
    changed.channel_name = "different-write".into();
    assert_eq!(
        store.reserve(&changed).await.unwrap_err(),
        BindingError::Conflict
    );
    cleanup(&pool, &id).await;
    pool.close().await;
}

#[tokio::test]
async fn isolated_postgres_distinguishes_preflight_and_post_submit_page_failures() {
    let pool = DatabaseConfig::from_env()
        .expect("CI 必须提供隔离 PostgreSQL")
        .pool();
    let store = SyntheticAuthorization::new(PostgresBindingStore::new(pool.clone()));
    let suffix = Utc::now().timestamp_nanos_opt().unwrap().to_string();
    let pre = request(&format!("pre-{suffix}"));
    let pre_result = bind(
        &store,
        &DeterministicAdapter::new(Scenario::PreflightPageTimeout),
        &pre,
    )
    .await
    .unwrap();
    assert_eq!(pre_result.state, BindingState::RetryableNotSubmitted);
    let pre_state = sqlx::query_scalar::<_, String>(
        "SELECT state FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&pre.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pre_state, "retryable_not_submitted");
    let pre_id = sqlx::query_scalar::<_, String>(
        "SELECT id FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&pre.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    let pre_evidence: serde_json::Value =
        sqlx::query_scalar("SELECT result->'evidence' FROM downstream_binding_intents WHERE id=$1")
            .bind(&pre_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        pre_evidence
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["exact_check"] == "page_unavailable")
    );
    cleanup(&pool, &pre_id).await;

    let post = request(&format!("post-{suffix}"));
    let post_adapter = DeterministicAdapter::new(Scenario::PostSubmitPageTimeout);
    let post_result = bind(&store, &post_adapter, &post).await.unwrap();
    assert_eq!(post_result.state, BindingState::OutcomeUnknown);
    assert_eq!(post_adapter.calls().creates, 1);
    let post_state = sqlx::query_scalar::<_, String>(
        "SELECT state FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&post.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(post_state, "outcome_unknown");
    let post_id = sqlx::query_scalar::<_, String>(
        "SELECT id FROM downstream_binding_intents WHERE binding_key=$1",
    )
    .bind(serde_json::to_value(&post.key).unwrap().to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    let post_evidence: serde_json::Value =
        sqlx::query_scalar("SELECT result->'evidence' FROM downstream_binding_intents WHERE id=$1")
            .bind(&post_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        post_evidence
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["exact_check"] == "page_unavailable")
    );
    let Reservation::Claimed(recovery) = store.reserve(&post).await.unwrap() else {
        panic!("post-submit unknown must enter read-only recovery")
    };
    assert_eq!(recovery.mode, ClaimMode::Readback);
    assert_eq!(post_adapter.calls().creates, 1);
    cleanup(&pool, &recovery.binding_id).await;
    pool.close().await;
}

// 合成 PostgreSQL 行锁夹具：只操纵本测试创建的意图，不调用任何下游。
#[derive(Clone, Copy)]
enum LeaseWaitCase {
    ReserveExpired,
    ReserveLive,
    FinishExpired,
    RenewExpired,
    RenewLive,
}
impl LeaseWaitCase {
    fn waits_for_expiry(self) -> bool {
        matches!(
            self,
            Self::ReserveExpired | Self::FinishExpired | Self::RenewExpired
        )
    }
}

async fn database_clock(pool: &sqlx::PgPool) -> chrono::DateTime<Utc> {
    sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool)
        .await
        .expect("读取合成数据库时钟")
}

async fn intent_snapshot(pool: &sqlx::PgPool, id: &str) -> serde_json::Value {
    sqlx::query_scalar("SELECT to_jsonb(i) FROM downstream_binding_intents i WHERE id=$1")
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("读取本测试行快照")
}

async fn audit_count(pool: &sqlx::PgPool, id: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM downstream_binding_audit WHERE binding_id=$1")
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("读取本测试审计数量")
}

async fn locked_lease_case(case: LeaseWaitCase, initially_unknown: bool) {
    use sqlx::{Row, postgres::PgPoolOptions};
    use std::time::Duration;
    use tokio::time::{sleep, timeout};

    let pool = DatabaseConfig::from_env()
        .expect("仅供隔离 CI PostgreSQL")
        .pool();
    let store = PostgresBindingStore::new(pool.clone());
    let req = request(&format!(
        "lock-clock-{}",
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let Reservation::Claimed(original) = store.reserve(&req).await.unwrap() else {
        panic!("专有夹具必须创建首次领取")
    };
    let cleanup_id = original.binding_id.clone();
    // B 的单连接池保证观测到的 PID 就是调用生产存储端口的后端。
    let producer = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(3))
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET statement_timeout='8s'")
                    .execute(&mut *conn)
                    .await?;
                sqlx::query("SET lock_timeout='6s'")
                    .execute(&mut *conn)
                    .await?;
                Ok(())
            })
        })
        .connect_lazy_with((*pool.connect_options()).clone());
    let body_pool = pool.clone();
    let body_producer = producer.clone();
    // 捕获断言失败和超时；释放 A/B 后仍精确清理夹具，再传播失败。
    let mut body = tokio::spawn(async move {
        let pool = body_pool;
        if initially_unknown {
            store
                .transition(
                    &original,
                    &StateChange {
                        state: BindingState::OutcomeUnknown,
                        remote_id: None,
                        reason: Some("lock_clock_pending".into()),
                        evidence: vec![],
                        simulated: true,
                        keep_claim: true,
                    },
                )
                .await
                .unwrap();
        }
        // 写入未来期限并提交，再让 A 只加锁不修改行；绝不预写过期时间。
        let lease_seconds: i32 = if case.waits_for_expiry() { 2 } else { 30 };
        let deadline: chrono::DateTime<Utc> = sqlx::query_scalar(
            "UPDATE downstream_binding_intents SET claim_until=clock_timestamp()+($2 * interval '1 second') WHERE id=$1 RETURNING claim_until",
        ).bind(&original.binding_id).bind(lease_seconds).fetch_one(&pool).await.unwrap();
        let before = intent_snapshot(&pool, &original.binding_id).await;
        let audits_before = audit_count(&pool, &original.binding_id).await;
        let mut blocker = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL statement_timeout='8s'")
            .execute(&mut *blocker)
            .await
            .unwrap();
        sqlx::query("SET LOCAL idle_in_transaction_session_timeout='10s'")
            .execute(&mut *blocker)
            .await
            .unwrap();
        let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *blocker)
            .await
            .unwrap();
        sqlx::query("SELECT id FROM downstream_binding_intents WHERE id=$1 FOR UPDATE")
            .bind(&original.binding_id)
            .fetch_one(&mut *blocker)
            .await
            .unwrap();
        let producer_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&body_producer)
            .await
            .unwrap();
        assert_ne!(blocker_pid, producer_pid);
        let producer_store = PostgresBindingStore::new(body_producer);
        let change = StateChange {
            state: if matches!(case, LeaseWaitCase::FinishExpired) {
                BindingState::Confirmed
            } else {
                BindingState::OutcomeUnknown
            },
            remote_id: None,
            reason: Some("lock_clock_wait".into()),
            evidence: vec![],
            simulated: true,
            keep_claim: !matches!(case, LeaseWaitCase::FinishExpired),
        };
        let operation = async {
            match case {
                LeaseWaitCase::ReserveExpired | LeaseWaitCase::ReserveLive => {
                    producer_store.reserve(&req).await.map(Some)
                }
                _ => producer_store
                    .transition(&original, &change)
                    .await
                    .map(|()| None),
            }
        };
        let observe_and_release = async {
            // 重复查询仅作条件轮询；通过实际阻塞关系和数据库时钟决定释放。
            let blocked_at = timeout(Duration::from_secs(3), async {
                loop {
                    let observed = sqlx::query(
                        "SELECT $1=ANY(pg_blocking_pids($2)) AS blocked, clock_timestamp() AS observed_at, (SELECT xact_start FROM pg_stat_activity WHERE pid=$2) AS started_at",
                    ).bind(blocker_pid).bind(producer_pid).fetch_one(&pool).await.unwrap();
                    if observed.get::<bool, _>("blocked") {
                        let observed_at = observed.get::<chrono::DateTime<Utc>, _>("observed_at");
                        let started_at = observed.get::<Option<chrono::DateTime<Utc>>, _>("started_at").expect("B 必须已开启事务");
                        assert!(started_at <= observed_at && observed_at < deadline,
                            "必须在真实到期前观察到 A 阻塞 B，不能用预先过期代替");
                        break observed_at;
                    }
                    sleep(Duration::from_millis(10)).await;
                }
            }).await.expect("必须观测到独立 B 被 A 阻塞");
            let released_at = timeout(Duration::from_secs(4), async {
                loop {
                    let current = database_clock(&pool).await;
                    if !case.waits_for_expiry() || current >= deadline {
                        break current;
                    }
                    sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("数据库时钟必须实际跨过期限");
            if case.waits_for_expiry() {
                assert!(blocked_at < deadline && released_at >= deadline);
            } else {
                assert!(released_at < deadline, "正常路径必须在租约内释放锁");
            }
            blocker.rollback().await.unwrap();
            released_at
        };
        let (result, released_at) = tokio::join!(operation, observe_and_release);
        let finished_at = database_clock(&pool).await;
        match case {
            LeaseWaitCase::FinishExpired | LeaseWaitCase::RenewExpired => {
                assert_eq!(result.unwrap_err(), BindingError::StaleClaim);
                assert!(
                    intent_snapshot(&pool, &original.binding_id).await == before,
                    "过期结果不得写状态、结果或续期，也不能更换领取身份"
                );
                assert_eq!(
                    audit_count(&pool, &original.binding_id).await,
                    audits_before
                );
            }
            LeaseWaitCase::ReserveExpired => {
                let Some(Reservation::Claimed(recovery)) = result.unwrap() else {
                    panic!("锁等待跨过期限后必须领取只读恢复，不能仍返回活跃或重新发送")
                };
                assert_eq!(recovery.mode, ClaimMode::Readback);
                assert_ne!(recovery.operation_id, original.operation_id);
                assert!(recovery.fencing_token != original.fencing_token);
                assert_eq!(recovery.binding_id, original.binding_id);
                let row = sqlx::query("SELECT state,claim_mode,claim_until,current_operation_id FROM downstream_binding_intents WHERE id=$1")
                    .bind(&original.binding_id).fetch_one(&pool).await.unwrap();
                assert_eq!(row.get::<String, _>("state"), "outcome_unknown");
                assert_eq!(row.get::<String, _>("claim_mode"), "readback");
                assert_eq!(
                    row.get::<String, _>("current_operation_id"),
                    recovery.operation_id
                );
                let until = row.get::<chrono::DateTime<Utc>, _>("claim_until");
                assert!(until >= released_at + chrono::Duration::seconds(30));
                assert!(until <= finished_at + chrono::Duration::seconds(30));
                assert_eq!(
                    audit_count(&pool, &original.binding_id).await,
                    audits_before + 2
                );
                let recovered = intent_snapshot(&pool, &original.binding_id).await;
                assert_eq!(
                    producer_store
                        .transition(&original, &change)
                        .await
                        .unwrap_err(),
                    BindingError::StaleClaim
                );
                assert!(intent_snapshot(&pool, &original.binding_id).await == recovered);
                assert_eq!(
                    audit_count(&pool, &original.binding_id).await,
                    audits_before + 2
                );
            }
            LeaseWaitCase::ReserveLive => {
                let Some(Reservation::InProgress {
                    binding_id,
                    operation_id,
                }) = result.unwrap()
                else {
                    panic!("未到期的领取必须保持进行中")
                };
                assert_eq!(binding_id, original.binding_id);
                assert_eq!(operation_id, original.operation_id);
                assert!(intent_snapshot(&pool, &original.binding_id).await == before);
                assert_eq!(
                    audit_count(&pool, &original.binding_id).await,
                    audits_before
                );
            }
            LeaseWaitCase::RenewLive => {
                assert!(result.unwrap().is_none());
                let row = sqlx::query("SELECT state,claim_until,current_operation_id,claim_token FROM downstream_binding_intents WHERE id=$1")
                    .bind(&original.binding_id).fetch_one(&pool).await.unwrap();
                assert_eq!(row.get::<String, _>("state"), "outcome_unknown");
                assert_eq!(
                    row.get::<String, _>("current_operation_id"),
                    original.operation_id
                );
                assert!(row.get::<String, _>("claim_token") == original.fencing_token);
                let until = row.get::<chrono::DateTime<Utc>, _>("claim_until");
                assert!(until >= released_at + chrono::Duration::seconds(30));
                assert!(until <= finished_at + chrono::Duration::seconds(30));
                assert_eq!(
                    audit_count(&pool, &original.binding_id).await,
                    audits_before + 1
                );
            }
        }
    });
    let outcome = timeout(Duration::from_secs(15), &mut body).await;
    if outcome.is_err() {
        body.abort();
        let _ = body.await;
    }
    timeout(Duration::from_secs(5), producer.close())
        .await
        .expect("B 连接必须释放");
    timeout(Duration::from_secs(5), cleanup(&pool, &cleanup_id))
        .await
        .expect("本测试行必须清理");
    pool.close().await;
    outcome
        .expect("合成行锁场景必须有界")
        .expect("先清理再传播测试失败");
}

#[tokio::test]
async fn isolated_postgres_reserve_after_lock_expiry_uses_new_readback_clock() {
    locked_lease_case(LeaseWaitCase::ReserveExpired, false).await;
    locked_lease_case(LeaseWaitCase::ReserveExpired, true).await;
}

#[tokio::test]
async fn isolated_postgres_transition_after_lock_expiry_has_no_effects() {
    locked_lease_case(LeaseWaitCase::FinishExpired, false).await;
    locked_lease_case(LeaseWaitCase::RenewExpired, true).await;
}

#[tokio::test]
async fn isolated_postgres_reserve_after_lock_preserves_live_claim() {
    locked_lease_case(LeaseWaitCase::ReserveLive, false).await;
}

#[tokio::test]
async fn isolated_postgres_live_extension_starts_after_lock() {
    locked_lease_case(LeaseWaitCase::RenewLive, true).await;
}

#[tokio::test]
async fn isolated_postgres_bare_store_denies_submit_and_persists_conflict() {
    let pool = DatabaseConfig::from_env()
        .expect("仅供隔离 PostgreSQL 合成测试")
        .pool();
    let store = PostgresBindingStore::new(pool.clone());
    let req = request(&format!(
        "bare-auth-{}",
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let adapter = DeterministicAdapter::new(Scenario::SuccessWithId);
    let result = bind(&store, &adapter, &req).await.unwrap();
    let persisted: serde_json::Value =
        sqlx::query_scalar("SELECT result FROM downstream_binding_intents WHERE id=$1")
            .bind(&result.binding_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let conflict_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM downstream_binding_audit WHERE binding_id=$1 AND state='conflict' AND safe_details->>'reason'='current_permission_or_intent_changed'",
    ).bind(&result.binding_id).fetch_one(&pool).await.unwrap();
    cleanup(&pool, &result.binding_id).await;
    pool.close().await;
    assert_eq!(adapter.calls().revalidate, 1);
    assert_eq!(adapter.calls().pages, 1);
    assert_eq!(adapter.calls().creates, 0);
    assert_eq!(result.state, BindingState::Conflict);
    assert_eq!(
        result.reason.as_deref(),
        Some("current_permission_or_intent_changed")
    );
    assert_eq!(persisted["state"], "conflict");
    assert_eq!(persisted["reason"], "current_permission_or_intent_changed");
    assert_eq!(conflict_audits, 1);
}
