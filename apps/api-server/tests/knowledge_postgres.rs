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
impl VerifiedEvidence for Fixture {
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
        _: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        refs: &[EvidenceRef],
    ) -> Result<bool, Error> {
        assert_eq!(access.purpose(), EvidencePurpose::DiscloseHistory);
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
    assert!(
        cfg!(target_os = "linux") && std::env::var_os("CI").is_some(),
        "仅后续 Linux 隔离 CI 运行"
    );
    let root = PgPoolOptions::new()
        .max_connections(2)
        .connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let schema = format!(
        "knowledge_http_{}",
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
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    let inner = pool.clone();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(50),
        tokio::spawn(async move { contract(&inner).await }),
    )
    .await;
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await
        .unwrap();
    root.close().await;
    result.expect("执行不超过50秒").expect("合成事务回归");
}
async fn contract(pool: &PgPool) {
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
