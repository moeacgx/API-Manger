#![cfg(feature = "postgres-integration")]
//! 真实候选 schema 合成夹具；本机只编译/列名，后续 Linux 隔离运行。
use api_manger_access::authorization::RequestIdentity;
use api_manger_ops_assistant::{
    Error as KnowledgeError, Id, Target,
    evidence::EvidenceRef,
    knowledge::{Change, Lesson, Reason, Status},
    store::{
        EvidenceAccess, HistoryRange, HumanCommand, KnowledgeEnrollment, KnowledgeStore, Operation,
        StoreClock, VerifiedEvidence, VerifiedSnapshot, Write,
    },
};
use api_server::knowledge_quality::{CatalogQuality, trusted_catalog_quality};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, postgres::PgPoolOptions};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicI32, AtomicUsize, Ordering},
};
use tower::ServiceExt;
const SELECTOR: &str = "11111111-1111-4111-8111-111111111111";
const SECOND: &str = "22222222-2222-4222-8222-222222222222";

#[derive(Default)]
struct HistoryFenceProbe {
    base_reads: AtomicUsize,
    history_reads: AtomicUsize,
    final_checks: AtomicUsize,
    checked_history: Mutex<Option<api_manger_ops_assistant::store::OperationHistory>>,
}
struct LateHistoryFence {
    probe: Arc<HistoryFenceProbe>,
    expire_during_final: bool,
}
impl VerifiedEvidence for LateHistoryFence {
    async fn lock_snapshot(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, KnowledgeError> {
        CatalogQuality.lock_snapshot(conn, target, access).await
    }
    async fn lock_consultation(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, KnowledgeError> {
        let snapshot = CatalogQuality
            .lock_consultation(conn, target, access)
            .await?;
        self.probe.base_reads.fetch_add(1, Ordering::SeqCst);
        Ok(snapshot)
    }
    async fn lock_consultation_operations(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        window: Option<api_manger_ops_assistant::store::OperationWindow>,
    ) -> Result<api_manger_ops_assistant::store::OperationHistory, KnowledgeError> {
        let history = CatalogQuality
            .lock_consultation_operations(conn, target, access, window)
            .await?;
        self.probe.history_reads.fetch_add(1, Ordering::SeqCst);
        let mut previous = self.probe.checked_history.lock().unwrap();
        if let Some(previous) = previous.as_ref() {
            assert_eq!(&history, previous, "两次附属读取必须核准同一历史及截止");
        }
        *previous = Some(history.clone());
        Ok(history)
    }
    async fn recheck_consultation(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, KnowledgeError> {
        assert_eq!(self.probe.base_reads.load(Ordering::SeqCst), 2);
        assert_eq!(self.probe.history_reads.load(Ordering::SeqCst), 2);
        self.probe.final_checks.fetch_add(1, Ordering::SeqCst);
        let until = self
            .probe
            .checked_history
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .valid_until_us;
        if let Some(until) = until {
            let now: i64 = sqlx::query_scalar(
                "SELECT floor(extract(epoch FROM clock_timestamp())*1000000)::bigint",
            )
            .fetch_one(&mut *conn)
            .await
            .unwrap();
            assert!(now < until, "进入基础最终证明时附属期限尚未到达");
            if self.expire_during_final {
                tokio::time::timeout(std::time::Duration::from_secs(4), async {
                    loop {
                        let reached: bool = sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp())*1000000)::bigint >= $1")
                            .bind(until).fetch_one(&mut *conn).await.unwrap();
                        if reached { break; }
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                }).await.expect("基础最后证明期间明确观测数据库时钟达到附属原截止");
            }
        } else {
            assert!(!self.expire_during_final);
        }
        let allowed = CatalogQuality
            .recheck_consultation(conn, target, access)
            .await?;
        assert!(
            allowed,
            "仅附属截止过期，基础披露及登记、质量版本必须仍有效"
        );
        Ok(allowed)
    }
}

async fn consultation_history_final_fence_contract(pool: &PgPool, user: &(i64, String)) {
    // 合成既有审计，仅用于确保直接仓储返回中有真实可核的历史记录。
    sqlx::query("INSERT INTO quality_audit(actor_id,plan_key,version,operation,resource_id) VALUES($1,'plan',1,'enqueue','operation')")
        .bind(user.0).execute(pool).await.unwrap();
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '3 minutes' WHERE token_digest=$1")
        .bind(format!("{:x}", Sha256::digest(&user.1))).execute(pool).await.unwrap();
    let identity = RequestIdentity::from_cookie(&user.1).unwrap();
    for scenario in ["active", "late-expiry", "not-authorized"] {
        sqlx::query("DELETE FROM ops_knowledge_quality_operation_grants WHERE selector=$1::text::uuid AND actor_id=$2")
            .bind(SELECTOR).bind(user.0).execute(pool).await.unwrap();
        if scenario != "not-authorized" {
            sqlx::query("INSERT INTO ops_knowledge_quality_operation_grants(selector,actor_id,purpose,enabled,expires_at) VALUES($1::text::uuid,$2,'disclose_quality_operations',true,clock_timestamp()+interval '2 seconds')")
                .bind(SELECTOR).bind(user.0).execute(pool).await.unwrap();
        }
        let before = history_fence_state(pool).await;
        let probe = Arc::new(HistoryFenceProbe::default());
        let store = KnowledgeStore::with_trusted_evidence(
            pool.clone(),
            LateHistoryFence {
                probe: probe.clone(),
                expire_during_final: scenario == "late-expiry",
            },
        );
        // 不借 HTTP 层的独立返回前检查；直接断言仓储出口。
        let result = store
            .consultation_with_operations(&identity, &CatalogQuality, &id(SELECTOR), None)
            .await;
        assert_eq!(probe.final_checks.load(Ordering::SeqCst), 1);
        let checked = probe.checked_history.lock().unwrap().clone().unwrap();
        if scenario == "late-expiry" {
            assert_eq!(checked.events.len(), 1);
            assert_eq!(result.unwrap_err(), KnowledgeError::Forbidden);
        } else {
            let (_, history, _) = result.unwrap();
            assert_eq!(history, checked, "保留原窗口、记录与截止，不续期或重读替换");
            if scenario == "active" {
                assert_eq!(
                    history.status,
                    api_manger_ops_assistant::store::OperationHistoryStatus::Available
                );
                assert_eq!(history.events.len(), 1);
                assert!(history.valid_until_us.is_some());
            } else {
                assert_eq!(
                    history.status,
                    api_manger_ops_assistant::store::OperationHistoryStatus::NotAuthorized
                );
                assert_eq!(history.valid_until_us, None);
                assert!(history.events.is_empty());
            }
        }
        assert_eq!(
            history_fence_state(pool).await,
            before,
            "咨询不续活动、不写审计、许可或业务数据"
        );
    }
}

async fn history_fence_state(pool: &PgPool) -> Vec<Value> {
    let mut state = disclosure_state(pool).await;
    for table in ["quality_audit", "ops_knowledge_quality_operation_grants"] {
        state.push(sqlx::query_scalar::<_, Value>(&format!(
            "SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text),'[]'::jsonb) FROM {table} t"
        )).fetch_one(pool).await.unwrap());
    }
    state
}

// 第二次时钟读取发生在最终快照相等比较之后；固定数据库期限是明确门限。
struct CommandClock {
    calls: AtomicUsize,
    deadline: chrono::DateTime<chrono::Utc>,
    wait: bool,
}
impl StoreClock for CommandClock {
    async fn now(&self, conn: &mut PgConnection) -> Result<u64, KnowledgeError> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 1 && self.wait {
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                loop {
                    let expired: bool = sqlx::query_scalar("SELECT clock_timestamp()>=$1")
                        .bind(self.deadline)
                        .fetch_one(&mut *conn)
                        .await
                        .unwrap();
                    if expired {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("最终快照通过后数据库时钟必须到达固定期限");
        }
        let now: i64 =
            sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
                .fetch_one(conn)
                .await
                .map_err(|_| KnowledgeError::Unavailable)?;
        Ok(now as u64)
    }
}
struct CommandEvidence {
    snapshots: Arc<AtomicUsize>,
    historical: Arc<AtomicUsize>,
    final_checks: Arc<AtomicUsize>,
    unavailable: bool,
}
impl VerifiedEvidence for CommandEvidence {
    async fn lock_snapshot(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, KnowledgeError> {
        let result = CatalogQuality.lock_snapshot(conn, target, access).await?;
        self.snapshots.fetch_add(1, Ordering::SeqCst);
        Ok(result)
    }
    async fn lock_historical_use(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        refs: &[EvidenceRef],
    ) -> Result<bool, KnowledgeError> {
        let allowed = CatalogQuality
            .lock_historical_use(conn, target, access, refs)
            .await?;
        assert!(allowed, "初次旧引用 rollback 许可必须有效");
        self.historical.fetch_add(1, Ordering::SeqCst);
        Ok(allowed)
    }
    async fn recheck_human_use(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, KnowledgeError> {
        self.final_checks.fetch_add(1, Ordering::SeqCst);
        assert_eq!(self.snapshots.load(Ordering::SeqCst), 2);
        if self.unavailable {
            return Err(KnowledgeError::Unavailable);
        }
        CatalogQuality.recheck_human_use(conn, target, access).await
    }
}
struct CommandEnrollment {
    calls: AtomicUsize,
    remap: bool,
}
impl KnowledgeEnrollment for CommandEnrollment {
    async fn lock_target(
        &self,
        conn: &mut PgConnection,
        identity: &RequestIdentity,
        selector: &Id,
    ) -> Result<Target, KnowledgeError> {
        assert_eq!(selector.as_str(), SELECTOR);
        let mut value = CatalogQuality.lock_target(conn, identity, selector).await?;
        if self.calls.fetch_add(1, Ordering::SeqCst) > 0 && self.remap {
            value.model = Id::new("changed-model").unwrap();
        }
        Ok(value)
    }
}

#[tokio::test]
async fn human_commands_recheck_registration_actions_use_and_rollback_after_final_snapshot() {
    run_contract(false, false, true, false).await;
}

struct ConsultationClock {
    deadline: chrono::DateTime<chrono::Utc>,
    wait: bool,
    base_reads: Arc<AtomicUsize>,
    history_reads: Arc<AtomicUsize>,
    expected_base_reads: usize,
    expected_history_reads: usize,
}
impl StoreClock for ConsultationClock {
    async fn now(&self, conn: &mut PgConnection) -> Result<u64, KnowledgeError> {
        assert_eq!(
            self.base_reads.load(Ordering::SeqCst),
            self.expected_base_reads
        );
        assert_eq!(
            self.history_reads.load(Ordering::SeqCst),
            self.expected_history_reads
        );
        if self.wait {
            tokio::time::timeout(std::time::Duration::from_secs(4), async {
                loop {
                    let reached: bool = sqlx::query_scalar("SELECT clock_timestamp()>=$1")
                        .bind(self.deadline)
                        .fetch_one(&mut *conn)
                        .await
                        .unwrap();
                    if reached {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("咨询来源读取之后观测数据库时钟达到期限");
        }
        let now: i64 =
            sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
                .fetch_one(conn)
                .await
                .map_err(|_| KnowledgeError::Unavailable)?;
        Ok(now as u64)
    }
}
struct ConsultationEvidence {
    base_reads: Arc<AtomicUsize>,
    history_reads: Arc<AtomicUsize>,
    final_checks: Arc<AtomicUsize>,
    final_deadline: chrono::DateTime<chrono::Utc>,
    wait_before_final: bool,
}
impl VerifiedEvidence for ConsultationEvidence {
    async fn lock_consultation(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, KnowledgeError> {
        let result = CatalogQuality
            .lock_consultation(conn, target, access)
            .await?;
        self.base_reads.fetch_add(1, Ordering::SeqCst);
        Ok(result)
    }
    async fn lock_consultation_operations(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        window: Option<api_manger_ops_assistant::store::OperationWindow>,
    ) -> Result<api_manger_ops_assistant::store::OperationHistory, KnowledgeError> {
        let result = CatalogQuality
            .lock_consultation_operations(conn, target, access, window)
            .await?;
        assert_eq!(
            result.valid_until_us, None,
            "无附属历史许可不得给基础来源续期或伪造截止时间"
        );
        self.history_reads.fetch_add(1, Ordering::SeqCst);
        Ok(result)
    }
    async fn recheck_consultation(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, KnowledgeError> {
        self.final_checks.fetch_add(1, Ordering::SeqCst);
        assert!(self.base_reads.load(Ordering::SeqCst) >= 1);
        if self.wait_before_final {
            tokio::time::timeout(std::time::Duration::from_secs(4), async {
                loop {
                    let reached: bool = sqlx::query_scalar("SELECT clock_timestamp()>=$1")
                        .bind(self.final_deadline)
                        .fetch_one(&mut *conn)
                        .await
                        .unwrap();
                    if reached {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("最终登记与 Read 通过后，来源证明前等待数据库 activation 期限");
        }
        CatalogQuality
            .recheck_consultation(conn, target, access)
            .await
    }
    async fn lock_snapshot(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, KnowledgeError> {
        CatalogQuality.lock_snapshot(conn, target, access).await
    }
}

#[tokio::test]
async fn consultation_rechecks_base_disclosure_activation_and_quality_expiry_at_commit_gate() {
    run_contract(false, false, false, true).await;
}

async fn consultation_final_disclosure_contract(pool: &PgPool, user: &(i64, String)) {
    let identity = RequestIdentity::from_cookie(&user.1).unwrap();
    let digest = format!("{:x}", Sha256::digest(&user.1));
    let original_snapshot: Value = sqlx::query_scalar(
        "SELECT snapshot FROM quality_target_versions WHERE line_id='line' AND version=1",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let original_expiry: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(original_snapshot["expires_at"].clone()).unwrap();
    for with_operations in [false, true] {
        for scenario in ["active", "disclose", "activation", "target-expiry"] {
            // 附属操作历史 grant 缺失，确保 valid_until_us 为空，验证基础证据独立门禁。
            sqlx::query("DELETE FROM ops_knowledge_quality_operation_grants WHERE selector=$1::text::uuid AND actor_id=$2")
                .bind(SELECTOR).bind(user.0).execute(pool).await.unwrap();
            let deadline: chrono::DateTime<chrono::Utc> =
                sqlx::query_scalar("SELECT clock_timestamp()+interval '2 seconds'")
                    .fetch_one(pool)
                    .await
                    .unwrap();
            let later = deadline + chrono::Duration::hours(1);
            let disclosed_until = if scenario == "disclose" {
                deadline
            } else {
                later
            };
            sqlx::query("UPDATE ops_knowledge_quality_grants SET enabled=true,expires_at=$1 WHERE selector=$2::text::uuid AND actor_id=$3 AND purpose='disclose'")
                .bind(disclosed_until).bind(SELECTOR).bind(user.0).execute(pool).await.unwrap();
            sqlx::query("UPDATE ops_knowledge_catalog_activation SET enabled=true,expires_at=$1 WHERE selector=$2::text::uuid")
                .bind(if scenario == "activation" { deadline } else { later }).bind(SELECTOR)
                .execute(pool).await.unwrap();
            let target_expiry = if scenario == "target-expiry" {
                deadline
            } else {
                later
            };
            let frozen = if scenario == "target-expiry" {
                let mut value = original_snapshot.clone();
                value["expires_at"] = serde_json::to_value(target_expiry).unwrap();
                value
            } else {
                original_snapshot.clone()
            };
            sqlx::query("UPDATE quality_target_versions SET expires_at=$1,snapshot=$2 WHERE line_id='line' AND version=1")
                .bind(target_expiry).bind(&frozen).execute(pool).await.unwrap();
            sqlx::query("UPDATE quality_jobs SET snapshot=$1 WHERE id='job'")
                .bind(&frozen)
                .execute(pool)
                .await
                .unwrap();
            sqlx::query("UPDATE access_sessions SET created_at=clock_timestamp(),last_seen_at=clock_timestamp()-interval '3 minutes' WHERE token_digest=$1")
                .bind(&digest).execute(pool).await.unwrap();
            let before = disclosure_state(pool).await;
            let base_reads = Arc::new(AtomicUsize::new(0));
            let history_reads = Arc::new(AtomicUsize::new(0));
            let final_checks = Arc::new(AtomicUsize::new(0));
            let store = KnowledgeStore::with_trusted_ports(
                pool.clone(),
                ConsultationEvidence {
                    base_reads: base_reads.clone(),
                    history_reads: history_reads.clone(),
                    final_checks: final_checks.clone(),
                    final_deadline: deadline,
                    wait_before_final: scenario == "activation",
                },
                ConsultationClock {
                    deadline,
                    wait: !matches!(scenario, "active" | "activation"),
                    base_reads: base_reads.clone(),
                    history_reads: history_reads.clone(),
                    expected_base_reads: if with_operations { 2 } else { 1 },
                    expected_history_reads: if with_operations { 2 } else { 0 },
                },
            );
            let result = if with_operations {
                store
                    .consultation_with_operations(
                        &identity,
                        &CatalogQuality,
                        &Id::new(SELECTOR).unwrap(),
                        None,
                    )
                    .await
                    .map(|(snapshot, history, now)| {
                        assert_eq!(history.valid_until_us, None);
                        assert_eq!(
                            history.status,
                            api_manger_ops_assistant::store::OperationHistoryStatus::NotAuthorized
                        );
                        (snapshot, now)
                    })
            } else {
                store
                    .consultation(&identity, &CatalogQuality, &Id::new(SELECTOR).unwrap())
                    .await
            };
            assert_eq!(
                base_reads.load(Ordering::SeqCst),
                if with_operations { 2 } else { 1 }
            );
            assert_eq!(
                history_reads.load(Ordering::SeqCst),
                if with_operations { 2 } else { 0 }
            );
            assert_eq!(final_checks.load(Ordering::SeqCst), 1);
            if scenario == "active" {
                let (snapshot, _) = result.expect("有效基础披露许可");
                assert_eq!(snapshot.snapshot.target, target(1));
            } else {
                assert_eq!(
                    result.unwrap_err(),
                    KnowledgeError::Forbidden,
                    "{with_operations}/{scenario}"
                );
                assert_eq!(
                    disclosure_state(pool).await,
                    before,
                    "拒绝咨询不刷新活动、不写审计或业务数据"
                );
            }
            // 恢复冻结基准，使下一场景仍逐字节绑定原登记的质量版本。
            sqlx::query("UPDATE quality_target_versions SET expires_at=$1,snapshot=$2 WHERE line_id='line' AND version=1")
                .bind(original_expiry).bind(&original_snapshot).execute(pool).await.unwrap();
            sqlx::query("UPDATE quality_jobs SET snapshot=$1 WHERE id='job'")
                .bind(&original_snapshot)
                .execute(pool)
                .await
                .unwrap();
        }
    }
}

async fn human_command_final_contract(
    pool: &PgPool,
    app: &Router,
    user: &(i64, String),
    instance: i64,
) {
    assert_eq!(
        call(
            app,
            &user.1,
            SELECTOR,
            "rollback-final",
            "POST",
            "revisions",
            Some(append(0))
        )
        .await
        .0,
        StatusCode::OK
    );
    let digest = format!("{:x}", Sha256::digest(&user.1));
    for rollback in [false, true] {
        for scenario in [
            "active",
            "registration",
            "action",
            "edit",
            "use",
            "rollback-source",
            "session",
            "remap",
            "unavailable",
        ] {
            if !rollback && matches!(scenario, "edit" | "rollback-source") {
                continue;
            }
            // 每次恢复合成资格后再取快照；失败必须连新条目与活动一起回滚。
            let deadline: chrono::DateTime<chrono::Utc> =
                sqlx::query_scalar("SELECT clock_timestamp()+interval '1 second'")
                    .fetch_one(pool)
                    .await
                    .unwrap();
            let future = deadline + chrono::Duration::hours(1);
            sqlx::query("UPDATE ops_knowledge_catalog_activation SET enabled=true,expires_at=$1")
                .bind(if scenario == "registration" {
                    deadline
                } else {
                    future
                })
                .execute(pool)
                .await
                .unwrap();
            sqlx::query(
                "UPDATE ops_knowledge_grants SET enabled=true,expires_at=$1 WHERE actor_id=$2",
            )
            .bind(future)
            .bind(user.0)
            .execute(pool)
            .await
            .unwrap();
            if matches!(scenario, "action" | "edit") {
                let action = if scenario == "edit" {
                    "edit"
                } else if rollback {
                    "rollback"
                } else {
                    "confirm"
                };
                sqlx::query(
                    "UPDATE ops_knowledge_grants SET expires_at=$1 WHERE actor_id=$2 AND action=$3",
                )
                .bind(deadline)
                .bind(user.0)
                .bind(action)
                .execute(pool)
                .await
                .unwrap();
            }
            sqlx::query("UPDATE ops_knowledge_quality_grants SET enabled=true,expires_at=$1 WHERE actor_id=$2")
                .bind(future).bind(user.0).execute(pool).await.unwrap();
            // disclose 无效仍允许有 use/rollback 的命令，不能借披露许可替代写入用途。
            sqlx::query("UPDATE ops_knowledge_quality_grants SET enabled=false WHERE actor_id=$1 AND purpose='disclose'")
                .bind(user.0).execute(pool).await.unwrap();
            if matches!(scenario, "use" | "rollback-source") {
                sqlx::query("UPDATE ops_knowledge_quality_grants SET expires_at=$1 WHERE actor_id=$2 AND purpose=$3")
                    .bind(deadline).bind(user.0).bind(if scenario == "use" { "use" } else { "rollback" }).execute(pool).await.unwrap();
            }
            sqlx::query("UPDATE access_sessions SET created_at=clock_timestamp(),last_seen_at=$1 WHERE token_digest=$2")
                .bind(if scenario == "session" { deadline - chrono::Duration::minutes(30) } else { deadline - chrono::Duration::minutes(3) })
                .bind(&digest).execute(pool).await.unwrap();
            let before = disclosure_state(pool).await;
            let snapshots = Arc::new(AtomicUsize::new(0));
            let historical = Arc::new(AtomicUsize::new(0));
            let final_checks = Arc::new(AtomicUsize::new(0));
            let store = KnowledgeStore::with_trusted_ports(
                pool.clone(),
                CommandEvidence {
                    snapshots: snapshots.clone(),
                    historical: historical.clone(),
                    final_checks: final_checks.clone(),
                    unavailable: scenario == "unavailable",
                },
                CommandClock {
                    calls: AtomicUsize::new(0),
                    deadline,
                    wait: !matches!(scenario, "active" | "remap" | "unavailable"),
                },
            );
            let identity = RequestIdentity::from_cookie(&user.1).unwrap();
            let head: i64 = if rollback {
                sqlx::query_scalar(
                    "SELECT head FROM ops_knowledge_entries WHERE id='rollback-final'",
                )
                .fetch_one(pool)
                .await
                .unwrap()
            } else {
                0
            };
            let operation = if rollback {
                Operation::Rollback { source: 1 }
            } else {
                Operation::Append(Change {
                    lesson: Lesson::ReviewQuality,
                    status: Status::Reviewed,
                    reason: Reason::UserConfirmation,
                })
            };
            let result = store
                .command_enrolled(
                    &identity,
                    &CommandEnrollment {
                        calls: AtomicUsize::new(0),
                        remap: scenario == "remap",
                    },
                    &Id::new(SELECTOR).unwrap(),
                    HumanCommand {
                        id: Id::new(if rollback { "rollback-final" } else { scenario }).unwrap(),
                        expected_head: head as u64,
                        operation,
                    },
                )
                .await;
            assert_eq!(
                snapshots.load(Ordering::SeqCst),
                2,
                "初次许可及最终快照都已通过：{scenario}"
            );
            assert_eq!(historical.load(Ordering::SeqCst), usize::from(rollback));
            if scenario == "active" {
                assert_eq!(result.unwrap().number, head as u64 + 1);
                assert_eq!(final_checks.load(Ordering::SeqCst), 1);
            } else {
                let expected = match scenario {
                    "session" => KnowledgeError::Unauthenticated,
                    "unavailable" => KnowledgeError::Unavailable,
                    _ => KnowledgeError::Forbidden,
                };
                assert_eq!(result.unwrap_err(), expected, "{rollback}/{scenario}");
                assert_eq!(
                    final_checks.load(Ordering::SeqCst),
                    usize::from(matches!(
                        scenario,
                        "use" | "rollback-source" | "unavailable"
                    ))
                );
                assert_eq!(
                    disclosure_state(pool).await,
                    before,
                    "拒绝后修订、头、新条目、审计、活动均回滚"
                );
            }
        }
    }
    // 内部显式目标写入仍不要求 selector，使用相同人类最终来源门禁。
    let store = KnowledgeStore::with_trusted_evidence(pool.clone(), CatalogQuality);
    let identity = RequestIdentity::from_cookie(&user.1).unwrap();
    let write = || Write {
        id: Id::new("internal-final").unwrap(),
        target: target(instance),
        expected_head: 0,
        expected_business_version: 1,
        expected_evidence_version: 1,
        operation: Operation::Append(Change {
            lesson: Lesson::ReviewQuality,
            status: Status::Reviewed,
            reason: Reason::UserConfirmation,
        }),
    };
    assert_eq!(
        store.write_human(&identity, write()).await.unwrap().number,
        1
    );
    let before = disclosure_state(pool).await;
    assert_eq!(
        store.write_human(&identity, write()).await.unwrap_err(),
        KnowledgeError::Conflict
    );
    assert_eq!(disclosure_state(pool).await, before);
}

#[derive(Default)]
struct DisclosureProbe {
    calls: AtomicUsize,
    visible: AtomicUsize,
    final_checks: AtomicUsize,
    pid: AtomicI32,
}
struct LateCatalogDisclosure {
    probe: Arc<DisclosureProbe>,
    barrier: Option<i32>,
}
impl VerifiedEvidence for LateCatalogDisclosure {
    async fn lock_snapshot(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, KnowledgeError> {
        CatalogQuality.lock_snapshot(conn, target, access).await
    }
    async fn lock_disclosure(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        refs: &[EvidenceRef],
    ) -> Result<bool, KnowledgeError> {
        let call = self.probe.calls.fetch_add(1, Ordering::SeqCst);
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *conn)
            .await
            .map_err(|_| KnowledgeError::Unavailable)?;
        if call == 0 {
            self.probe.pid.store(pid, Ordering::SeqCst);
        } else {
            assert_eq!(self.probe.pid.load(Ordering::SeqCst), pid);
            if let Some(barrier) = self.barrier {
                // 只模拟第二条来源的晚一步等待；授权与旧引用核验仍委托正式适配器。
                sqlx::query("SELECT pg_advisory_xact_lock(20261220,$1)")
                    .bind(barrier)
                    .execute(&mut *conn)
                    .await
                    .map_err(|_| KnowledgeError::Unavailable)?;
            }
        }
        let visible = CatalogQuality
            .lock_disclosure(conn, target, access, refs)
            .await?;
        if visible {
            self.probe.visible.fetch_add(1, Ordering::SeqCst);
        }
        Ok(visible)
    }
    async fn recheck_history_disclosure(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, KnowledgeError> {
        self.probe.final_checks.fetch_add(1, Ordering::SeqCst);
        assert_eq!(self.probe.calls.load(Ordering::SeqCst), 2);
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *conn)
            .await
            .map_err(|_| KnowledgeError::Unavailable)?;
        assert_eq!(self.probe.pid.load(Ordering::SeqCst), pid);
        CatalogQuality
            .recheck_history_disclosure(conn, target, access)
            .await
    }
}

async fn disclosure_state(pool: &PgPool) -> Vec<Value> {
    let mut values = Vec::new();
    for table in [
        "ops_knowledge_entries",
        "ops_knowledge_revisions",
        "ops_knowledge_audit",
        "ops_knowledge_quality_grants",
        "ops_knowledge_catalog_activation",
        "access_sessions",
        "access_business_audit",
        "quality_requests",
        "quality_jobs",
    ] {
        values.push(sqlx::query_scalar::<_, Value>(&format!(
            "SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text),'[]'::jsonb) FROM {table} t"
        )).fetch_one(pool).await.unwrap());
    }
    values
}

async fn history_page_disclosure_contract(
    pool: &PgPool,
    observer: &PgPool,
    app: &Router,
    user: &(i64, String),
    instance: i64,
) {
    for (action, body) in [
        ("revisions", append(0)),
        ("rollback", json!({"expected_head":1,"source":1})),
    ] {
        assert_eq!(
            call(
                app,
                &user.1,
                SELECTOR,
                "page-disclosure",
                "POST",
                action,
                Some(body)
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    // 原始材料不做 SQL 改写；两种历史入口都必须绑定同一目标、操作者与正式披露许可。
    for enrolled in [true, false] {
        for scenario in [
            "active",
            "late-expiry",
            "disabled",
            "missing",
            "already-expired",
            "empty",
        ] {
            let mut locker = observer.begin().await.unwrap();
            let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *locker)
                .await
                .unwrap();
            let wait = matches!(scenario, "active" | "late-expiry");
            if wait {
                sqlx::query("SELECT pg_advisory_xact_lock(20261220,$1)")
                    .bind(blocker)
                    .execute(&mut *locker)
                    .await
                    .unwrap();
            }
            let deadline: chrono::DateTime<chrono::Utc> =
                sqlx::query_scalar("SELECT clock_timestamp()+interval '1 second'")
                    .fetch_one(observer)
                    .await
                    .unwrap();
            let until = match scenario {
                "late-expiry" => deadline,
                "already-expired" => deadline - chrono::Duration::hours(1),
                _ => deadline + chrono::Duration::hours(1),
            };
            sqlx::query("INSERT INTO ops_knowledge_quality_grants(selector,actor_id,purpose,enabled,expires_at) VALUES($1::text::uuid,$2,'disclose',$3,$4) ON CONFLICT(selector,actor_id,purpose) DO UPDATE SET enabled=EXCLUDED.enabled,expires_at=EXCLUDED.expires_at")
                .bind(SELECTOR).bind(user.0).bind(scenario != "disabled").bind(until)
                .execute(pool).await.unwrap();
            if scenario == "missing" {
                sqlx::query("DELETE FROM ops_knowledge_quality_grants WHERE selector=$1::text::uuid AND actor_id=$2 AND purpose='disclose'")
                    .bind(SELECTOR).bind(user.0).execute(pool).await.unwrap();
            }
            let before = disclosure_state(pool).await;
            let probe = Arc::new(DisclosureProbe::default());
            let store = KnowledgeStore::with_trusted_evidence(
                pool.clone(),
                LateCatalogDisclosure {
                    probe: probe.clone(),
                    barrier: wait.then_some(blocker),
                },
            );
            let identity = RequestIdentity::from_cookie(&user.1).unwrap();
            let request = tokio::spawn(async move {
                let range = HistoryRange {
                    after: if scenario == "empty" { 2 } else { 0 },
                    through: Some(2),
                    limit: 2,
                };
                if enrolled {
                    store
                        .history_enrolled(
                            &identity,
                            &CatalogQuality,
                            &Id::new(SELECTOR).unwrap(),
                            &Id::new("page-disclosure").unwrap(),
                            range,
                        )
                        .await
                } else {
                    store
                        .history(
                            &identity,
                            &Id::new("page-disclosure").unwrap(),
                            &target(instance),
                            range.after,
                            range.through,
                            range.limit,
                        )
                        .await
                }
            });
            if wait {
                tokio::time::timeout(std::time::Duration::from_secs(2), async {
                    loop {
                        let blocked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND $2=ANY(pg_blocking_pids(pid)))")
                            .bind(probe.pid.load(Ordering::SeqCst)).bind(blocker)
                            .fetch_one(observer).await.unwrap();
                        if blocked { break; }
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                }).await.expect("精确请求 PID 必须在第二条来源等待");
                assert_eq!(probe.calls.load(Ordering::SeqCst), 2);
                assert_eq!(
                    probe.visible.load(Ordering::SeqCst),
                    1,
                    "第一条真实来源及许可已验证可见"
                );
                assert_eq!(probe.final_checks.load(Ordering::SeqCst), 0);
                if scenario == "late-expiry" {
                    tokio::time::timeout(std::time::Duration::from_secs(2), async {
                        loop {
                            let expired: bool = sqlx::query_scalar("SELECT clock_timestamp()>=$1")
                                .bind(deadline)
                                .fetch_one(observer)
                                .await
                                .unwrap();
                            if expired {
                                break;
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                        }
                    })
                    .await
                    .expect("数据库时钟到达 disclose 固定期限");
                }
            }
            locker.rollback().await.unwrap();
            let page = tokio::time::timeout(std::time::Duration::from_secs(5), request)
                .await
                .expect("释放屏障后历史请求结束")
                .unwrap()
                .unwrap();
            assert_eq!((page.head, page.through), (2, 2));
            assert_eq!(
                page.revisions.len(),
                if scenario == "empty" { 0 } else { 2 }
            );
            assert_eq!(
                probe.calls.load(Ordering::SeqCst),
                if scenario == "empty" { 0 } else { 2 }
            );
            assert_eq!(probe.final_checks.load(Ordering::SeqCst), usize::from(wait));
            for revision in &page.revisions {
                assert_eq!(
                    revision.details.is_some(),
                    scenario == "active",
                    "{enrolled}/{scenario}"
                );
                let value = serde_json::to_value(revision).unwrap();
                assert_eq!(value.as_object().unwrap().len(), 4);
                if scenario != "active" {
                    assert!(value["details"].is_null());
                }
            }
            assert_eq!(
                disclosure_state(pool).await,
                before,
                "历史不续会话、不改许可、不写材料或审计"
            );
        }
    }
}

fn target(instance: i64) -> Target {
    Target {
        instance: Id::new(&instance.to_string()).unwrap(),
        channel: Id::new(&format!("catalog-trial:{SELECTOR}")).unwrap(),
        group: Id::new(&format!("catalog-group:{SELECTOR}")).unwrap(),
        model: Id::new(&format!("catalog-model:{SELECTOR}")).unwrap(),
    }
}
async fn call(
    app: &Router,
    token: &str,
    selector: &str,
    entry: &str,
    method: &str,
    action: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(format!("/api/v1/ops/knowledge/{selector}/{entry}/{action}"))
                .header("origin", "https://localhost")
                .header("cookie", format!("__Host-api_manger_session={token}"))
                .header("content-type", "application/json")
                .body(
                    body.map(|v| Body::from(v.to_string()))
                        .unwrap_or_else(Body::empty),
                )
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let value =
        serde_json::from_slice(&to_bytes(response.into_body(), 262144).await.unwrap()).unwrap();
    (status, value)
}
fn append(head: u64) -> Value {
    json!({"expected_head":head,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"})
}
async fn counts(pool: &PgPool) -> (i64, i64, i64, i64) {
    sqlx::query_as("SELECT (SELECT count(*) FROM ops_knowledge_revisions),(SELECT count(*) FROM ops_knowledge_audit),(SELECT count(*) FROM quality_requests),(SELECT count(*) FROM quality_jobs)")
        .fetch_one(pool).await.unwrap()
}
#[tokio::test]
async fn registered_quality_schema_permissions_history_and_fences() {
    run_contract(false, false, false, false).await;
}
#[tokio::test]
async fn catalog_history_page_rechecks_disclose_after_late_wait() {
    run_contract(true, false, false, false).await;
}
#[tokio::test]
async fn installed_read_only_catalog_reads_disclosure_revocation_and_no_command_writes() {
    run_contract(false, true, false, false).await;
}
async fn run_contract(
    disclosure_only: bool,
    read_only: bool,
    command_only: bool,
    consultation_only: bool,
) {
    assert!(
        cfg!(target_os = "linux") && std::env::var_os("CI").is_some(),
        "仅后续 Linux 隔离运行"
    );
    let root = PgPoolOptions::new()
        .max_connections(2)
        .connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let schema = format!(
        "knowledge_registered_{}",
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    );
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&root)
        .await
        .unwrap();
    let options = root
        .connect_options()
        .as_ref()
        .clone()
        .options([("search_path", schema.as_str())]);
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .connect_with(options)
        .await
        .unwrap();
    let options2 = root
        .connect_options()
        .as_ref()
        .clone()
        .options([("search_path", schema.as_str())]);
    let pool2 = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options2)
        .await
        .unwrap();
    let p = pool.clone();
    let p2 = pool2.clone();
    let mut handle = tokio::spawn(async move {
        contract(
            &p,
            &p2,
            disclosure_only,
            read_only,
            command_only,
            consultation_only,
        )
        .await
    });
    let result = tokio::time::timeout(std::time::Duration::from_secs(50), &mut handle).await;
    if result.is_err() {
        handle.abort();
        let _ = handle.await;
    };
    pool2.close().await;
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await
        .unwrap();
    root.close().await;
    result.expect("最多50秒").expect("合成 schema 合同");
}
async fn contract(
    pool: &PgPool,
    second_pool: &PgPool,
    disclosure_only: bool,
    read_only: bool,
    command_only: bool,
    consultation_only: bool,
) {
    sqlx::migrate!("../../migrations").run(pool).await.unwrap();
    sqlx::migrate!("../../migrations").run(pool).await.unwrap();
    let mut users = Vec::new();
    for (login, ch) in [("allowed", 'a'), ("restricted", 'b')] {
        let id:i64=sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) VALUES($1,'synthetic-not-a-secret','administrator') RETURNING id").bind(login).fetch_one(pool).await.unwrap();
        let token = ch.to_string().repeat(64);
        sqlx::query(
            "INSERT INTO access_sessions(token_digest,actor_id,session_version) VALUES($1,$2,1)",
        )
        .bind(format!("{:x}", Sha256::digest(&token)))
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
        users.push((id, token));
    }
    let instance: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('same-name') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let other: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('same-name') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    for (key, i) in [("access-a", instance), ("access-b", other)] {
        sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
            .bind(key)
            .bind(i)
            .execute(pool)
            .await
            .unwrap();
    }
    for (user, _) in &users {
        sqlx::query(
            "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')",
        )
        .bind(user)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::raw_sql("INSERT INTO catalog_sites(id,name,entry_url,collected,authorization_state) VALUES('site','synthetic','https://fixture.invalid',true,'authorized'); INSERT INTO catalog_groups(id,site_id,upstream_key,name,listed) VALUES('group','site','exact','synthetic',true); INSERT INTO catalog_lines(id,group_id,model_key,model_name,listed) VALUES('line','group','vendor/model.v1','synthetic',true); INSERT INTO catalog_quotes(id,line_id,nominal_multiplier,already_effective,currency,billing_unit,checked_at,valid_until,rank_multiplier,rank_ready) VALUES('quote','line',1,true,'CNY','token_reference',clock_timestamp()-interval '1 minute',clock_timestamp()+interval '1 hour',1,true); UPDATE catalog_lines SET current_quote_id='quote' WHERE id='line';").execute(pool).await.unwrap();
    let ct: i64 = sqlx::query_scalar(
        "INSERT INTO access_credential_targets(instance_id) VALUES($1) RETURNING id",
    )
    .bind(instance)
    .fetch_one(pool)
    .await
    .unwrap();
    let credential:i64=sqlx::query_scalar("INSERT INTO access_credentials(instance_id,target_id,purpose,version,key_version,nonce,ciphertext) VALUES($1,$2,'model_test',1,1,decode(repeat('00',12),'hex'),decode(repeat('00',17),'hex')) RETURNING id").bind(instance).bind(ct).fetch_one(pool).await.unwrap();
    sqlx::query(
        "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')",
    )
    .bind(users[0].0)
    .bind(instance)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO access_credential_grants(actor_id,instance_id,target_id,purpose) VALUES($1,$2,$3,'model_test')").bind(users[0].0).bind(instance).bind(ct).execute(pool).await.unwrap();
    let now = chrono::Utc::now().timestamp();
    let binding = json!({"line_id":"line","group_id":"group","request_model":"vendor/model.v1","expected_model":"canonical/model.v1","mapping_version":"v1"});
    let snapshot = json!({"binding":binding,"site_id":"site","site_version":1,"line_version":1,"classification_version":1,"authorization_version":1,"quote_id":"quote","registration_version":1,"instance_id":instance,"upstream_target_id":ct,"credential_id":credential,"credential_version":1,"source":"authorized_trial","authorized":true,"periodic_allowed":false,"validator_configured":true,"credential_ready":true,"request_token_ceiling":4096,"request_cost_micros_cny":1,"billing_version":"synthetic-v1","expires_at":chrono::DateTime::from_timestamp(now+3600,0).unwrap()});
    let spec = json!({"name":"synthetic-quality","enabled":true,"selections":[{"line_id":"line","group_id":"group","checks":[{"kind":"availability","required":true,"samples":20,"minimum_samples":20}]}],"rounds":1,"interval_seconds":1,"minimum_observation_seconds":0,"sample_observation_ms":0,"periodic_seconds":null,"maximum_concurrency":1,"round_requests":20,"round_timeout_seconds":5,"request_timeout_seconds":1,"line_budget":{"requests":100,"tokens":10000,"cost_micros_cny":100},"plan_budget":{"requests":100,"tokens":10000,"cost_micros_cny":100},"cache_policy":null});
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO quality_targets(line_id,current_version) VALUES('line',1)")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO quality_target_versions(line_id,version,instance_id,snapshot,expires_at) VALUES('line',1,$1,$2,to_timestamp($3))").bind(instance).bind(&snapshot).bind(now+3600).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO quality_plans(key,current_version,owner_id) VALUES('plan',1,$1)")
        .bind(users[0].0)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO quality_plan_versions(plan_key,version,spec) VALUES('plan',1,$1)")
        .bind(&spec)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO quality_plan_scopes(plan_key,version,line_id,instance_id) VALUES('plan',1,'line',$1)").bind(instance).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    sqlx::query("INSERT INTO quality_operations(id,plan_key,plan_version,operation_key,actor_id,periodic) VALUES('operation','plan',1,'synthetic-operation',$1,false)").bind(users[0].0).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO quality_jobs(id,operation_id,plan_key,plan_version,line_id,target_version,snapshot,status,reason,round) VALUES('job','operation','plan',1,'line',1,$1,'completed','rounds_completed',2)").bind(&snapshot).execute(pool).await.unwrap();
    let start = ((now - 4) * 1000) as u64;
    let end = ((now - 1) * 1000) as u64;
    let facts = json!({"binding":binding,"source":"authorized_trial","plan_key":"plan","plan_version":"1","round":1,"started_at_ms":start,"ended_at_ms":end,"outcome":"passed","checks":[{"kind":"availability","required":true,"outcome":"passed","samples":(0..20).map(|i|json!({"sample_id":format!("Availability-{i:02}"),"request_attempted":true,"request_started_at_ms":start+1,"request_ended_at_ms":end-1,"http_status":200,"outcome":"passed"})).collect::<Vec<_>>()}]});
    sqlx::query("INSERT INTO quality_rounds(job_id,round,fence,source,outcome,evidence,snapshot) VALUES('job',1,0,'authorized_trial','passed',$1,$2)").bind(&facts).bind(&snapshot).execute(pool).await.unwrap();
    for i in 0..20 {
        sqlx::query("INSERT INTO quality_requests(job_id,round,sample_key,fence,reserved_tokens,reserved_cost) VALUES('job',1,$1,0,1,1)").bind(format!("Availability-{i:02}")).execute(pool).await.unwrap();
    }
    sqlx::query("INSERT INTO ops_knowledge_catalog_targets(selector,instance_id,access_target,site_id,group_id,line_id,site_version,group_version,line_version,request_model,expected_model,mapping_version,target_version,plan_key,plan_version,job_id) VALUES($1::text::uuid,$2,'access-a','site','group','line',1,1,1,'vendor/model.v1','canonical/model.v1','v1',1,'plan',1,'job')")
        .bind(SELECTOR).bind(instance).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO ops_knowledge_catalog_activation(selector,enabled,expires_at) VALUES($1::text::uuid,true,clock_timestamp()+interval '1 hour')").bind(SELECTOR).execute(pool).await.unwrap();
    let target = target(instance);
    for (user, _) in &users {
        for action in ["read", "confirm", "edit", "rollback"] {
            sqlx::query("INSERT INTO ops_knowledge_grants(actor_id,instance_id,channel_id,group_id,model_id,action,enabled,expires_at) VALUES($1,$2,$3,$4,$5,$6,true,clock_timestamp()+interval '1 hour')").bind(user).bind(instance).bind(target.channel.as_str()).bind(target.group.as_str()).bind(target.model.as_str()).bind(action).execute(pool).await.unwrap();
        }
    }
    for purpose in ["use", "disclose", "rollback"] {
        sqlx::query("INSERT INTO ops_knowledge_quality_grants(selector,actor_id,purpose,enabled,expires_at) VALUES($1::text::uuid,$2,$3,true,clock_timestamp()+interval '1 hour')").bind(SELECTOR).bind(users[0].0).bind(purpose).execute(pool).await.unwrap();
    }
    let disabled = api_server::router(pool.clone());
    assert_eq!(
        call(
            &disabled,
            &users[0].1,
            SELECTOR,
            "entry",
            "POST",
            "revisions",
            Some(append(0))
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let app = trusted_catalog_quality(pool.clone()).install(api_server::router(pool.clone()));
    if consultation_only {
        consultation_history_final_fence_contract(pool, &users[0]).await;
        consultation_final_disclosure_contract(pool, &users[0]).await;
        return;
    }
    if command_only {
        human_command_final_contract(pool, &app, &users[0], instance).await;
        return;
    }
    if read_only {
        installed_read_only_contract(pool, &app, &users[0], instance).await;
        return;
    }
    if disclosure_only {
        history_page_disclosure_contract(pool, second_pool, &app, &users[0], instance).await;
        return;
    }
    agent_hypothesis_contract(pool, second_pool, instance, other).await;
    let before = counts(pool).await;
    assert_eq!(
        call(
            &app,
            &users[1].1,
            SELECTOR,
            "entry",
            "POST",
            "revisions",
            Some(append(0))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            &users[0].1,
            SECOND,
            "entry",
            "POST",
            "revisions",
            Some(append(0))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(counts(pool).await, before);
    let (status, receipt) = call(
        &app,
        &users[0].1,
        SELECTOR,
        "entry",
        "POST",
        "revisions",
        Some(append(0)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt["number"], 1);
    assert!(receipt.get("evidence").is_none());
    let (_, history) = call(&app, &users[0].1, SELECTOR, "entry", "GET", "history", None).await;
    assert_eq!(
        history["revisions"][0]["details"]["evidence"]["evidence"][0]["source"],
        "CatalogTrial"
    );
    assert!(!history.to_string().contains("credential"));
    assert!(!history.to_string().contains("vendor/model.v1"));
    consultation_contract(pool, second_pool, &users[0].1, &users[1].1, users[0].0).await;
    let (_, restricted) = call(&app, &users[1].1, SELECTOR, "entry", "GET", "history", None).await;
    assert!(restricted["revisions"][0]["details"].is_null());
    let bytes: Value = sqlx::query_scalar(
        "SELECT revision FROM ops_knowledge_revisions WHERE entry_id='entry' AND version=1",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE ops_knowledge_quality_grants SET enabled=false WHERE actor_id=$1 AND purpose='disclose'").bind(users[0].0).execute(pool).await.unwrap();
    let (_, hidden) = call(&app, &users[0].1, SELECTOR, "entry", "GET", "history", None).await;
    assert!(hidden["revisions"][0]["details"].is_null());
    // 披露与回退使用独立；允许使用旧证据也不能借写回执读取。
    assert_eq!(
        call(
            &app,
            &users[0].1,
            SELECTOR,
            "entry",
            "POST",
            "rollback",
            Some(json!({"expected_head":1,"source":1}))
        )
        .await
        .0,
        StatusCode::OK
    );
    let unchanged: Value = sqlx::query_scalar(
        "SELECT revision FROM ops_knowledge_revisions WHERE entry_id='entry' AND version=1",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(bytes, unchanged);
    // 登记第二实例但不授予该用户 Read，不能借同名或相同目录行跨实例。
    let frozen = counts(pool).await;
    sqlx::query("UPDATE ops_knowledge_quality_grants SET expires_at=clock_timestamp()-interval '1 second' WHERE actor_id=$1 AND purpose='use'").bind(users[0].0).execute(pool).await.unwrap();
    assert_eq!(
        call(
            &app,
            &users[0].1,
            SELECTOR,
            "entry",
            "POST",
            "revisions",
            Some(append(2))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(counts(pool).await, frozen);
    sqlx::query("UPDATE ops_knowledge_quality_grants SET expires_at=clock_timestamp()+interval '1 hour' WHERE actor_id=$1 AND purpose='use'").bind(users[0].0).execute(pool).await.unwrap();
    sqlx::query(
        "UPDATE ops_knowledge_catalog_activation SET enabled=false WHERE selector::text=$1",
    )
    .bind(SELECTOR)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(
        call(&app, &users[0].1, SELECTOR, "entry", "GET", "history", None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE ops_knowledge_catalog_activation SET enabled=true WHERE selector::text=$1")
        .bind(SELECTOR)
        .execute(pool)
        .await
        .unwrap();
    // 每个反例另建不可变目标版本、作业和 selector，绝不改写已封存轮次。
    for (n, mode) in [
        (2, "simulation"),
        (3, "low"),
        (4, "expired"),
        (5, "missing"),
        (6, "mismatch"),
        (7, "foreign"),
    ] {
        let selector = format!("{n:08}-1111-4111-8111-111111111111");
        let job = format!("case-{n}");
        let operation = format!("op-{n}");
        let mut snap = snapshot.clone();
        snap["registration_version"] = json!(n);
        if mode == "simulation" {
            snap["source"] = json!("protocol_fixture");
        }
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("INSERT INTO quality_target_versions(line_id,version,instance_id,snapshot,expires_at) VALUES('line',$1,$2,$3,to_timestamp($4))").bind(n as i64).bind(instance).bind(&snap).bind(now+3600).execute(&mut *tx).await.unwrap();
        sqlx::query("UPDATE quality_targets SET current_version=$1 WHERE line_id='line'")
            .bind(n as i64)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        sqlx::query("INSERT INTO quality_operations(id,plan_key,plan_version,operation_key,actor_id,periodic) VALUES($1,'plan',1,$1,$2,false)").bind(&operation).bind(users[0].0).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO quality_jobs(id,operation_id,plan_key,plan_version,line_id,target_version,snapshot,status,reason,round) VALUES($1,$2,'plan',1,'line',$3,$4,'completed','rounds_completed',2)").bind(&job).bind(&operation).bind(n as i64).bind(&snap).execute(pool).await.unwrap();
        let mut f = facts.clone();
        if mode == "simulation" {
            f["source"] = json!("protocol_fixture");
        }
        if mode == "mismatch" {
            f["binding"]["expected_model"] = json!("another-model");
        }
        if mode == "low" {
            f["checks"][0]["samples"]
                .as_array_mut()
                .unwrap()
                .truncate(1);
        }
        if mode == "expired" {
            f["started_at_ms"] = json!(start - 7_200_000);
            f["ended_at_ms"] = json!(end - 7_200_000);
            for v in f["checks"][0]["samples"].as_array_mut().unwrap() {
                v["request_started_at_ms"] = json!(start - 7_200_000 + 1);
                v["request_ended_at_ms"] = json!(end - 7_200_000 - 1);
            }
        }
        if mode != "missing" {
            sqlx::query("INSERT INTO quality_rounds(job_id,round,fence,source,outcome,evidence,snapshot) VALUES($1,1,0,$2,'passed',$3,$4)").bind(&job).bind(if mode=="simulation" {"protocol_fixture"} else {"authorized_trial"}).bind(&f).bind(&snap).execute(pool).await.unwrap();
            for sample in f["checks"][0]["samples"].as_array().unwrap() {
                sqlx::query("INSERT INTO quality_requests(job_id,round,sample_key,fence,reserved_tokens,reserved_cost) VALUES($1,1,$2,0,1,1)").bind(&job).bind(sample["sample_id"].as_str().unwrap()).execute(pool).await.unwrap();
            }
        }
        sqlx::query("INSERT INTO ops_knowledge_catalog_targets(selector,instance_id,access_target,site_id,group_id,line_id,site_version,group_version,line_version,request_model,expected_model,mapping_version,target_version,plan_key,plan_version,job_id) SELECT $1::text::uuid,$4,$5,site_id,group_id,line_id,site_version,group_version,line_version,request_model,expected_model,mapping_version,$2,plan_key,plan_version,$3 FROM ops_knowledge_catalog_targets WHERE selector::text=$6")
            .bind(&selector).bind(n as i64).bind(&job).bind(if mode=="foreign"{other}else{instance}).bind(if mode=="foreign"{"access-b"}else{"access-a"}).bind(SELECTOR).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO ops_knowledge_catalog_activation(selector,enabled,expires_at) VALUES($1::text::uuid,true,clock_timestamp()+interval '1 hour')").bind(&selector).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO ops_knowledge_quality_grants(selector,actor_id,purpose,enabled,expires_at) VALUES($1::text::uuid,$2,'use',true,clock_timestamp()+interval '1 hour')").bind(&selector).bind(users[0].0).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO ops_knowledge_grants(actor_id,instance_id,channel_id,group_id,model_id,action,enabled,expires_at) VALUES($1,$2,$3,$4,$5,'confirm',true,clock_timestamp()+interval '1 hour')").bind(users[0].0).bind(instance).bind(format!("catalog-trial:{selector}")).bind(format!("catalog-group:{selector}")).bind(format!("catalog-model:{selector}")).execute(pool).await.unwrap();
        let before_case = counts(pool).await;
        let (status, _) = call(
            &app,
            &users[0].1,
            &selector,
            &job,
            "POST",
            "revisions",
            Some(append(0)),
        )
        .await;
        assert_eq!(
            status,
            if mode == "foreign" {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::CONFLICT
            },
            "{mode}"
        );
        if mode == "foreign" {
            sqlx::query(
                "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')",
            )
            .bind(users[0].0)
            .bind(other)
            .execute(pool)
            .await
            .unwrap();
            sqlx::query("INSERT INTO ops_knowledge_grants(actor_id,instance_id,channel_id,group_id,model_id,action,enabled,expires_at) VALUES($1,$2,$3,$4,$5,'confirm',true,clock_timestamp()+interval '1 hour')").bind(users[0].0).bind(other).bind(format!("catalog-trial:{selector}")).bind(format!("catalog-group:{selector}")).bind(format!("catalog-model:{selector}")).execute(pool).await.unwrap();
            assert_eq!(
                call(
                    &app,
                    &users[0].1,
                    &selector,
                    &job,
                    "POST",
                    "revisions",
                    Some(append(0))
                )
                .await
                .0,
                StatusCode::FORBIDDEN,
                "已有第二实例 Read 也不能冒认第一实例计划范围"
            );
        }
        assert_eq!(
            before_case,
            counts(pool).await,
            "拒绝不得新增审计或业务调用"
        );
    }
    let drift = counts(pool).await;
    assert_eq!(
        call(
            &app,
            &users[0].1,
            SELECTOR,
            "entry",
            "POST",
            "revisions",
            Some(append(2))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(counts(pool).await, drift);
    sqlx::query("UPDATE quality_targets SET current_version=1 WHERE line_id='line'")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE access_credentials SET revoked=true WHERE id=$1")
        .bind(credential)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        call(
            &app,
            &users[0].1,
            SELECTOR,
            "entry",
            "POST",
            "revisions",
            Some(append(2))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(counts(pool).await, drift);
    let after = counts(pool).await;
    assert_eq!((after.2, after.3), (drift.2, drift.3));
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2")
        .bind(users[0].0)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        call(
            &app,
            &users[0].1,
            SELECTOR,
            "entry",
            "POST",
            "revisions",
            Some(append(2))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(counts(pool).await, after);
}

fn agent_write(target: Target, entry: &str, head: u64, status: Status, reason: Reason) -> Write {
    Write {
        id: id(entry),
        target,
        expected_head: head,
        expected_business_version: 1,
        expected_evidence_version: 1,
        operation: Operation::Append(Change {
            lesson: Lesson::ReviewQuality,
            status,
            reason,
        }),
    }
}
fn id(value: &str) -> Id {
    Id::new(value).unwrap()
}
async fn agent_hypothesis_contract(pool: &PgPool, second_pool: &PgPool, instance: i64, other: i64) {
    use api_server::knowledge_quality::grant_catalog_hypothesis;

    let selector = id(SELECTOR);
    let bound_entry = id("agent-hypothesis-bound");
    let expiry = chrono::Utc::now() + chrono::Duration::minutes(10);
    let capability =
        grant_catalog_hypothesis(pool.clone(), &selector, Some(bound_entry.clone()), expiry)
            .await
            .unwrap();
    let sessions: Vec<(String, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "SELECT token_digest,last_seen_at FROM access_sessions ORDER BY token_digest",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let baseline = counts(pool).await;

    assert!(matches!(
        capability
            .propose(agent_write(
                target(instance),
                "agent-human-review",
                0,
                Status::Reviewed,
                Reason::UserConfirmation,
            ))
            .await,
        Err(KnowledgeError::Forbidden)
    ));
    assert!(matches!(
        capability
            .propose(agent_write(
                target(instance),
                "agent-hypothesis-other-entry",
                0,
                Status::Hypothesis,
                Reason::AgentSuggestion,
            ))
            .await,
        Err(KnowledgeError::Forbidden)
    ));
    let wrong_instance = Target {
        instance: id(&other.to_string()),
        ..target(instance)
    };
    assert!(matches!(
        capability
            .propose(agent_write(
                wrong_instance,
                bound_entry.as_str(),
                0,
                Status::Hypothesis,
                Reason::AgentSuggestion,
            ))
            .await,
        Err(KnowledgeError::Forbidden)
    ));
    let wrong_registration = Target {
        instance: id(&instance.to_string()),
        channel: id(&format!("catalog-trial:{SECOND}")),
        group: id(&format!("catalog-group:{SECOND}")),
        model: id(&format!("catalog-model:{SECOND}")),
    };
    assert!(matches!(
        capability
            .propose(agent_write(
                wrong_registration,
                bound_entry.as_str(),
                0,
                Status::Hypothesis,
                Reason::AgentSuggestion,
            ))
            .await,
        Err(KnowledgeError::Forbidden)
    ));
    assert_eq!(counts(pool).await, baseline);

    let receipt = capability
        .propose(agent_write(
            target(instance),
            bound_entry.as_str(),
            0,
            Status::Hypothesis,
            Reason::AgentSuggestion,
        ))
        .await
        .unwrap();
    assert_eq!(receipt.number, 1);
    assert_eq!(receipt.business_version, 1);
    let revision: Value = sqlx::query_scalar(
        "SELECT revision FROM ops_knowledge_revisions WHERE entry_id=$1 AND version=1",
    )
    .bind(bound_entry.as_str())
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(revision["change"]["status"], "Hypothesis");
    assert_eq!(revision["change"]["reason"], "AgentSuggestion");
    assert_eq!(revision["actor"]["Agent"], "Operations");
    let audit: (String, String, String) = sqlx::query_as(
        "SELECT principal_kind,principal_ref,operation FROM ops_knowledge_audit WHERE entry_id=$1 AND version=1",
    )
    .bind(bound_entry.as_str())
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(audit.0, "registered_agent");
    assert_eq!(audit.2, "hypothesis");
    let agent_id: String = sqlx::query_scalar(
        "SELECT agent_id::text FROM ops_knowledge_agent_authorities WHERE selector=$1::text::uuid AND entry_id=$2",
    )
    .bind(SELECTOR)
    .bind(bound_entry.as_str())
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(audit.1, agent_id);
    assert!(!revision.to_string().contains("credential"));
    assert!(!revision.to_string().contains("private-question"));
    let after_success = counts(pool).await;

    assert!(matches!(
        capability
            .propose(agent_write(
                target(instance),
                bound_entry.as_str(),
                0,
                Status::Hypothesis,
                Reason::AgentSuggestion,
            ))
            .await,
        Err(KnowledgeError::Conflict)
    ));
    assert_eq!(counts(pool).await, after_success);

    let expiring = grant_catalog_hypothesis(
        pool.clone(),
        &selector,
        None,
        chrono::Utc::now() - chrono::Duration::seconds(1),
    )
    .await;
    assert!(matches!(expiring, Err(KnowledgeError::Expired)));
    assert_eq!(counts(pool).await, after_success);

    let mut stale = agent_write(
        target(instance),
        bound_entry.as_str(),
        1,
        Status::Hypothesis,
        Reason::AgentSuggestion,
    );
    stale.expected_business_version = 2;
    assert!(matches!(
        capability.propose(stale).await,
        Err(KnowledgeError::Conflict)
    ));
    let mut stale = agent_write(
        target(instance),
        bound_entry.as_str(),
        1,
        Status::Hypothesis,
        Reason::AgentSuggestion,
    );
    stale.expected_evidence_version = 999;
    assert!(matches!(
        capability.propose(stale).await,
        Err(KnowledgeError::Conflict)
    ));
    sqlx::query("UPDATE access_instances SET enabled=false WHERE id=$1")
        .bind(instance)
        .execute(second_pool)
        .await
        .unwrap();
    assert!(matches!(
        capability
            .propose(agent_write(
                target(instance),
                bound_entry.as_str(),
                1,
                Status::Hypothesis,
                Reason::AgentSuggestion
            ))
            .await,
        Err(KnowledgeError::Forbidden)
    ));
    sqlx::query("UPDATE access_instances SET enabled=true WHERE id=$1")
        .bind(instance)
        .execute(second_pool)
        .await
        .unwrap();
    assert_eq!(counts(pool).await, after_success);
    // 当前头锁让许可在最后一次复核前到期，整个写事务必须回滚。
    let short = grant_catalog_hypothesis(
        pool.clone(),
        &selector,
        Some(bound_entry.clone()),
        chrono::Utc::now() + chrono::Duration::seconds(1),
    )
    .await
    .unwrap();
    let mut blocker = second_pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM ops_knowledge_entries WHERE id=$1 FOR UPDATE")
        .bind(bound_entry.as_str())
        .execute(&mut *blocker)
        .await
        .unwrap();
    let request = agent_write(
        target(instance),
        bound_entry.as_str(),
        1,
        Status::Hypothesis,
        Reason::AgentSuggestion,
    );
    let job = tokio::spawn(async move { short.propose(request).await });
    sqlx::query("SELECT pg_sleep(1.1)")
        .execute(&mut *blocker)
        .await
        .unwrap();
    blocker.commit().await.unwrap();
    assert!(matches!(job.await.unwrap(), Err(KnowledgeError::Forbidden)));
    assert_eq!(counts(pool).await, after_success);

    capability.revoke_source_use_on(second_pool).await.unwrap();
    assert!(matches!(
        capability
            .propose(agent_write(
                target(instance),
                bound_entry.as_str(),
                1,
                Status::Hypothesis,
                Reason::AgentSuggestion,
            ))
            .await,
        Err(KnowledgeError::Forbidden)
    ));
    assert_eq!(counts(pool).await, after_success);

    capability.revoke_on(second_pool).await.unwrap();
    assert!(matches!(
        capability
            .propose(agent_write(
                target(instance),
                bound_entry.as_str(),
                1,
                Status::Hypothesis,
                Reason::AgentSuggestion,
            ))
            .await,
        Err(KnowledgeError::Forbidden)
    ));
    assert_eq!(counts(pool).await, after_success);
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT event FROM ops_knowledge_agent_authority_audit WHERE agent_id=$1::text::uuid ORDER BY id",
    )
    .bind(&agent_id)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(
        events,
        [
            "granted",
            "source_granted",
            "source_revoked",
            "agent_revoked"
        ]
    );
    assert!(sqlx::query("UPDATE ops_knowledge_agent_authorities SET revoked_at=NULL WHERE agent_id=$1::text::uuid").bind(&agent_id).execute(pool).await.is_err());
    assert!(sqlx::query("UPDATE ops_knowledge_agent_source_grants SET purpose='disclose' WHERE agent_id=$1::text::uuid").bind(&agent_id).execute(pool).await.is_err());
    assert!(
        sqlx::query(
            "DELETE FROM ops_knowledge_agent_authority_audit WHERE agent_id=$1::text::uuid"
        )
        .bind(&agent_id)
        .execute(pool)
        .await
        .is_err()
    );
    let same_sessions: Vec<(String, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "SELECT token_digest,last_seen_at FROM access_sessions ORDER BY token_digest",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(sessions, same_sessions);
    let concurrent = std::sync::Arc::new(
        grant_catalog_hypothesis(pool.clone(), &selector, Some(id("agent-race")), expiry)
            .await
            .unwrap(),
    );
    let writing = concurrent.clone();
    let t = target(instance);
    let proposal = tokio::spawn(async move {
        writing
            .propose(agent_write(
                t,
                "agent-race",
                0,
                Status::Hypothesis,
                Reason::AgentSuggestion,
            ))
            .await
    });
    concurrent.revoke_on(second_pool).await.unwrap();
    let result = proposal.await.unwrap();
    assert!(result.is_ok() || matches!(result, Err(KnowledgeError::Forbidden)));
    let settled = counts(pool).await;
    assert!(matches!(
        concurrent
            .propose(agent_write(
                target(instance),
                "agent-race",
                0,
                Status::Hypothesis,
                Reason::AgentSuggestion
            ))
            .await,
        Err(KnowledgeError::Forbidden)
    ));
    assert_eq!(counts(pool).await, settled);
}

async fn consultation_call(
    app: &Router,
    token: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(if body.is_some() { "POST" } else { "GET" })
                .uri(path)
                .header("origin", "https://localhost")
                .header("cookie", format!("__Host-api_manger_session={token}"))
                .header("content-type", "application/json")
                .body(
                    body.map(|b| Body::from(b.to_string()))
                        .unwrap_or_else(Body::empty),
                )
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 65536).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}
struct WithdrawDuringResponse {
    pool: PgPool,
    actor: i64,
    session: bool,
}
struct HistoryChangeDuringResponse {
    second_pool: PgPool,
    actor: i64,
    mode: u8,
}
impl api_server::consultation_http::Provider for HistoryChangeDuringResponse {
    async fn respond(
        &self,
        input: api_server::consultation_http::ProviderInput,
    ) -> Result<Vec<u8>, api_server::consultation_http::ProviderFailure> {
        let fields = serde_json::to_value(&input).unwrap();
        assert!(fields.get("operation_history").is_none());
        assert!(!fields.to_string().contains("quality-operation:"));
        // 第二连接池可提交，证明响应者不占用先前事务或许可锁。
        match self.mode {
            0 => {
                sqlx::query("UPDATE ops_knowledge_quality_operation_grants SET enabled=false WHERE actor_id=$1").bind(self.actor).execute(&self.second_pool).await.unwrap();
            }
            1 => {
                sqlx::query("UPDATE ops_knowledge_quality_operation_grants SET expires_at=clock_timestamp()-interval '1 microsecond' WHERE actor_id=$1").bind(self.actor).execute(&self.second_pool).await.unwrap();
            }
            2 => {
                sqlx::query("INSERT INTO quality_audit(actor_id,plan_key,version,operation,resource_id) VALUES($1,'plan',1,'enqueue','operation')").bind(self.actor).execute(&self.second_pool).await.unwrap();
            }
            _ => panic!("夹具不接受其他动作"),
        }
        Ok(serde_json::to_vec(&json!({"intent":input.intent,"proposal":null})).unwrap())
    }
}
async fn history_counts(pool: &PgPool) -> (i64, i64, i64, i64, i64, i64) {
    sqlx::query_as("SELECT (SELECT count(*) FROM ops_knowledge_revisions),(SELECT count(*) FROM ops_knowledge_audit),(SELECT count(*) FROM quality_jobs),(SELECT count(*) FROM quality_operations),(SELECT count(*) FROM quality_audit),(SELECT count(*) FROM quality_requests)")
        .fetch_one(pool).await.unwrap()
}
async fn operation_history_contract(
    pool: &PgPool,
    second_pool: &PgPool,
    allowed: &str,
    hidden: &str,
    actor: i64,
) {
    use api_server::consultation_http::TrustedConsultation;
    let app = TrustedConsultation::registered_quality(pool.clone())
        .install(api_server::router(pool.clone()));
    let body = json!({"selector":SELECTOR,"question":"操作历史","business_version":1});
    let before = history_counts(pool).await;
    let (status, answer) = consultation_call(
        &app,
        allowed,
        "/api/v1/ops/consultation",
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["operation_history"]["status"], "not_authorized");
    assert!(answer["operation_history"]["window"].is_null());
    assert!(
        answer["operation_history"]["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(history_counts(pool).await, before);
    // 有效实例 Read、知识动作、质量 disclose 均不能代替新许可；另一人的许可也不行。
    let hidden_actor: i64 =
        sqlx::query_scalar("SELECT actor_id FROM access_sessions WHERE token_digest=$1")
            .bind(format!("{:x}", Sha256::digest(hidden)))
            .fetch_one(pool)
            .await
            .unwrap();
    sqlx::query("INSERT INTO ops_knowledge_quality_operation_grants(selector,actor_id,purpose,enabled,expires_at) VALUES($1::text::uuid,$2,'disclose_quality_operations',true,clock_timestamp()+interval '1 hour')")
        .bind(SELECTOR).bind(hidden_actor).execute(pool).await.unwrap();
    assert_eq!(
        consultation_call(
            &app,
            allowed,
            "/api/v1/ops/consultation",
            Some(body.clone())
        )
        .await
        .1["operation_history"]["status"],
        "not_authorized"
    );
    assert_eq!(
        consultation_call(&app, hidden, "/api/v1/ops/consultation", Some(body.clone()))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("INSERT INTO ops_knowledge_quality_operation_grants(selector,actor_id,purpose,enabled,expires_at) VALUES($1::text::uuid,$2,'disclose_quality_operations',true,clock_timestamp()+interval '1 hour')")
        .bind(SELECTOR).bind(actor).execute(pool).await.unwrap();
    let (status, answer) = consultation_call(
        &app,
        allowed,
        "/api/v1/ops/consultation",
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["operation_history"]["status"], "no_matching_events");
    assert!(
        answer["operation_history"]["window"]["start_us"]
            .as_i64()
            .is_some()
    );
    periodic_operation_history_contract(pool, &app, allowed, actor, &body).await;
    // 同模型、同计划的另一作业，以及 save、错误版本、错误资源均不能混入。
    sqlx::query("INSERT INTO quality_operations(id,plan_key,plan_version,operation_key,actor_id,periodic) VALUES('history-other','plan',1,'history-other',$1,false)").bind(actor).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO quality_jobs(id,operation_id,plan_key,plan_version,line_id,target_version,snapshot,status,reason) SELECT 'history-other-job','history-other',plan_key,plan_version,line_id,target_version,snapshot,'queued','scheduled' FROM quality_jobs WHERE id='job'").execute(pool).await.unwrap();
    for (op, resource, version) in [
        ("save", "plan", 1_i64),
        ("enqueue", "history-other", 1),
        ("cancel", "history-other-job", 1),
        ("enqueue", "operation", 2),
        ("enqueue", "job", 1),
    ] {
        sqlx::query("INSERT INTO quality_audit(actor_id,plan_key,version,operation,resource_id) VALUES($1,'plan',$2,$3,$4)").bind(actor).bind(version).bind(op).bind(resource).execute(pool).await.unwrap();
    }
    assert_eq!(
        consultation_call(
            &app,
            allowed,
            "/api/v1/ops/consultation",
            Some(body.clone())
        )
        .await
        .1["operation_history"]["status"],
        "no_matching_events"
    );
    for _ in 0..2 {
        sqlx::query("INSERT INTO quality_audit(actor_id,plan_key,version,operation,resource_id) VALUES($1,'plan',1,'enqueue','operation')").bind(actor).execute(pool).await.unwrap();
    }
    let before = history_counts(pool).await;
    let (status, answer) = consultation_call(
        &app,
        allowed,
        "/api/v1/ops/consultation",
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let history = &answer["operation_history"];
    assert_eq!(history["status"], "available");
    assert_eq!(history["events"].as_array().unwrap().len(), 1);
    assert_eq!(history["events"][0]["action"], "enqueue");
    assert!(
        history["events"][0]["reference"]
            .as_str()
            .unwrap()
            .starts_with("quality-operation:")
    );
    let serialized = history.to_string();
    for hidden in [
        "actor",
        "resource_id",
        "plan_key",
        "operation_key",
        "history-other",
        "job",
        "checked_rows",
        "valid_until",
    ] {
        assert!(!serialized.contains(hidden));
    }
    assert!(answer["preview"].is_null());
    assert_eq!(
        answer["unavailable_sources"],
        json!([
            "production_traffic",
            "reconciled_finance",
            "operation_history"
        ])
    );
    assert_eq!(history_counts(pool).await, before);
    // 取消记录只能来自精确 job ID；不根据状态编造事件。
    sqlx::query("UPDATE quality_jobs SET status='cancelled',reason='administrator_cancelled',fence=fence+1 WHERE id='job'").execute(pool).await.unwrap();
    assert_eq!(
        consultation_call(
            &app,
            allowed,
            "/api/v1/ops/consultation",
            Some(body.clone())
        )
        .await
        .1["operation_history"]["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    sqlx::query("INSERT INTO quality_audit(actor_id,plan_key,version,operation,resource_id) VALUES($1,'plan',1,'cancel','job')").bind(actor).execute(pool).await.unwrap();
    let (_, answer) = consultation_call(
        &app,
        allowed,
        "/api/v1/ops/consultation",
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        answer["operation_history"]["events"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(answer["operation_history"]["events"][1]["action"], "cancel");
    sqlx::query("UPDATE quality_jobs SET status='completed',reason='rounds_completed',fence=fence-1 WHERE id='job'").execute(pool).await.unwrap();
    for mode in 0..=2 {
        let changed = TrustedConsultation::with_provider(
            pool.clone(),
            HistoryChangeDuringResponse {
                second_pool: second_pool.clone(),
                actor,
                mode,
            },
        )
        .install(api_server::router(pool.clone()));
        let before = history_counts(pool).await;
        let (status, answer) = consultation_call(
            &changed,
            allowed,
            "/api/v1/ops/consultation",
            Some(body.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(answer.get("operation_history").is_none());
        let mut expected = before;
        if mode == 2 {
            expected.4 += 1;
        }
        assert_eq!(history_counts(pool).await, expected);
        sqlx::query("UPDATE ops_knowledge_quality_operation_grants SET enabled=true,expires_at=clock_timestamp()+interval '1 hour' WHERE actor_id=$1").bind(actor).execute(pool).await.unwrap();
    }
    sqlx::query("INSERT INTO quality_audit(actor_id,plan_key,version,operation,resource_id) SELECT $1,'plan',1,'enqueue','operation' FROM generate_series(1,21)").bind(actor).execute(pool).await.unwrap();
    let before = history_counts(pool).await;
    let (status, answer) = consultation_call(
        &app,
        allowed,
        "/api/v1/ops/consultation",
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["operation_history"]["status"], "partial");
    assert!(
        answer["operation_history"]["events"]
            .as_array()
            .unwrap()
            .len()
            <= 20
    );
    assert_eq!(history_counts(pool).await, before);
    // 撤销基础实例许可仍拒绝，新增历史许可不是越权通道。
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND permission='read'")
        .bind(actor)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        consultation_call(&app, allowed, "/api/v1/ops/consultation", Some(body))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) SELECT $1,instance_id,'read' FROM ops_knowledge_catalog_targets WHERE selector='11111111-1111-4111-8111-111111111111'::uuid")
        .bind(actor)
        .execute(pool)
        .await
        .unwrap();
}
// 仅合成读取夹具：周期标记不生成事件；窗口内精确审计才决定覆盖状态。
async fn periodic_operation_history_contract(
    pool: &PgPool,
    app: &Router,
    allowed: &str,
    actor: i64,
    body: &Value,
) {
    sqlx::query("UPDATE quality_operations SET periodic=true WHERE id='operation'")
        .execute(pool)
        .await
        .unwrap();
    let mut fixture_ids = Vec::<i64>::new();
    for (action, resource, old, status, count) in [
        ("enqueue", "operation", true, "no_matching_events", 0),
        ("cancel", "job", false, "partial", 1),
        ("enqueue", "operation", false, "available", 2),
    ] {
        let id = sqlx::query_scalar("INSERT INTO quality_audit(actor_id,plan_key,version,operation,resource_id,occurred_at) VALUES($1,'plan',1,$2,$3,clock_timestamp()-CASE WHEN $4 THEN interval '31 days' ELSE interval '0 seconds' END) RETURNING id")
            .bind(actor).bind(action).bind(resource).bind(old).fetch_one(pool).await.unwrap();
        fixture_ids.push(id);
        let before = history_counts(pool).await;
        let (http, answer) =
            consultation_call(app, allowed, "/api/v1/ops/consultation", Some(body.clone())).await;
        assert_eq!(http, StatusCode::OK);
        let history = &answer["operation_history"];
        assert_eq!(history["status"], status);
        assert_eq!(history["events"].as_array().unwrap().len(), count);
        assert_eq!(history_counts(pool).await, before);
        for hidden in [
            "actor",
            "resource_id",
            "plan_key",
            "operation_key",
            "checked_rows",
            "valid_until",
        ] {
            assert!(!history.to_string().contains(hidden));
        }
        assert!(answer["preview"].is_null());
    }
    // 只移除本段合成审计，恢复原手动夹具以继续既有重放与冲突栅栏回归。
    sqlx::query("DELETE FROM quality_audit WHERE id=ANY($1)")
        .bind(fixture_ids)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE quality_operations SET periodic=false WHERE id='operation'")
        .execute(pool)
        .await
        .unwrap();
}
impl api_server::consultation_http::Provider for WithdrawDuringResponse {
    async fn respond(
        &self,
        input: api_server::consultation_http::ProviderInput,
    ) -> Result<Vec<u8>, api_server::consultation_http::ProviderFailure> {
        // 该 UPDATE 能完成也证明响应者没有持有第一段读事务的权限锁。
        if self.session {
            sqlx::query("UPDATE access_users SET session_version=session_version+1 WHERE id=$1")
                .bind(self.actor)
                .execute(&self.pool)
                .await
                .unwrap();
        } else {
            sqlx::query("UPDATE ops_knowledge_quality_grants SET enabled=false WHERE actor_id=$1 AND purpose='disclose'").bind(self.actor).execute(&self.pool).await.unwrap();
        }
        Ok(serde_json::to_vec(&json!({"intent":input.intent,"proposal":null})).unwrap())
    }
}
async fn consultation_contract(
    pool: &PgPool,
    second_pool: &PgPool,
    allowed: &str,
    hidden: &str,
    actor: i64,
) {
    use api_server::consultation_http::TrustedConsultation;
    let app = TrustedConsultation::registered_quality(pool.clone())
        .install(api_server::router(pool.clone()));
    let body = json!({"selector":SELECTOR,"question":"当前试测质量怎样 private-question","business_version":1});
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '5 minutes' WHERE actor_id=$1").bind(actor).execute(pool).await.unwrap();
    let activity: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT last_seen_at FROM access_sessions WHERE actor_id=$1")
            .bind(actor)
            .fetch_one(pool)
            .await
            .unwrap();
    sqlx::query("UPDATE access_users SET role='agent' WHERE id=$1")
        .bind(actor)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        consultation_call(&app, allowed, "/api/v1/ops/targets", None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        consultation_call(
            &app,
            allowed,
            "/api/v1/ops/consultation",
            Some(body.clone())
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE access_users SET role='administrator' WHERE id=$1")
        .bind(actor)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '31 minutes' WHERE actor_id=$1").bind(actor).execute(pool).await.unwrap();
    assert_eq!(
        consultation_call(&app, allowed, "/api/v1/ops/targets", None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    sqlx::query("UPDATE access_sessions SET last_seen_at=$2 WHERE actor_id=$1")
        .bind(actor)
        .bind(activity)
        .execute(pool)
        .await
        .unwrap();
    operation_history_contract(pool, second_pool, allowed, hidden, actor).await;
    let before = counts(pool).await;
    let (status, feed) =
        consultation_call(&app, allowed, "/api/v1/ops/targets?limit=1", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(feed["targets"].as_array().unwrap().len(), 1);
    assert_eq!(feed["targets"][0]["selector"], SELECTOR);
    assert!(feed["next"].is_null());
    let (status, feed) = consultation_call(&app, hidden, "/api/v1/ops/targets?limit=1", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(feed["targets"].as_array().unwrap().is_empty());
    assert!(!feed.to_string().contains(SELECTOR));
    let (status, denied) = consultation_call(
        &app,
        hidden,
        &format!("/api/v1/ops/targets?after={SELECTOR}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!denied.to_string().contains(SELECTOR));
    assert_eq!(
        consultation_call(&app, hidden, "/api/v1/ops/consultation", Some(body.clone()))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (status, answer) = consultation_call(
        &app,
        allowed,
        "/api/v1/ops/consultation",
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        answer["assessment"]["evidence"][0]["source"],
        "CatalogTrial"
    );
    assert!(answer["preview"].is_null());
    assert!(!answer.to_string().contains("private-question"));
    let mut outdated = body.clone();
    outdated["business_version"] = json!(999);
    assert_eq!(
        consultation_call(&app, allowed, "/api/v1/ops/consultation", Some(outdated))
            .await
            .0,
        StatusCode::CONFLICT
    );
    let revoked = TrustedConsultation::with_provider(
        pool.clone(),
        WithdrawDuringResponse {
            pool: pool.clone(),
            actor,
            session: false,
        },
    )
    .install(api_server::router(pool.clone()));
    let (status, withdrawn) = consultation_call(
        &revoked,
        allowed,
        "/api/v1/ops/consultation",
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(withdrawn.get("assessment").is_none());
    sqlx::query("UPDATE ops_knowledge_quality_grants SET enabled=true WHERE actor_id=$1 AND purpose='disclose'").bind(actor).execute(pool).await.unwrap();
    let logged_out = TrustedConsultation::with_provider(
        pool.clone(),
        WithdrawDuringResponse {
            pool: pool.clone(),
            actor,
            session: true,
        },
    )
    .install(api_server::router(pool.clone()));
    assert_eq!(
        consultation_call(&logged_out, allowed, "/api/v1/ops/consultation", Some(body))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    sqlx::query("UPDATE access_sessions SET session_version=(SELECT session_version FROM access_users WHERE id=$1) WHERE actor_id=$1").bind(actor).execute(pool).await.unwrap();
    let unchanged: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT last_seen_at FROM access_sessions WHERE actor_id=$1")
            .bind(actor)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(activity, unchanged);
    assert_eq!(before, counts(pool).await);
}

async fn installed_read_only_contract(
    pool: &PgPool,
    trusted: &Router,
    user: &(i64, String),
    instance: i64,
) {
    // 隔离夹具创建历史，标准只读装配不产生登记或知识。
    assert_eq!(
        call(
            trusted,
            &user.1,
            SELECTOR,
            "entry",
            "POST",
            "revisions",
            Some(append(0))
        )
        .await
        .0,
        StatusCode::OK
    );
    sqlx::query("DELETE FROM ops_knowledge_grants WHERE actor_id=$1 AND action<>'read'")
        .bind(user.0)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "DELETE FROM ops_knowledge_quality_grants WHERE actor_id=$1 AND purpose<>'disclose'",
    )
    .bind(user.0)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '5 minutes' WHERE actor_id=$1").bind(user.0).execute(pool).await.unwrap();
    let before_install = disclosure_state(pool).await;
    let app = trusted_catalog_quality(pool.clone())
        .read_only()
        .install(api_server::router(pool.clone()));
    assert_eq!(before_install, disclosure_state(pool).await);
    let (status, entries) = installed_entry_list(&app, &user.1).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        entries,
        json!({"items":[{"entry":"entry","head":1}],"next":null})
    );
    let (status, history) = call(&app, &user.1, SELECTOR, "entry", "GET", "history", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!history["revisions"][0]["details"].is_null());
    assert_eq!(before_install, disclosure_state(pool).await);
    sqlx::query("UPDATE ops_knowledge_quality_grants SET expires_at=clock_timestamp()-interval '1 second' WHERE actor_id=$1 AND purpose='disclose'").bind(user.0).execute(pool).await.unwrap();
    let before = disclosure_state(pool).await;
    let (status, hidden) = call(&app, &user.1, SELECTOR, "entry", "GET", "history", None).await;
    assert_eq!(status, StatusCode::OK);
    let mut expected = history.clone();
    expected["revisions"][0]["details"] = Value::Null;
    assert_eq!(hidden, expected);
    assert_eq!(
        installed_entry_list(&app, &user.1).await,
        (StatusCode::OK, entries)
    );
    for (action, body) in [
        ("revisions", append(1)),
        ("rollback", json!({"expected_head":1,"source":1})),
        ("revisions", json!({"invalid":true})),
        ("rollback", Value::Null),
    ] {
        let (status, body) =
            call(&app, &user.1, SELECTOR, "entry", "POST", action, Some(body)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"]["code"], "knowledge_not_configured");
    }
    assert_eq!(before, disclosure_state(pool).await);
    // 逐项撤销知识 Read、当前登记激活与实例 Read，两条 GET 都必须拒绝。
    for revoke in [0, 1, 2] {
        match revoke {
            0 => {
                sqlx::query("UPDATE ops_knowledge_grants SET enabled=false WHERE actor_id=$1 AND action='read'").bind(user.0).execute(pool).await.unwrap();
            }
            1 => {
                sqlx::query("UPDATE ops_knowledge_catalog_activation SET enabled=false WHERE selector::text=$1").bind(SELECTOR).execute(pool).await.unwrap();
            }
            _ => {
                sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='read'").bind(user.0).bind(instance).execute(pool).await.unwrap();
            }
        }
        let before = disclosure_state(pool).await;
        assert_eq!(
            installed_entry_list(&app, &user.1).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(&app, &user.1, SELECTOR, "entry", "GET", "history", None)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(before, disclosure_state(pool).await);
        match revoke {
            0 => {
                sqlx::query("UPDATE ops_knowledge_grants SET enabled=true WHERE actor_id=$1 AND action='read'").bind(user.0).execute(pool).await.unwrap();
            }
            1 => {
                sqlx::query("UPDATE ops_knowledge_catalog_activation SET enabled=true WHERE selector::text=$1").bind(SELECTOR).execute(pool).await.unwrap();
            }
            _ => {}
        }
    }
}

async fn installed_entry_list(app: &Router, token: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/ops/knowledge/{SELECTOR}/entries"))
                .header("origin", "https://localhost")
                .header("cookie", format!("__Host-api_manger_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert!(response.headers().get("set-cookie").is_none());
    let value =
        serde_json::from_slice(&to_bytes(response.into_body(), 262144).await.unwrap()).unwrap();
    (status, value)
}
