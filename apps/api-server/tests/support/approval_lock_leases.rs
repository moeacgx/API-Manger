//! 只在各用例自己的模式内缩短初始租约；进入锁等待后不改令牌、期限或业务事实。
use api_manger_downstream::{
    application::{BindingAdapter, ChannelSnapshot, Page, SubmitError},
    domain::BindingRequest,
    simulation::{DeterministicAdapter, Scenario},
};
use api_manger_intake::{
    Error,
    binding_worker::{BindingQueue, BindingTaskClaim},
};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::sync::{Mutex, Notify};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Case {
    TaskLock,
    EarlierTaskIntentLock,
    IntentLock,
    TaskAudit,
    IntentAudit,
    Finish,
    Release,
    ReleaseLive,
    Control,
}
impl Case {
    fn expires_task(self) -> bool {
        matches!(
            self,
            Self::TaskLock
                | Self::EarlierTaskIntentLock
                | Self::TaskAudit
                | Self::Finish
                | Self::Release
        )
    }
    fn expires_intent(self) -> bool {
        matches!(self, Self::IntentLock | Self::IntentAudit)
    }
    fn audit(self) -> bool {
        matches!(self, Self::TaskAudit | Self::IntentAudit)
    }
    fn release(self) -> bool {
        matches!(self, Self::Release | Self::ReleaseLive)
    }
    fn query_pattern(self) -> &'static str {
        if self.audit() {
            "INSERT INTO intake_approval_audit%"
        } else if matches!(
            self,
            Self::EarlierTaskIntentLock | Self::IntentLock | Self::Control
        ) {
            "%FROM downstream_binding_intents%FOR UPDATE%"
        } else {
            "%intake_binding_tasks%"
        }
    }
}

// 只在领取新令牌或创建意图时给合成夹具设定未来期限，不制造已过期记录。
async fn configure(pool: &PgPool, case: Case) {
    if case.expires_task() {
        sqlx::query("CREATE FUNCTION short_task_lease() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.claim_until := clock_timestamp()+interval '1500 milliseconds'; RETURN NEW; END $$")
            .execute(pool).await.unwrap();
        sqlx::query("CREATE TRIGGER short_task_lease BEFORE UPDATE ON intake_binding_tasks FOR EACH ROW WHEN (NEW.claim_token IS NOT NULL AND NEW.claim_token IS DISTINCT FROM OLD.claim_token) EXECUTE FUNCTION short_task_lease()")
            .execute(pool).await.unwrap();
    }
    if case.expires_intent() {
        sqlx::query("CREATE FUNCTION short_intent_lease() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.claim_until := clock_timestamp()+interval '1500 milliseconds'; RETURN NEW; END $$")
            .execute(pool).await.unwrap();
        // 新意图在 INSERT 后持锁初始化租约，此时令牌保持不变。
        sqlx::query("CREATE TRIGGER short_intent_lease BEFORE UPDATE OF claim_until ON downstream_binding_intents FOR EACH ROW WHEN (OLD.state='submitting' AND NEW.state='submitting' AND NEW.claim_mode='submit' AND NEW.claim_token=OLD.claim_token) EXECUTE FUNCTION short_intent_lease()")
            .execute(pool).await.unwrap();
    }
    if case.audit() {
        // AFTER INSERT 确保许可审计已经写入未提交事务，然后才进入已知阻塞。
        sqlx::query("CREATE FUNCTION hold_submit_audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_advisory_xact_lock(hashtextextended(current_schema(),147)); RETURN NEW; END $$")
            .execute(pool).await.unwrap();
        sqlx::query("CREATE TRIGGER hold_submit_audit AFTER INSERT ON intake_approval_audit FOR EACH ROW WHEN (NEW.event='submit_permitted') EXECUTE FUNCTION hold_submit_audit()")
            .execute(pool).await.unwrap();
    }
}

struct GatedSimulation {
    inner: DeterministicAdapter,
    pool: PgPool,
    claim: BindingTaskClaim,
    case: Case,
    armed: AtomicBool,
    ready: Notify,
    blocker: Mutex<Option<(Transaction<'static, Postgres>, i32)>>,
}
impl GatedSimulation {
    async fn arm(&self) {
        if self.armed.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut tx = self.pool.begin().await.unwrap();
        sqlx::query("SET LOCAL statement_timeout='2s'")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("SET LOCAL idle_in_transaction_session_timeout='4s'")
            .execute(&mut *tx)
            .await
            .unwrap();
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        if self.case.audit() {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(current_schema(),147))")
                .execute(&mut *tx)
                .await
                .unwrap();
        } else if matches!(
            self.case,
            Case::EarlierTaskIntentLock | Case::IntentLock | Case::Control
        ) {
            let id: String = sqlx::query_scalar("SELECT id FROM downstream_binding_intents WHERE approval_ref=$1 AND approval_version=$2 AND state='submitting' FOR UPDATE")
                .bind(&self.claim.job_id).bind(self.claim.version).fetch_one(&mut *tx).await.unwrap();
            assert!(!id.is_empty());
        } else {
            let id: String = sqlx::query_scalar("SELECT job_id FROM intake_binding_tasks WHERE job_id=$1 AND approval_version=$2 AND claim_token=$3 FOR UPDATE")
                .bind(&self.claim.job_id).bind(self.claim.version).bind(&self.claim.token).fetch_one(&mut *tx).await.unwrap();
            assert_eq!(id, self.claim.job_id);
        }
        *self.blocker.lock().await = Some((tx, pid));
        self.ready.notify_one();
    }

