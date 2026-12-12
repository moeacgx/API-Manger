#![cfg(feature = "postgres-integration")]
//! 合成知识服务回归；数据库执行仅允许后续 Linux 隔离 CI，不能代表生产证据。
use api_manger_access::{Permission, authorization::RequestIdentity};
use api_manger_ops_assistant::{evidence::*, store::*, *};
use api_server::knowledge_http::TrustedKnowledge;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, Row, postgres::PgPoolOptions};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::watch,
    time::{Instant, error::Elapsed, timeout, timeout_at},
};
use tower::ServiceExt;

fn id(s: &str) -> Id {
    Id::new(s).unwrap()
}
#[derive(Clone)]
struct Fixture {
    target: Target,
    mode: u8,
    now: u64,
}
impl KnowledgeEnrollment for Fixture {
    async fn lock_target(
        &self,
        conn: &mut PgConnection,
        identity: &RequestIdentity,
        selector: &Id,
    ) -> Result<Target, Error> {
        let instance = self.target.instance.as_str().parse::<i64>().unwrap();
        identity
            .instance(conn, instance, Permission::Read)
            .await
            .map_err(|_| Error::Forbidden)?;
        let actual: Option<i64> = sqlx::query_scalar(
            "SELECT instance_id FROM access_instance_targets WHERE stable_key=$1 FOR SHARE",
        )
        .bind(selector.as_str())
        .fetch_optional(&mut *conn)
        .await
        .map_err(|_| Error::Unavailable)?;
        if actual != Some(instance) {
            return Err(Error::Forbidden);
        }
        // 测试组合根明确登记局部目录关系；生产不得据此猜测来源映射。
        let exists: Option<String> = sqlx::query_scalar(
            "SELECT id FROM catalog_lines WHERE id=$1 AND group_id=$2 AND model_key=$3 FOR SHARE",
        )
        .bind(self.target.channel.as_str())
        .bind(self.target.group.as_str())
        .bind(self.target.model.as_str())
        .fetch_optional(conn)
        .await
        .map_err(|_| Error::Unavailable)?;
        if exists.is_none() {
            return Err(Error::Forbidden);
        }
        Ok(self.target.clone())
    }
}
struct ExpiringEnrollment {
    fixture: Fixture,
    until: chrono::DateTime<chrono::Utc>,
}
// 仅观测合成登记的调用与数据库连接；有效期仍由数据库时钟判定。
struct HistoryEnrollment {
    inner: ExpiringEnrollment,
    calls: Arc<AtomicUsize>,
    pid: watch::Sender<Option<i32>>,
    remap: bool,
}
impl KnowledgeEnrollment for HistoryEnrollment {
    async fn lock_target(
        &self,
        conn: &mut PgConnection,
        identity: &RequestIdentity,
        selector: &Id,
    ) -> Result<Target, Error> {
        assert_eq!(selector, &id("enrolled"));
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        let mut target = self.inner.lock_target(conn, identity, selector).await?;
        let pid = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(conn)
            .await
            .map_err(|_| Error::Unavailable)?;
        if call == 0 {
            self.pid.send_replace(Some(pid));
        } else {
            assert_eq!(*self.pid.borrow(), Some(pid));
            if self.remap {
                target.model = id("changed-model");
            }
        }
        Ok(target)
    }
}
struct HistoryEvidence {
    fixture: Fixture,
    calls: Arc<AtomicUsize>,
}
impl VerifiedEvidence for HistoryEvidence {
    async fn recheck_history_disclosure(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, Error> {
        self.fixture
            .recheck_history_disclosure(conn, target, access)
            .await
    }
    async fn lock_snapshot(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, Error> {
        self.fixture.lock_snapshot(conn, target, access).await
    }
    async fn lock_disclosure(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        refs: &[EvidenceRef],
    ) -> Result<bool, Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.fixture
            .lock_disclosure(conn, target, access, refs)
            .await
    }
}
impl KnowledgeEnrollment for ExpiringEnrollment {
    async fn lock_target(
        &self,
        conn: &mut PgConnection,
        identity: &RequestIdentity,
        selector: &Id,
    ) -> Result<Target, Error> {
        let target = self.fixture.lock_target(conn, identity, selector).await?;
        let active: bool = sqlx::query_scalar("SELECT clock_timestamp()<$1")
            .bind(self.until)
            .fetch_one(conn)
            .await
            .map_err(|_| Error::Unavailable)?;
        if !active {
            return Err(Error::Forbidden);
        }
        Ok(target)
    }
}
impl VerifiedEvidence for Fixture {
    async fn recheck_human_use(
        &self,
        _: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, Error> {
        // 合成端口无期限，范围及用途仍必须匹配；不代表生产来源证明。
        Ok(target == &self.target
            && matches!(access.principal(), Principal::Human(_))
            && matches!(access.purpose(), EvidencePurpose::UseKnowledge(_)))
    }
    async fn recheck_history_disclosure(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, Error> {
        // 此合成端口的独立许可只依赖目标及实例 Read；无有效期，锁持有至提交。
        // 空引用仅用于复核许可，不能替代逐修订已完成的历史引用验证。
        self.lock_disclosure(conn, target, access, &[]).await
    }
    async fn lock_snapshot(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, Error> {
        assert!(matches!(access.principal(), Principal::Human(_)));
        assert!(matches!(access.purpose(), EvidencePurpose::UseKnowledge(_)));
        if self.mode == 5 {
            return Err(Error::Forbidden);
        }
        let version: i64 =
            sqlx::query_scalar("SELECT version FROM catalog_lines WHERE id=$1 FOR SHARE")
                .bind(target.channel.as_str())
                .fetch_one(&mut *conn)
                .await
                .map_err(|_| Error::Unavailable)?;
        let mut scope = target.clone();
        if self.mode == 1 {
            scope.instance = id("999999");
        }
        let now = if self.mode == 2 {
            self.now - 7200
        } else {
            self.now
        };
        let evidence = if self.mode == 3 {
            vec![]
        } else {
            vec![Evidence {
                reference: EvidenceRef {
                    id: id("synthetic-trial"),
                    version: 1,
                },
                source: if self.mode == 4 {
                    Source::Simulation
                } else {
                    Source::ModelTrial
                },
                resource: id("synthetic-resource"),
                scope,
                window: Some(Window {
                    start: now - 60,
                    end: now,
                }),
                observed_at: Some(now),
                coverage: Some(100),
                summary: Summary::Available,
            }]
        };
        Ok(VerifiedSnapshot {
            snapshot: Snapshot {
                target: target.clone(),
                business_version: version as u64,
                evidence,
            },
            evidence_version: 1,
        })
    }
    async fn lock_disclosure(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        refs: &[EvidenceRef],
    ) -> Result<bool, Error> {
        assert_eq!(access.purpose(), EvidencePurpose::DiscloseHistory);
        // 合成来源端口使用另一实例的 Read 作为独立披露许可，不替代目标知识 Read。
        if self.mode == 6 {
            let Principal::Human(actor) = access.principal() else {
                return Ok(false);
            };
            let grant: Option<i64> = sqlx::query_scalar("SELECT instance_id FROM access_grants WHERE actor_id=$1 AND instance_id=(SELECT instance_id FROM access_instance_targets WHERE stable_key='foreign') AND permission='read' FOR SHARE")
                .bind(actor.as_str().parse::<i64>().map_err(|_| Error::Invalid)?)
                .fetch_optional(conn).await.map_err(|_| Error::Unavailable)?;
            if grant.is_none() {
                return Ok(false);
            }
        }
        Ok(target == &self.target
            && refs
                .iter()
                .all(|r| r.id == id("synthetic-trial") && r.version == 1))
    }
    async fn lock_historical_use(
        &self,
        _: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        refs: &[EvidenceRef],
    ) -> Result<bool, Error> {
        assert_eq!(
            access.purpose(),
            EvidencePurpose::UseKnowledge(OperationKind::Rollback)
        );
        Ok(target == &self.target
            && refs
                .iter()
                .all(|r| r.id == id("synthetic-trial") && r.version == 1))
    }
}
fn app(pool: &PgPool, fixture: &Fixture) -> Router {
    TrustedKnowledge::new(pool.clone(), fixture.clone(), fixture.clone())
        .install(api_server::router(pool.clone()))
}
async fn call(
    app: &Router,
    cookie: &str,
    method: &str,
    key: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(format!("/api/v1/ops/knowledge/{key}"))
        .header("origin", "https://localhost")
        .header("cookie", cookie)
        .header("content-type", "application/json")
        .body(
            body.map(|b| Body::from(b.to_string()))
                .unwrap_or_else(Body::empty),
        )
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 262144).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
async fn counts(pool: &PgPool) -> (i64, i64, i64) {
    sqlx::query_as("SELECT (SELECT count(*) FROM ops_knowledge_entries),(SELECT count(*) FROM ops_knowledge_revisions),(SELECT count(*) FROM ops_knowledge_audit)")
        .fetch_one(pool).await.unwrap()
}
#[tokio::test]
async fn enrolled_cookie_knowledge_uses_candidate_transactions_and_durable_history() {
    run_contract(ContractCase::History).await;
}
#[tokio::test]
async fn enrolled_cookie_entry_index_scope_keyset_revocation_and_no_writes() {
    run_contract(ContractCase::EntryIndex).await;
}
#[tokio::test]
async fn enrolled_history_rechecks_registration_read_and_identity_after_exact_lock_wait() {
    run_contract(ContractCase::HistoryFinalCheck).await;
}
#[derive(Clone, Copy, Debug)]
enum ContractCase {
    History,
    EntryIndex,
    HistoryFinalCheck,
}

fn fixture_sql_result(result: Result<Result<(), sqlx::Error>, Elapsed>) -> Result<(), String> {
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error
            .as_database_error()
            .and_then(|error| error.code())
            .map_or_else(|| "SQLx 操作失败".into(), |code| format!("SQLSTATE {code}"))),
        Err(_) => Err("等待超时，未确认完成".into()),
    }
}

async fn run_contract(case: ContractCase) {
    assert!(
        cfg!(target_os = "linux") && std::env::var_os("CI").is_some(),
        "仅后续 Linux 隔离 CI 运行"
    );
    // 三个知识目标共用 55 秒的 CI 执行窗口，按默认并行运行本文件的三个用例。
    // 45 秒包含连接、建 schema 和测试主体，余下 7 秒分配给各清理阶段，给 CI 留约 3 秒余量。
    let deadline = Instant::now() + Duration::from_secs(45);
    let database_url = std::env::var("DATABASE_URL").expect("缺少测试数据库配置");
    let root = timeout_at(
        deadline,
        PgPoolOptions::new()
            .max_connections(2)
            .connect(&database_url),
    )
    .await
    .unwrap_or_else(|_| panic!("{case:?}: 连接测试数据库超过 45 秒"))
    .unwrap_or_else(|_| panic!("{case:?}: 无法连接测试数据库"));
    let schema = format!(
        "knowledge_http_{}",
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    );
    let created = fixture_sql_result(
        timeout_at(deadline, async {
            sqlx::query(&format!("CREATE SCHEMA {schema}"))
                .execute(&root)
                .await
                .map(|_| ())
        })
        .await,
    );
    let mut diagnostics = Vec::new();
    let mut late_panic = None;
    let result = match created {
        Ok(()) => {
            let options = root
                .connect_options()
                .as_ref()
                .clone()
                .options([("search_path", schema.as_str())]);
            let pool = PgPoolOptions::new()
                .max_connections(4)
                .connect_lazy_with(options);
            let inner = pool.clone();
            let mut handle = tokio::spawn(async move { contract(&inner, case).await });
            let result = timeout_at(deadline, &mut handle).await;
            if result.is_err() {
                handle.abort();
                match timeout(Duration::from_secs(1), &mut handle).await {
                    Ok(Ok(())) => diagnostics.push("测试任务在主体截止后退出".into()),
                    Ok(Err(error)) if error.is_panic() => late_panic = Some(error.into_panic()),
                    Ok(Err(_)) => {}
                    Err(_) => diagnostics.push("等待任务中止超过 1 秒，未确认任务停止".into()),
                }
            }
            // SQLx 在调用 close 时停止接收新连接，完成 Future 才表示关池等待结束。
            if timeout(Duration::from_secs(2), pool.close()).await.is_err() {
                diagnostics.push("关闭测试连接池超过 2 秒，未确认所有连接已关闭".into());
            }
            // 即使关池未完成，也尝试删除本次已确认创建的 schema。数据库另有语句时限。
            let dropped = timeout(Duration::from_secs(3), async {
                let mut tx = root.begin().await?;
                sqlx::query("SET LOCAL statement_timeout = '2s'")
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await
            })
            .await;
            if let Err(error) = fixture_sql_result(dropped) {
                diagnostics.push(format!("删除专属 schema 失败或未确认：{error}"));
            }
            Some(result)
        }
        Err(error) => {
            diagnostics.push(format!("创建专属 schema 未确认，未尝试删除：{error}"));
            None
        }
    };
    if timeout(Duration::from_secs(1), root.close()).await.is_err() {
        diagnostics.push("关闭根连接池超过 1 秒，未确认所有连接已关闭".into());
    }
    for diagnostic in &diagnostics {
        eprintln!("{case:?} [{schema}]: {diagnostic}");
    }
    match result {
        Some(Ok(Err(error))) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Some(Ok(Err(_))) => panic!("{case:?}: 测试任务意外取消"),
        Some(Err(_)) => {
            if let Some(error) = late_panic {
                eprintln!("{case:?}: 测试超过 45 秒截止时间，随后捕获到原始 panic");
                std::panic::resume_unwind(error);
            }
            panic!("{case:?}: 测试超过 45 秒截止时间");
        }
        None => panic!("{case:?}: 未能建立测试 schema {schema}"),
        Some(Ok(Ok(()))) => assert!(diagnostics.is_empty(), "{case:?}: 测试资源清理未完成"),
    }
}
async fn contract(pool: &PgPool, case: ContractCase) {
    sqlx::migrate!("../../migrations").run(pool).await.unwrap();
    sqlx::migrate!("../../migrations").run(pool).await.unwrap();
    let user:i64=sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) VALUES('knowledge-http','not-an-auth-secret','administrator') RETURNING id").fetch_one(pool).await.unwrap();
    let token = "a".repeat(64);
    sqlx::query(
        "INSERT INTO access_sessions(token_digest,actor_id,session_version) VALUES($1,$2,1)",
    )
    .bind(format!("{:x}", Sha256::digest(&token)))
    .bind(user)
    .execute(pool)
    .await
    .unwrap();
    let cookie = format!("__Host-api_manger_session={token}");
    let first: i64 = sqlx::query_scalar(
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
    for (key, instance) in [("enrolled", first), ("foreign", other)] {
        sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
            .bind(key)
            .bind(instance)
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(user)
        .bind(first)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO catalog_sites(id,name,entry_url) VALUES('site','same-name','https://synthetic.invalid')").execute(pool).await.unwrap();
    sqlx::query("INSERT INTO catalog_groups(id,site_id,upstream_key,name) VALUES('group','site','synthetic','same-name')").execute(pool).await.unwrap();
    sqlx::query("INSERT INTO catalog_lines(id,group_id,model_key,model_name) VALUES('line','group','model','same-name')").execute(pool).await.unwrap();
    for action in ["read", "edit", "confirm", "rollback", "invalidate"] {
        sqlx::query("INSERT INTO ops_knowledge_grants(actor_id,instance_id,channel_id,group_id,model_id,action,expires_at,enabled) VALUES($1,$2,'line','group','model',$3,clock_timestamp()+interval '1 hour',true)").bind(user).bind(first).bind(action).execute(pool).await.unwrap();
    }
    let fixture = Fixture {
        target: Target {
            instance: id(&first.to_string()),
            channel: id("line"),
            group: id("group"),
            model: id("model"),
        },
        mode: 0,
        now: chrono::Utc::now().timestamp() as u64,
    };
    match case {
        ContractCase::EntryIndex => {
            entry_index_contract(pool, &fixture, user, &token, other).await;
            return;
        }
        ContractCase::HistoryFinalCheck => {
            history_final_check_contract(pool, &fixture, user, &token).await;
            return;
        }
        ContractCase::History => {}
    }
    let app = app(pool, &fixture);
    let body = json!({"expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"});
    for key in ["absent", "foreign"] {
        assert_eq!(
            call(
                &app,
                &cookie,
                "POST",
                &format!("{key}/entry/revisions"),
                Some(body.clone())
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(counts(pool).await, (0, 0, 0));
    }
    assert_eq!(
        call(
            &api_server::router(pool.clone()),
            &cookie,
            "POST",
            "enrolled/entry/revisions",
            Some(body.clone())
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    for mode in [1, 2, 3, 4] {
        let mut bad = fixture.clone();
        bad.mode = mode;
        let status = call(
            &self::app(pool, &bad),
            &cookie,
            "POST",
            "enrolled/entry/revisions",
            Some(body.clone()),
        )
        .await
        .0;
        assert!(
            status == StatusCode::CONFLICT
                || status == StatusCode::FORBIDDEN
                || status == StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(counts(pool).await, (0, 0, 0));
    }
    let (status, receipt) = call(
        &app,
        &cookie,
        "POST",
        "enrolled/entry/revisions",
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt, json!({"number":1,"business_version":1}));
    assert_eq!(counts(pool).await, (1, 1, 1));
    assert_eq!(
        call(
            &app,
            &cookie,
            "POST",
            "enrolled/entry/revisions",
            Some(body)
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let reloaded = self::app(pool, &fixture);
    let (status, history) = call(&reloaded, &cookie, "GET", "enrolled/entry/history", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history["head"], 1);
    assert_eq!(
        history["revisions"][0]["details"]["change"]["lesson"],
        "ReviewQuality"
    );
    assert!(history["revisions"][0]["details"].get("actor").is_none());
    let old: Value = sqlx::query_scalar(
        "SELECT revision FROM ops_knowledge_revisions WHERE entry_id='entry' AND version=1",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    for action in ["edit", "rollback"] {
        sqlx::query(
            "UPDATE ops_knowledge_grants SET enabled=false WHERE actor_id=$1 AND action=$2",
        )
        .bind(user)
        .bind(action)
        .execute(pool)
        .await
        .unwrap();
        assert_eq!(
            call(
                &app,
                &cookie,
                "POST",
                "enrolled/entry/rollback",
                Some(json!({"expected_head":1,"source":1}))
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(counts(pool).await, (1, 1, 1));
        sqlx::query("UPDATE ops_knowledge_grants SET enabled=true WHERE actor_id=$1 AND action=$2")
            .bind(user)
            .bind(action)
            .execute(pool)
            .await
            .unwrap();
    }
    assert_eq!(
        call(
            &app,
            &cookie,
            "POST",
            "enrolled/entry/rollback",
            Some(json!({"expected_head":1,"source":1}))
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(counts(pool).await, (1, 2, 2));
    let again: Value = sqlx::query_scalar(
        "SELECT revision FROM ops_knowledge_revisions WHERE entry_id='entry' AND version=1",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(old, again);
    let (_, page) = call(
        &reloaded,
        &cookie,
        "GET",
        "enrolled/entry/history?after=1&through=2&limit=1",
        None,
    )
    .await;
    assert_eq!(page["revisions"][0]["details"]["rollback_of"], 1);
    sqlx::query(
        "UPDATE ops_knowledge_grants SET enabled=false WHERE actor_id=$1 AND action='read'",
    )
    .bind(user)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(
        call(&app, &cookie, "GET", "enrolled/entry/history", None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        call(
            &app,
            &cookie,
            "POST",
            "enrolled/entry/rollback",
            Some(json!({"expected_head":2,"source":1}))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(counts(pool).await, (1, 2, 2));
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(user)
        .bind(first)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE ops_knowledge_grants SET expires_at=clock_timestamp()-interval '1 second' WHERE actor_id=$1 AND action='rollback'").bind(user).execute(pool).await.unwrap();
    assert_eq!(
        call(
            &app,
            &cookie,
            "POST",
            "enrolled/entry/rollback",
            Some(json!({"expected_head":2,"source":1}))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(counts(pool).await, (1, 2, 2));
    sqlx::query("UPDATE access_users SET role='agent' WHERE id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(call(&app,&cookie,"POST","enrolled/entry/revisions",Some(json!({"expected_head":2,"lesson":"Unknown","status":"NeedsCheck","reason":"EvidenceUpdate"}))).await.0,StatusCode::FORBIDDEN);
    assert_eq!(counts(pool).await, (1, 2, 2));
    let audit =
        sqlx::query("SELECT principal_kind,operation FROM ops_knowledge_audit ORDER BY version")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(audit[0].get::<String, _>("principal_kind"), "human");
    assert_eq!(audit[1].get::<String, _>("operation"), "rollback");
    for table in [
        "quality_requests",
        "traffic_observation_samples",
        "finance_ledger_events",
        "intake_jobs",
    ] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
    session_and_activity_contract(pool, &fixture, user, &token).await;
}

type SessionTimes = (chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>);

async fn history_final_check_contract(pool: &PgPool, fixture: &Fixture, user: i64, token: &str) {
    let app = app(pool, fixture);
    let cookie = format!("__Host-api_manger_session={token}");
    let digest = format!("{:x}", Sha256::digest(token));
    assert_eq!(
        call(&app, &cookie, "POST", "enrolled/history-check/revisions", Some(json!({
            "expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"
        }))).await.0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            &cookie,
            "POST",
            "enrolled/history-check/rollback",
            Some(json!({
                "expected_head":1,"source":1
            }))
        )
        .await
        .0,
        StatusCode::OK
    );
    let original = make_idle(pool, &digest).await;
    // 普通内部路径只持显式目标，不依赖 selector；仍保持固定历史边界与无写入。
    let snapshot = domain_snapshot(pool).await;
    let store = KnowledgeStore::with_trusted_evidence(pool.clone(), fixture.clone());
    let identity = RequestIdentity::from_cookie(token).unwrap();
    let page = store
        .history(
            &identity,
            &id("history-check"),
            &fixture.target,
            0,
            Some(1),
            1,
        )
        .await
        .unwrap();
    assert_eq!((page.head, page.through, page.revisions.len()), (2, 1, 1));
    assert!(page.revisions[0].details.is_some());
    assert_eq!(session_times(pool, &digest).await, original);
    assert_eq!(domain_snapshot(pool).await, snapshot);
    // 每条修订都经过既有披露端口；隐藏来源与空页均不能代替最终登记复核。
    for disclosure in ["visible", "hidden", "empty"] {
        for expiry in ["active", "enrollment", "grant", "session", "remap"] {
            let mut locker = pool.begin().await.unwrap();
            let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *locker)
                .await
                .unwrap();
            sqlx::query("SELECT id FROM ops_knowledge_entries WHERE id='history-check' FOR UPDATE")
                .fetch_one(&mut *locker)
                .await
                .unwrap();
            let snapshot = domain_snapshot(pool).await;
            let mut observer = pool.acquire().await.unwrap();
            let enrollment_calls = Arc::new(AtomicUsize::new(0));
            let (pid, mut enrolled) = watch::channel(None);
            let disclosure_calls = Arc::new(AtomicUsize::new(0));
            let mut source = fixture.clone();
            if disclosure == "hidden" {
                source.mode = 6;
            }
            let key = if disclosure == "empty" {
                "enrolled/history-check/history?after=2&through=2&limit=2"
            } else {
                "enrolled/history-check/history?through=2&limit=2"
            };
            // 快照和观测连接就绪后，用同一个数据库时钟设置期限，再立即驱动请求。
            let (created_at, last_seen_at, until): (_, _, chrono::DateTime<chrono::Utc>) =
                sqlx::query_as(
                    "WITH deadline AS (SELECT clock_timestamp() + interval '2 seconds' AS until),
                     grant_expiry AS (
                         UPDATE ops_knowledge_grants
                         SET expires_at = CASE WHEN $3 = 'grant' THEN until ELSE until + interval '1 hour' END
                         FROM deadline WHERE actor_id = $1 AND action = 'read'
                     )
                     UPDATE access_sessions SET created_at = $4,
                         last_seen_at = CASE WHEN $3 = 'session' THEN until - interval '30 minutes' ELSE $5 END
                     FROM deadline WHERE token_digest = $2
                     RETURNING created_at, last_seen_at, until",
                )
                .bind(user)
                .bind(&digest)
                .bind(expiry)
                .bind(original.0)
                .bind(original.1)
                .fetch_one(&mut *observer)
                .await
                .unwrap();
            let before: SessionTimes = (created_at, last_seen_at);
            let waiting_app = TrustedKnowledge::new(
                pool.clone(),
                HistoryEvidence {
                    fixture: source,
                    calls: disclosure_calls.clone(),
                },
                HistoryEnrollment {
                    inner: ExpiringEnrollment {
                        fixture: fixture.clone(),
                        until: if expiry == "enrollment" {
                            until
                        } else {
                            until + chrono::Duration::hours(1)
                        },
                    },
                    calls: enrollment_calls.clone(),
                    pid: pid.clone(),
                    remap: expiry == "remap",
                },
            )
            .install(api_server::router(pool.clone()));
            let mut request = std::pin::pin!(call(&waiting_app, &cookie, "GET", key, None));
            let mut wait_state = None;
            let wait_for_release = async {
                // 首次登记报告请求连接，随后确认它确实被持有知识头锁的事务阻塞。
                let observed = tokio::time::timeout(Duration::from_secs(2), async {
                    let request_pid = (*enrolled.wait_for(Option::is_some).await.unwrap()).unwrap();
                    loop {
                        wait_state = sqlx::query_as::<_, (Option<String>, Vec<i32>)>(
                            "SELECT wait_event, pg_blocking_pids(pid) FROM pg_stat_activity WHERE pid = $1",
                        )
                        .bind(request_pid)
                        .fetch_optional(&mut *observer)
                        .await
                        .unwrap_or_else(|error| {
                            panic!("{disclosure}/{expiry}: 查询请求 PID {request_pid} 的锁等待失败，阻塞事务 PID {blocker}，{error}")
                        });
                        if wait_state.as_ref().is_some_and(|(_, blocking)| blocking.contains(&blocker)) {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await;
                assert!(
                    observed.is_ok(),
                    "{disclosure}/{expiry}: 2 秒内未观察到知识头共享锁等待，请求 PID {:?}，阻塞事务 PID {blocker}，最近等待状态 {wait_state:?}",
                    *pid.borrow(),
                );
                assert_eq!(enrollment_calls.load(Ordering::SeqCst), 1);
                assert_eq!(disclosure_calls.load(Ordering::SeqCst), 0);
                if matches!(expiry, "enrollment" | "grant" | "session") {
                    // 继续驱动同一请求，确认数据库时间到期后才释放锁。
                    let expiry_check = tokio::time::timeout(Duration::from_secs(2), async {
                        loop {
                            let expired: bool = sqlx::query_scalar("SELECT clock_timestamp()>=$1")
                                .bind(until)
                                .fetch_one(&mut *observer)
                                .await
                                .unwrap();
                            if expired {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                    })
                    .await;
                    assert!(
                        expiry_check.is_ok(),
                        "{disclosure}/{expiry}: 数据库时钟未到达有效期 {until}，最近等待状态 {wait_state:?}",
                    );
                }
            };
            tokio::select! {
                biased;
                (status, response) = &mut request => {
                    panic!(
                        "{disclosure}/{expiry}: 释放知识头锁前请求已结束，HTTP {status}，错误码 {:?}，请求 PID {:?}，阻塞事务 PID {blocker}，最近等待状态 {wait_state:?}",
                        response.pointer("/error/code"), *pid.borrow(),
                    );
                }
                () = wait_for_release => {}
            }
            // SQLx 在取消显式回滚时只安排后续回滚，必须等到成功返回才能继续断言。
            fixture_sql_result(timeout(Duration::from_secs(2), locker.rollback()).await)
                .unwrap_or_else(|error| {
                    panic!("{disclosure}/{expiry}: 回滚知识头锁事务失败，阻塞事务 PID {blocker}，{error}")
                });
            let (status, response) = tokio::time::timeout(Duration::from_secs(5), request)
                .await
                .unwrap_or_else(|_| panic!("{disclosure}/{expiry}: 释放知识头锁后请求必须结束"));
            drop(observer);
            assert_eq!(
                disclosure_calls.load(Ordering::SeqCst),
                if disclosure == "empty" { 0 } else { 2 }
            );
            assert_eq!(
                enrollment_calls.load(Ordering::SeqCst),
                if expiry == "session" { 1 } else { 2 }
            );
            if expiry == "active" {
                assert_eq!(status, StatusCode::OK);
                assert_eq!(response["head"], 2);
                assert_eq!(response["through"], 2);
                let revisions = response["revisions"].as_array().unwrap();
                assert_eq!(revisions.len(), if disclosure == "empty" { 0 } else { 2 });
                for (index, revision) in revisions.iter().enumerate() {
                    assert_eq!(revision["number"], index + 1);
                    assert_eq!(revision.as_object().unwrap().len(), 4);
                    if disclosure == "hidden" {
                        assert!(revision["details"].is_null());
                    } else {
                        assert!(revision["details"].is_object());
                    }
                }
            } else {
                let (expected, code) = if expiry == "session" {
                    (StatusCode::UNAUTHORIZED, "unauthenticated")
                } else {
                    (StatusCode::FORBIDDEN, "forbidden")
                };
                assert_eq!(status, expected, "{disclosure}/{expiry}");
                assert_eq!(response["error"]["code"], code);
                assert_eq!(response.as_object().unwrap().len(), 1);
                assert!(response.get("revisions").is_none());
                assert!(response.get("head").is_none());
            }
            assert_eq!(session_times(pool, &digest).await, before);
            assert_eq!(domain_snapshot(pool).await, snapshot);
        }
    }
}

async fn domain_snapshot(pool: &PgPool) -> Vec<Value> {
    let mut snapshot = Vec::new();
    for table in [
        "ops_knowledge_entries",
        "ops_knowledge_revisions",
        "ops_knowledge_audit",
        "access_business_audit",
        "quality_requests",
        "traffic_observation_samples",
        "finance_ledger_events",
        "intake_jobs",
    ] {
        snapshot.push(sqlx::query_scalar::<_, Value>(&format!(
            "SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t)::text),'[]'::jsonb) FROM {table} t"
        )).fetch_one(pool).await.unwrap());
    }
    snapshot
}

async fn entry_index_contract(
    pool: &PgPool,
    fixture: &Fixture,
    user: i64,
    token: &str,
    other: i64,
) {
    let app = app(pool, fixture);
    let cookie = format!("__Host-api_manger_session={token}");
    let digest = format!("{:x}", Sha256::digest(token));
    let instance = fixture.target.instance.as_str().parse::<i64>().unwrap();
    let index: String = sqlx::query_scalar("SELECT indexdef FROM pg_indexes WHERE schemaname=current_schema() AND indexname='ops_knowledge_entry_scope_index'")
        .fetch_one(pool).await.unwrap();
    assert!(index.contains("instance_id, channel_id, group_id, model_id, id COLLATE \"C\""));
    assert!(index.contains("WHERE (head > 0)"));
    assert_eq!(
        call(&app, &cookie, "GET", "enrolled/entries", None).await,
        (StatusCode::OK, json!({"items":[],"next":null}))
    );
    let empty_cursor = call(&app, &cookie, "GET", "enrolled/entries?after=A", None).await;
    assert_eq!(empty_cursor.0, StatusCode::UNPROCESSABLE_ENTITY);

    // 使用正式写事务建立完整修订和审计，保留全部候选约束与触发器。
    let keys = ["A", "B", "Z", "_", "a", "aa", "b", "c", "d", "e", "f", "z"];
    let body = json!({"expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"});
    for key in keys {
        assert_eq!(
            call(
                &app,
                &cookie,
                "POST",
                &format!("enrolled/{key}/revisions"),
                Some(body.clone())
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        call(
            &app,
            &cookie,
            "POST",
            "enrolled/A/rollback",
            Some(json!({"expected_head":1,"source":1}))
        )
        .await
        .0,
        StatusCode::OK
    );
    sqlx::query("INSERT INTO catalog_lines(id,group_id,model_key,model_name) VALUES('line-other','group','model-other','same-name')")
        .execute(pool).await.unwrap();
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(user)
        .bind(other)
        .execute(pool)
        .await
        .unwrap();
    for part in 0..4 {
        let mut target = fixture.target.clone();
        match part {
            0 => target.instance = id(&other.to_string()),
            1 => target.channel = id("line-other"),
            2 => target.group = id("group-other"),
            _ => target.model = id("model-other"),
        }
        // 合成组合根为每个种子明确授予写资格；查询仍只授权原登记。
        for action in ["read", "confirm"] {
            sqlx::query("INSERT INTO ops_knowledge_grants(actor_id,instance_id,channel_id,group_id,model_id,action,expires_at,enabled) VALUES($1,$2,$3,$4,$5,$6,clock_timestamp()+interval '1 hour',true)")
                .bind(user).bind(target.instance.as_str().parse::<i64>().unwrap())
                .bind(target.channel.as_str()).bind(target.group.as_str()).bind(target.model.as_str()).bind(action)
                .execute(pool).await.unwrap();
        }
        let mut source = fixture.clone();
        source.target = target.clone();
        KnowledgeStore::with_trusted_evidence(pool.clone(), source)
            .write_human(
                &RequestIdentity::from_cookie(token).unwrap(),
                Write {
                    id: id(&format!("A-foreign-{part}")),
                    target: target.clone(),
                    expected_head: 0,
                    expected_business_version: 1,
                    expected_evidence_version: 1,
                    operation: Operation::Append(knowledge::Change {
                        lesson: knowledge::Lesson::ReviewQuality,
                        status: knowledge::Status::Reviewed,
                        reason: knowledge::Reason::UserConfirmation,
                    }),
                },
            )
            .await
            .unwrap();
    }
    let before = make_idle(pool, &digest).await;
    let snapshot = domain_snapshot(pool).await;
    let (status, first) = call(&app, &cookie, "GET", "enrolled/entries", None).await;
    assert_eq!(status, StatusCode::OK);
    let without_evidence = TrustedKnowledge::new(pool.clone(), Unconfigured, fixture.clone())
        .install(api_server::router(pool.clone()));
    assert_eq!(
        call(&without_evidence, &cookie, "GET", "enrolled/entries", None).await,
        (StatusCode::OK, first.clone())
    );
    assert_eq!(
        first,
        json!({"items":keys[..10].iter().map(|key| json!({"entry":key,"head":if *key == "A" {2} else {1}})).collect::<Vec<_>>(),"next":"e"})
    );
    assert_eq!(
        call(&app, &cookie, "GET", "enrolled/entries?after=e", None).await,
        (
            StatusCode::OK,
            json!({"items":[{"entry":"f","head":1},{"entry":"z","head":1}],"next":null})
        )
    );
    assert_eq!(
        call(&app, &cookie, "GET", "enrolled/entries?after=z", None).await,
        (StatusCode::OK, json!({"items":[],"next":null}))
    );
    let mut collected = Vec::new();
    let mut after = None;
    loop {
        let key = after
            .as_ref()
            .map_or("enrolled/entries?limit=1".to_owned(), |key| {
                format!("enrolled/entries?limit=1&after={key}")
            });
        let (status, page) = call(&app, &cookie, "GET", &key, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page.as_object().unwrap().len(), 2);
        let item = &page["items"][0];
        assert_eq!(item.as_object().unwrap().len(), 2);
        assert!(item["head"].as_u64().unwrap() > 0);
        let entry = item["entry"].as_str().unwrap().to_owned();
        collected.push(entry.clone());
        after = page["next"].as_str().map(str::to_owned);
        if after.is_none() {
            break;
        }
        assert_eq!(after.as_deref(), Some(entry.as_str()));
        assert!(collected.len() < keys.len());
    }
    assert_eq!(collected, keys);
    for key in [
        "absent",
        "A-foreign-0",
        "A-foreign-1",
        "A-foreign-2",
        "A-foreign-3",
    ] {
        assert_eq!(
            call(
                &app,
                &cookie,
                "GET",
                &format!("enrolled/entries?after={key}"),
                None
            )
            .await,
            empty_cursor
        );
    }
    // 查询计划必须使用精确范围索引与 keyset，下一个隐藏条目不进入响应。
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL enable_seqscan=off")
        .execute(&mut *tx)
        .await
        .unwrap();
    let plan: Value = sqlx::query_scalar("EXPLAIN (FORMAT JSON) SELECT id,head FROM ops_knowledge_entries WHERE instance_id=$1 AND channel_id='line' AND group_id='group' AND model_id='model' AND head>0 AND id COLLATE \"C\">'A' ORDER BY id COLLATE \"C\" LIMIT 2 FOR SHARE")
        .bind(instance).fetch_one(&mut *tx).await.unwrap();
    let plan = plan.to_string();
    for expected in [
        "ops_knowledge_entry_scope_index",
        "Index Cond",
        "instance_id",
        "channel_id",
        "group_id",
        "model_id",
    ] {
        assert!(plan.contains(expected), "{plan}");
    }
    tx.rollback().await.unwrap();

    let followup = "enrolled/entries?limit=1&after=A";
    for statement in [
        "UPDATE ops_knowledge_grants SET enabled=false WHERE actor_id=$1 AND action='read'",
        "UPDATE ops_knowledge_grants SET expires_at=clock_timestamp()-interval '1 second' WHERE actor_id=$1 AND action='read'",
    ] {
        sqlx::query(statement)
            .bind(user)
            .execute(pool)
            .await
            .unwrap();
        for cursor in [
            followup,
            "enrolled/entries?after=absent",
            "enrolled/entries?after=A-foreign-1",
        ] {
            assert_eq!(
                call(&app, &cookie, "GET", cursor, None).await.0,
                StatusCode::FORBIDDEN
            );
        }
        sqlx::query("UPDATE ops_knowledge_grants SET enabled=true,expires_at=clock_timestamp()+interval '1 hour' WHERE actor_id=$1 AND action='read'")
            .bind(user).execute(pool).await.unwrap();
    }
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2")
        .bind(user)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        call(&app, &cookie, "GET", followup, None).await.0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(user)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE access_users SET role='agent' WHERE id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        call(&app, &cookie, "GET", followup, None).await.0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE access_users SET role='administrator' WHERE id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE catalog_lines SET model_key='model-altered' WHERE id='line'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        call(&app, &cookie, "GET", followup, None).await.0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE catalog_lines SET model_key='model' WHERE id='line'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(session_times(pool, &digest).await, before);
    for column in ["last_seen_at", "created_at"] {
        sqlx::query(&format!("UPDATE access_sessions SET {column}=clock_timestamp()-interval '13 hours' WHERE token_digest=$1"))
            .bind(&digest).execute(pool).await.unwrap();
        let expired = session_times(pool, &digest).await;
        assert_eq!(
            call(&app, &cookie, "GET", followup, None).await.0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(session_times(pool, &digest).await, expired);
        sqlx::query(
            "UPDATE access_sessions SET created_at=$2,last_seen_at=$3 WHERE token_digest=$1",
        )
        .bind(&digest)
        .bind(before.0)
        .bind(before.1)
        .execute(pool)
        .await
        .unwrap();
    }
    // 来源披露单独撤销：列表仍只给定位键与头；历史原有整段隐藏语义保持不变。
    let mut source = fixture.clone();
    source.mode = 6;
    let source_app = self::app(pool, &source);
    let visible = call(&source_app, &cookie, "GET", "enrolled/A/history", None)
        .await
        .1;
    assert!(visible["revisions"][0]["details"].is_object());
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2")
        .bind(user)
        .bind(other)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        call(&source_app, &cookie, "GET", "enrolled/entries", None).await,
        (StatusCode::OK, first)
    );
    let hidden = call(&source_app, &cookie, "GET", "enrolled/A/history", None)
        .await
        .1;
    assert_eq!(hidden["head"], visible["head"]);
    assert_eq!(hidden["through"], visible["through"]);
    for revision in hidden["revisions"].as_array().unwrap() {
        assert!(revision["details"].is_null());
        assert_eq!(revision.as_object().unwrap().len(), 4);
    }
    entry_index_checks_expiry_after_waiting(pool, fixture, &app, &cookie, user, &digest).await;
    assert_eq!(session_times(pool, &digest).await, before);
    assert_eq!(domain_snapshot(pool).await, snapshot);
}

async fn entry_index_checks_expiry_after_waiting(
    pool: &PgPool,
    fixture: &Fixture,
    app: &Router,
    cookie: &str,
    user: i64,
    digest: &str,
) {
    let original = session_times(pool, digest).await;
    // 在条目读取处阻塞，使权限/会话在首次授权通过后、提交前到期。
    for expiry in ["grant", "session", "enrollment"] {
        let mut waiting_app = app.clone();
        if expiry == "session" {
            sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '29 minutes 59 seconds' WHERE token_digest=$1")
                .bind(digest).execute(pool).await.unwrap();
        } else if expiry == "grant" {
            sqlx::query("UPDATE ops_knowledge_grants SET expires_at=clock_timestamp()+interval '1 second' WHERE actor_id=$1 AND action='read'")
                .bind(user).execute(pool).await.unwrap();
        } else {
            let until = sqlx::query_scalar("SELECT clock_timestamp()+interval '1 second'")
                .fetch_one(pool)
                .await
                .unwrap();
            waiting_app = TrustedKnowledge::new(
                pool.clone(),
                fixture.clone(),
                ExpiringEnrollment {
                    fixture: fixture.clone(),
                    until,
                },
            )
            .install(api_server::router(pool.clone()));
        }
        let times = session_times(pool, digest).await;
        let mut locker = pool.begin().await.unwrap();
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *locker)
            .await
            .unwrap();
        sqlx::query("SELECT id FROM ops_knowledge_entries WHERE id='A' FOR UPDATE")
            .fetch_one(&mut *locker)
            .await
            .unwrap();
        let waiting_cookie = cookie.to_owned();
        let request = tokio::spawn(async move {
            call(
                &waiting_app,
                &waiting_cookie,
                "GET",
                "enrolled/entries?limit=1",
                None,
            )
            .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let blocked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE $1=ANY(pg_blocking_pids(pid)))")
                    .bind(pid).fetch_one(pool).await.unwrap();
                if blocked { break; }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }).await.expect("确认读取已通过首次授权并阻塞在条目共享锁");
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        locker.rollback().await.unwrap();
        let (status, response) = request.await.unwrap();
        let (expected, code) = if expiry == "session" {
            (StatusCode::UNAUTHORIZED, "unauthenticated")
        } else {
            (StatusCode::FORBIDDEN, "forbidden")
        };
        assert_eq!(status, expected);
        assert_eq!(response["error"]["code"], code);
        assert_eq!(session_times(pool, digest).await, times);
        sqlx::query("UPDATE ops_knowledge_grants SET expires_at=clock_timestamp()+interval '1 hour' WHERE actor_id=$1 AND action='read'")
            .bind(user).execute(pool).await.unwrap();
        sqlx::query(
            "UPDATE access_sessions SET created_at=$2,last_seen_at=$3 WHERE token_digest=$1",
        )
        .bind(digest)
        .bind(original.0)
        .bind(original.1)
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn session_times(pool: &PgPool, digest: &str) -> SessionTimes {
    sqlx::query_as("SELECT created_at,last_seen_at FROM access_sessions WHERE token_digest=$1")
        .bind(digest)
        .fetch_one(pool)
        .await
        .unwrap()
}
async fn make_idle(pool: &PgPool, digest: &str) -> SessionTimes {
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '2 minutes' WHERE token_digest=$1")
        .bind(digest).execute(pool).await.unwrap();
    session_times(pool, digest).await
}
async fn assert_session_error(app: &Router, cookie: &str, expected: StatusCode, code: &str) {
    for (method, key, body) in [
        ("GET", "enrolled/entries?limit=1&after=A", None),
        ("GET", "enrolled/activity/history", None),
        (
            "POST",
            "enrolled/activity/revisions",
            Some(
                json!({"expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"}),
            ),
        ),
        (
            "POST",
            "enrolled/activity/rollback",
            Some(json!({"expected_head":1,"source":1})),
        ),
    ] {
        let (status, response) = call(app, cookie, method, key, body).await;
        assert_eq!(status, expected);
        assert_eq!(response["error"]["code"], code);
        if !cookie.is_empty() {
            assert!(!response.to_string().contains(cookie));
        }
    }
}

async fn session_and_activity_contract(pool: &PgPool, fixture: &Fixture, user: i64, token: &str) {
    let app = app(pool, fixture);
    let cookie = format!("__Host-api_manger_session={token}");
    let digest = format!("{:x}", Sha256::digest(token.as_bytes()));
    let initial_counts = counts(pool).await;
    // 恢复原合成操作者的精确资格；无需创建任何新提供方或生产登记。
    sqlx::query("UPDATE access_users SET role='administrator' WHERE id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE ops_knowledge_grants SET enabled=true,expires_at=clock_timestamp()+interval '1 hour' WHERE actor_id=$1")
        .bind(user).execute(pool).await.unwrap();
    assert_session_error(&app, "", StatusCode::UNAUTHORIZED, "unauthenticated").await;
    assert_session_error(
        &app,
        "__Host-api_manger_session=malformed",
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
    )
    .await;
    assert_session_error(
        &app,
        &format!("__Host-api_manger_session={}", "b".repeat(64)),
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
    )
    .await;
    for update in [
        "UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '31 minutes' WHERE token_digest=$1",
        "UPDATE access_sessions SET created_at=clock_timestamp()-interval '13 hours' WHERE token_digest=$1",
        "UPDATE access_sessions SET session_version=session_version+1 WHERE token_digest=$1",
    ] {
        sqlx::query(update)
            .bind(&digest)
            .execute(pool)
            .await
            .unwrap();
        let times = session_times(pool, &digest).await;
        assert_session_error(&app, &cookie, StatusCode::UNAUTHORIZED, "unauthenticated").await;
        assert_eq!(session_times(pool, &digest).await, times);
        sqlx::query("UPDATE access_sessions SET created_at=clock_timestamp(),last_seen_at=clock_timestamp()-interval '2 minutes',session_version=1 WHERE token_digest=$1")
            .bind(&digest).execute(pool).await.unwrap();
    }
    // 注销/删除和账号会话版本变化同样必须让前端结束会话，而非误报权限不足。
    sqlx::query("DELETE FROM access_sessions WHERE token_digest=$1")
        .bind(&digest)
        .execute(pool)
        .await
        .unwrap();
    assert_session_error(&app, &cookie, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    sqlx::query(
        "INSERT INTO access_sessions(token_digest,actor_id,session_version) VALUES($1,$2,1)",
    )
    .bind(&digest)
    .bind(user)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE access_users SET session_version=2 WHERE id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    assert_session_error(&app, &cookie, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    sqlx::query("UPDATE access_users SET session_version=1 WHERE id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    let before = make_idle(pool, &digest).await;
    sqlx::query("DELETE FROM access_grants WHERE actor_id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    assert_session_error(&app, &cookie, StatusCode::FORBIDDEN, "forbidden").await;
    assert_eq!(session_times(pool, &digest).await, before);
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(user)
        .bind(fixture.target.instance.as_str().parse::<i64>().unwrap())
        .execute(pool)
        .await
        .unwrap();
    for action in ["read", "confirm", "rollback"] {
        sqlx::query(
            "UPDATE ops_knowledge_grants SET enabled=false WHERE actor_id=$1 AND action=$2",
        )
        .bind(user)
        .bind(action)
        .execute(pool)
        .await
        .unwrap();
        let before = make_idle(pool, &digest).await;
        let (method, key, body) = match action {
            "read" => ("GET", "enrolled/activity/history", None),
            "confirm" => (
                "POST",
                "enrolled/activity/revisions",
                Some(
                    json!({"expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"}),
                ),
            ),
            _ => (
                "POST",
                "enrolled/entry/rollback",
                Some(json!({"expected_head":2,"source":1})),
            ),
        };
        let (status, response) = call(&app, &cookie, method, key, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(response["error"]["code"], "forbidden");
        assert_eq!(session_times(pool, &digest).await, before);
        sqlx::query("UPDATE ops_knowledge_grants SET enabled=true WHERE actor_id=$1 AND action=$2")
            .bind(user)
            .bind(action)
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE access_users SET role='agent' WHERE id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    assert_session_error(&app, &cookie, StatusCode::FORBIDDEN, "forbidden").await;
    sqlx::query("UPDATE access_users SET role='administrator' WHERE id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    let before = make_idle(pool, &digest).await;
    let mut denied = fixture.clone();
    denied.mode = 5;
    let (status, response) = call(&self::app(pool,&denied),&cookie,"POST","enrolled/activity/revisions",Some(json!({"expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(response["error"]["code"], "forbidden");
    assert_eq!(session_times(pool, &digest).await, before);
    assert_eq!(counts(pool).await, initial_counts);
    let mut expired = fixture.clone();
    expired.mode = 2;
    let (status, response) = call(&self::app(pool,&expired),&cookie,"POST","enrolled/activity/revisions",Some(json!({"expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"}))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(response["error"]["code"], "evidence_insufficient");
    assert_eq!(session_times(pool, &digest).await, before);
    assert_eq!(counts(pool).await, initial_counts);
    // 成功追加与回退计入显式活动；GET、CAS 失败不续期，绝对起始时间不改变。
    let append = json!({"expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"});
    assert_eq!(
        call(
            &app,
            &cookie,
            "POST",
            "enrolled/activity/revisions",
            Some(append.clone())
        )
        .await
        .0,
        StatusCode::OK
    );
    let after = session_times(pool, &digest).await;
    assert_eq!(after.0, before.0);
    assert!(after.1 > before.1);
    let before = make_idle(pool, &digest).await;
    assert_eq!(
        call(&app, &cookie, "GET", "enrolled/activity/history", None)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(session_times(pool, &digest).await, before);
    assert_eq!(
        call(
            &app,
            &cookie,
            "POST",
            "enrolled/activity/revisions",
            Some(append)
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(session_times(pool, &digest).await, before);
    assert_eq!(
        call(
            &app,
            &cookie,
            "POST",
            "enrolled/activity/rollback",
            Some(json!({"expected_head":1,"source":1}))
        )
        .await
        .0,
        StatusCode::OK
    );
    let after = session_times(pool, &digest).await;
    assert_eq!(after.0, before.0);
    assert!(after.1 > before.1);
    // 一分钟内的下一次成功写入仍保存修订，但不能重复刷新活动时间。
    assert_eq!(
        call(
            &app,
            &cookie,
            "POST",
            "enrolled/activity/rollback",
            Some(json!({"expected_head":2,"source":1}))
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(session_times(pool, &digest).await, after);
    let before = make_idle(pool, &digest).await;
    let stable_counts = counts(pool).await;
    // 提交时触发失败：即使活动 UPDATE 已执行，也必须和修订、审计一起回滚。
    sqlx::raw_sql("CREATE FUNCTION fixture_reject_activity_commit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.entry_id='activity' THEN RAISE EXCEPTION 'fixture commit rejected'; END IF; RETURN NULL; END $$; CREATE CONSTRAINT TRIGGER fixture_activity_commit AFTER INSERT ON ops_knowledge_audit DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fixture_reject_activity_commit()")
        .execute(pool).await.unwrap();
    let (status, response) = call(
        &app,
        &cookie,
        "POST",
        "enrolled/activity/rollback",
        Some(json!({"expected_head":3,"source":1})),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response["error"]["code"], "knowledge_unavailable");
    assert_eq!(session_times(pool, &digest).await, before);
    assert_eq!(counts(pool).await, stable_counts);
}