    async fn observe_and_release(&self) {
        tokio::time::timeout(Duration::from_secs(3), self.ready.notified())
            .await
            .expect("模拟器必须到达指定门控点");
        let (tx, pid) = self.blocker.lock().await.take().unwrap();
        let observation = tokio::time::timeout(Duration::from_millis(1900), async {
            let worker = loop {
                let worker: Option<i32> = sqlx::query_scalar("SELECT pid FROM pg_stat_activity WHERE $1=ANY(pg_blocking_pids(pid)) AND query LIKE $2")
                    .bind(pid).bind(self.case.query_pattern()).fetch_optional(&self.pool).await.unwrap();
                if let Some(worker) = worker { break worker; }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            let (task_active, intent_active) = self.active().await;
            assert!(task_active, "确认锁等待时工作片必须有效");
            if !self.case.release() && self.case != Case::Finish {
                assert!(intent_active, "确认锁等待时意图必须有效");
            }
            if self.case == Case::EarlierTaskIntentLock {
                // 精确任务行上的第二个探针必须被同一提交事务阻塞，证明先前那把锁已持有。
                let mut probe = self.pool.begin().await.unwrap();
                sqlx::query("SET LOCAL lock_timeout='200ms'").execute(&mut *probe).await.unwrap();
                let probe_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&mut *probe).await.unwrap();
                let (locked, observed) = tokio::join!(
                    sqlx::query("SELECT job_id FROM intake_binding_tasks WHERE job_id=$1 AND approval_version=$2 FOR UPDATE")
                        .bind(&self.claim.job_id).bind(self.claim.version).execute(&mut *probe),
                    tokio::time::timeout(Duration::from_millis(150), async {
                        loop {
                            let blocked: bool = sqlx::query_scalar("SELECT $1=ANY(pg_blocking_pids($2))")
                                .bind(worker).bind(probe_pid).fetch_one(&self.pool).await.unwrap();
                            if blocked { break; }
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    })
                );
                observed.expect("早先的精确任务行锁必须由当前提交事务持有");
                assert_eq!(locked.unwrap_err().as_database_error().unwrap().code().as_deref(), Some("55P03"));
                probe.rollback().await.unwrap();
            }
            if self.case.expires_task() || self.case.expires_intent() {
                loop {
                    let (task_active, intent_active) = self.active().await;
                    if self.case.expires_task() && !task_active { break; }
                    if self.case.expires_intent() && !intent_active {
                        assert!(task_active, "意图到期时工作片租约必须仍有效");
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let still_waiting: bool = sqlx::query_scalar("SELECT $1=ANY(pg_blocking_pids($2))")
                    .bind(pid).bind(worker).fetch_one(&self.pool).await.unwrap();
                assert!(still_waiting, "数据库时钟确认到期时，必须仍在同一个锁等待中");
            }
        }).await;
        tokio::time::timeout(Duration::from_secs(2), tx.rollback())
            .await
            .expect("释放阻塞事务超时")
            .unwrap();
        observation.expect("锁等待取证必须在生产锁超时内结束");
    }

    async fn active(&self) -> (bool, bool) {
        sqlx::query_as("SELECT EXISTS(SELECT 1 FROM intake_binding_tasks WHERE job_id=$1 AND approval_version=$2 AND claim_token=$3 AND status='running' AND claim_until>clock_timestamp()), EXISTS(SELECT 1 FROM downstream_binding_intents WHERE approval_ref=$1 AND approval_version=$2 AND state='submitting' AND claim_mode='submit' AND claim_until>clock_timestamp())")
            .bind(&self.claim.job_id).bind(self.claim.version).bind(&self.claim.token).fetch_one(&self.pool).await.unwrap()
    }
}
impl BindingAdapter for GatedSimulation {
    async fn revalidate(&self, r: &BindingRequest) -> Result<(), SubmitError> {
        self.inner.revalidate(r).await
    }
    async fn list_page(&self, r: &BindingRequest, page: u32) -> Result<Page, SubmitError> {
        let result = self.inner.list_page(r, page).await;
        if self.case != Case::Finish {
            self.arm().await;
        }
        result
    }
    async fn read_channel(&self, id: &str, binding: &str) -> Result<ChannelSnapshot, SubmitError> {
        let result = self.inner.read_channel(id, binding).await;
        if self.case == Case::Finish {
            self.arm().await;
        }
        result
    }
    async fn create(
        &self,
        r: &BindingRequest,
        binding: &str,
    ) -> Result<Option<String>, SubmitError> {
        self.inner.create(r, binding).await
    }
    fn is_simulated(&self) -> bool {
        self.inner.is_simulated()
    }
}

async fn task_snapshot(pool: &PgPool, claim: &BindingTaskClaim) -> Value {
    sqlx::query_scalar(
        "SELECT to_jsonb(t) FROM intake_binding_tasks t WHERE job_id=$1 AND approval_version=$2",
    )
    .bind(&claim.job_id)
    .bind(claim.version)
    .fetch_one(pool)
    .await
    .unwrap()
}
async fn audit_count(pool: &PgPool, claim: &BindingTaskClaim, event: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM intake_approval_audit WHERE job_id=$1 AND approval_version=$2 AND event=$3")
        .bind(&claim.job_id).bind(claim.version).bind(event).fetch_one(pool).await.unwrap()
}

pub(super) async fn run(pool: &PgPool, queue: &BindingQueue, job: &str, case: Case) {
    configure(pool, case).await;
    let claim = queue.claim().await.unwrap().expect("正式审批生成工作片");
    assert_eq!(claim.job_id, job);
    assert_eq!(claim.version, 1);
    let before = task_snapshot(pool, &claim).await;
    let adapter = GatedSimulation {
        inner: DeterministicAdapter::new(Scenario::SuccessWithId),
        pool: pool.clone(),
        claim: claim.clone(),
        case,
        armed: AtomicBool::new(false),
        ready: Notify::new(),
        blocker: Mutex::new(None),
    };
    let outcome = if case.release() {
        // 不匹配令牌保持尽力成功语义，且不得改写当前工作片。
        let mut stale = claim.clone();
        stale.token = "not-the-current-claim".into();
        queue.release(&stale).await.unwrap();
        assert_eq!(before, task_snapshot(pool, &claim).await);
        adapter.arm().await;
        let (outcome, ()) = tokio::join!(queue.release(&claim), adapter.observe_and_release());
        outcome
    } else {
        let (outcome, ()) = tokio::join!(
            queue.process(&claim, &adapter),
            adapter.observe_and_release()
        );
        outcome
    };
    let after = task_snapshot(pool, &claim).await;
    if case.expires_task() {
        assert_eq!(after, before, "过期工作片不写状态、结果或领取信息");
        assert_eq!(audit_count(pool, &claim, "binding_result").await, 0);
        assert_eq!(audit_count(pool, &claim, "review").await, 0);
        if case.release() {
            outcome.unwrap();
        } else {
            assert!(matches!(outcome, Err(Error::Conflict)));
        }
    } else if case == Case::Control {
        outcome.unwrap();
        assert_eq!(after["status"], "succeeded");
        assert_eq!(audit_count(pool, &claim, "binding_result").await, 1);
    } else if case == Case::ReleaseLive {
        outcome.unwrap();
        assert_eq!(after["status"], "readback");
        assert_eq!(after["reason"], "worker_released");
        assert_eq!(after["attempts"], before["attempts"]);
        assert!(after["claim_token"].is_null());
    } else {
        // 原核心将过期意图拒绝为 StaleClaim，队列沿用 Unavailable 映射，不改状态。
        assert!(matches!(outcome, Err(Error::Unavailable)));
        assert_eq!(after, before);
        assert_eq!(audit_count(pool, &claim, "review").await, 0);
        assert_eq!(audit_count(pool, &claim, "binding_result").await, 0);
    }
    let created = u32::from(matches!(case, Case::Control | Case::Finish));
    assert_eq!(adapter.inner.calls().creates, created);
    assert_eq!(
        audit_count(pool, &claim, "submit_permitted").await,
        i64::from(created)
    );
    if case.release() {
        queue.release(&claim).await.unwrap();
        assert_eq!(after, task_snapshot(pool, &claim).await, "重复释放幂等");
        assert_eq!(audit_count(pool, &claim, "review").await, 0);
        assert_eq!(audit_count(pool, &claim, "binding_result").await, 0);
    }
}

macro_rules! contract {
    ($name:ident, $case:ident) => {
        #[tokio::test]
        async fn $name() {
            super::business_access_case(Some(Case::$case)).await;
        }
    };
}
contract!(submit_rechecks_task_after_its_row_lock_wait, TaskLock);
contract!(
    submit_rechecks_earlier_task_lease_after_intent_lock_wait,
    EarlierTaskIntentLock
);
contract!(submit_rechecks_intent_after_its_row_lock_wait, IntentLock);
contract!(submit_rolls_back_written_audit_when_task_expires, TaskAudit);
contract!(
    submit_rolls_back_written_audit_when_intent_expires,
    IntentAudit
);
contract!(
    finish_conflicts_without_writes_after_task_lock_expiry,
    Finish
);
contract!(release_is_noop_after_task_lock_expiry, Release);
contract!(
    release_current_claim_and_repeated_release_keep_semantics,
    ReleaseLive
);
contract!(
    submit_with_live_leases_after_lock_wait_is_confirmed,
    Control
);
