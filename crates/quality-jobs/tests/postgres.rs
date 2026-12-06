#![cfg(feature = "postgres-integration")]
use api_manger_access::authorization::RequestIdentity;
use api_manger_quality::{
    AuthorizedTarget, AuthorizedTargetPort, CachePolicy, Capabilities, CheckKind, ModelBinding,
    QualityExecutor, Reason,
};
use api_manger_quality_jobs::{Error, QualityJobs, domain::*};
use axum::{Json, Router, extract::State, routing::post};
use chrono::{TimeZone, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

#[path = "support/comparison.rs"]
mod comparison;

static NEXT_TEST_SCHEMA: AtomicU64 = AtomicU64::new(0);

/// ASCII 小写、定长字段；PID 隔开进程，原子序号隔开同进程并发测试。
fn test_schema_name(prefix: &str, process_id: u32, sequence: u64) -> String {
    assert!(matches!(prefix, "quality" | "quality_empty"));
    let name = format!("{prefix}_{process_id:x}_{sequence:x}");
    assert!(name.len() <= 63);
    name
}

fn next_test_schema(prefix: &str) -> String {
    let sequence = NEXT_TEST_SCHEMA
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
            value.checked_add(1)
        })
        .expect("测试 schema 序号耗尽");
    test_schema_name(prefix, std::process::id(), sequence)
}

#[test]
fn schema_names_are_distinct_without_clock_resolution() {
    // 这些固定输入代表完全相同的时钟瞬间；命名函数根本不依赖时钟。
    let first = test_schema_name("quality", 1234, 7);
    let concurrent_same_process = test_schema_name("quality", 1234, 8);
    let concurrent_other_process = test_schema_name("quality", 1235, 7);
    assert_ne!(first, concurrent_same_process);
    assert_ne!(first, concurrent_other_process);
    for name in [first, concurrent_same_process, concurrent_other_process] {
        assert!(name.len() <= 63);
        assert!(
            name.bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        );
    }
}

struct Fixture {
    root: PgPool,
    pool: PgPool,
    schema: String,
    admin: QualityJobs,
    worker: QualityJobs,
    actor: i64,
    instance: i64,
}
impl Fixture {
    async fn new() -> Self {
        let root = api_manger_runtime::DatabaseConfig::from_env()
            .expect("仅 CI 提供隔离 PostgreSQL")
            .pool();
        let schema = next_test_schema("quality");
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&root)
            .await
            .unwrap();
        let search = format!("SET search_path TO {schema}");
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .after_connect(move |conn, _| {
                let search = search.clone();
                Box::pin(async move {
                    sqlx::query(&search).execute(conn).await?;
                    Ok(())
                })
            })
            .connect_with((*root.connect_options()).clone())
            .await
            .unwrap();
        // 同一次隔离用例覆盖旧组合候选升级；空库在另一个测试中覆盖。
        let mut old = sqlx::migrate!("../../migrations");
        old.migrations = Cow::Owned(
            old.iter()
                .filter(|m| m.version <= 202612060004)
                .cloned()
                .collect(),
        );
        old.run(&pool).await.unwrap();
        let all = sqlx::migrate!("../../migrations");
        all.run(&pool).await.unwrap();
        all.run(&pool).await.unwrap();
        let actor:i64=sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) VALUES('quality-admin','synthetic-hash','administrator') RETURNING id").fetch_one(&pool).await.unwrap();
        let instance: i64 = sqlx::query_scalar(
            "INSERT INTO access_instances(display_name) VALUES('合成质量实例') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        for permission in ["read", "configure"] {
            sqlx::query(
                "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,$3)",
            )
            .bind(actor)
            .bind(instance)
            .bind(permission)
            .execute(&pool)
            .await
            .unwrap();
        }
        let token = "a".repeat(64);
        sqlx::query(
            "INSERT INTO access_sessions(token_digest,actor_id,session_version) VALUES($1,$2,1)",
        )
        .bind(format!("{:x}", Sha256::digest(token.as_bytes())))
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::raw_sql("INSERT INTO catalog_sites(id,name,entry_url,collected,authorization_state) VALUES('site','合成站点','https://fixture.invalid',true,'authorized'); INSERT INTO catalog_groups(id,site_id,upstream_key,name,listed,category_key) VALUES('group','site','stable-group','合成分组',true,'codex');").execute(&pool).await.unwrap();
        let admin =
            QualityJobs::authorized(pool.clone(), RequestIdentity::from_cookie(&token).unwrap());
        let worker = QualityJobs::worker(pool.clone());
        Self {
            root,
            pool,
            schema,
            admin,
            worker,
            actor,
            instance,
        }
    }
    async fn line(&self, id: &str) -> TargetSnapshot {
        sqlx::query("INSERT INTO catalog_lines(id,group_id,model_key,model_name,listed) VALUES($1,'group',$1,$1,true)").bind(id).execute(&self.pool).await.unwrap();
        let quote = format!("quote-{id}");
        sqlx::query("INSERT INTO catalog_quotes(id,line_id,nominal_multiplier,already_effective,currency,billing_unit,checked_at,valid_until,rank_multiplier,rank_ready) VALUES($1,$2,1,true,'CNY','token_reference',clock_timestamp()-interval '1 minute',clock_timestamp()+interval '1 hour',1,true)").bind(&quote).bind(id).execute(&self.pool).await.unwrap();
        sqlx::query("UPDATE catalog_lines SET current_quote_id=$2 WHERE id=$1")
            .bind(id)
            .bind(&quote)
            .execute(&self.pool)
            .await
            .unwrap();
        let s = TargetSnapshot {
            binding: ModelBinding {
                line_id: id.into(),
                group_id: "group".into(),
                request_model: id.into(),
                expected_model: format!("canonical-{id}"),
                mapping_version: "mapping-v1".into(),
            },
            site_id: "site".into(),
            site_version: 1,
            line_version: 1,
            classification_version: 1,
            authorization_version: 1,
            quote_id: quote,
            registration_version: 1,
            instance_id: Some(self.instance),
            upstream_target_id: None,
            credential_id: None,
            credential_version: None,
            source: Source::ProtocolFixture,
            authorized: true,
            periodic_allowed: true,
            validator_configured: true,
            credential_ready: true,
            request_token_ceiling: 4096,
            request_cost_micros_cny: 1,
            billing_version: "synthetic-ceiling-v1".into(),
            expires_at: Utc.timestamp_opt(Utc::now().timestamp() + 3600, 0).unwrap(),
        };
        self.register(&s).await;
        s
    }
    async fn register(&self, s: &TargetSnapshot) {
        let mut tx = self.pool.begin().await.unwrap();
        sqlx::query("INSERT INTO quality_targets(line_id,current_version) VALUES($1,$2) ON CONFLICT(line_id) DO UPDATE SET current_version=excluded.current_version").bind(&s.binding.line_id).bind(s.registration_version).execute(&mut *tx).await.unwrap();
        sqlx::query("INSERT INTO quality_target_versions(line_id,version,instance_id,snapshot,expires_at) VALUES($1,$2,$3,$4,$5)").bind(&s.binding.line_id).bind(s.registration_version).bind(s.instance_id).bind(serde_json::to_value(s).unwrap()).bind(s.expires_at).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }
    async fn enqueue(&self, key: &str, plan: PlanSpec) -> Value {
        self.admin
            .save(
                key,
                SavePlan {
                    expected_version: 0,
                    spec: plan,
                },
            )
            .await
            .unwrap();
        self.admin
            .enqueue(
                key,
                Enqueue {
                    expected_version: 1,
                    operation_key: "manual-1".into(),
                },
            )
            .await
            .unwrap()
    }
    async fn cleanup(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.root)
            .await
            .unwrap();
        self.root.close().await;
    }
}
fn plan(lines: &[&str]) -> PlanSpec {
    PlanSpec {
        name: "合成协议计划".into(),
        enabled: true,
        selections: lines
            .iter()
            .map(|line| Selection {
                line_id: (*line).into(),
                group_id: "group".into(),
                checks: vec![
                    CheckSelection {
                        kind: CheckKind::Availability,
                        required: true,
                        samples: 1,
                        minimum_samples: 1,
                    },
                    CheckSelection {
                        kind: CheckKind::Candy,
                        required: true,
                        samples: 1,
                        minimum_samples: 1,
                    },
                    CheckSelection {
                        kind: CheckKind::CacheStability,
                        required: true,
                        samples: 3,
                        minimum_samples: 3,
                    },
                ],
            })
            .collect(),
        rounds: 2,
        interval_seconds: 1,
        minimum_observation_seconds: 1,
        sample_observation_ms: 0,
        periodic_seconds: None,
        maximum_concurrency: 2,
        round_requests: 8,
        round_timeout_seconds: 5,
        request_timeout_seconds: 1,
        line_budget: Budget {
            requests: 100,
            tokens: 409600,
            cost_micros_cny: 100,
        },
        plan_budget: Budget {
            requests: 100,
            tokens: 409600,
            cost_micros_cny: 100,
        },
        cache_policy: Some(CachePolicy {
            minimum_hits: 1,
            maximum_latency_ms: 1000,
        }),
    }
}
fn one(lines: &[&str]) -> PlanSpec {
    let mut spec = plan(lines);
    spec.rounds = 1;
    spec.minimum_observation_seconds = 0;
    for s in &mut spec.selections {
        s.checks.truncate(1)
    }
    spec
}
#[derive(Clone)]
struct Port {
    base: String,
}
impl AuthorizedTargetPort for Port {
    async fn authorize(&self, binding: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
        AuthorizedTarget::protocol_fixture(
            binding.clone(),
            &self.base,
            "synthetic-only".into(),
            Capabilities {
                text: true,
                html_drawing: false,
                image_generation: false,
            },
        )
    }
}
async fn upstream(State(count): State<Arc<AtomicUsize>>, Json(body): Json<Value>) -> Json<Value> {
    count.fetch_add(1, Ordering::SeqCst);
    if body["model"] == "unknown" || body["model"] == "restart" {
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    let prompt = body["messages"][0]["content"].as_str().unwrap();
    let content = if prompt.starts_with('有') {
        if body["model"] == "bad" { "0" } else { "27" }
    } else {
        "OK"
    };
    Json(
        json!({"choices":[{"message":{"content":content},"finish_reason":"stop"}],"usage":{"prompt_tokens":4,"prompt_tokens_details":{"cached_tokens":2}}}),
    )
}
async fn server() -> (Port, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route("/v1/chat/completions", post(upstream))
        .with_state(count.clone());
    let handle = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (
        Port {
            base: format!("http://{addr}/v1"),
        },
        count,
        handle,
    )
}
fn job_id(result: &Value, index: usize) -> String {
    result["items"][index]["id"].as_str().unwrap().into()
}
async fn until_count(count: &AtomicUsize, wanted: usize) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while count.load(Ordering::SeqCst) < wanted {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn durable_protocol_jobs_budgets_fences_and_authorization() {
    // CI 外层 55 秒；此用例自身 45 秒。没有生产账号、数据或下游。
    tokio::time::timeout(Duration::from_secs(45), exercise())
        .await
        .unwrap();
}
async fn exercise() {
    let f = Fixture::new().await;
    let (port, count, server) = server().await;
    let executor = QualityExecutor::new(4).unwrap();
    for line in [
        "good",
        "bad",
        "cancel",
        "revoke",
        "budget_a",
        "budget_b",
        "unknown",
        "restart",
        "scope",
        "periodic",
        "unpriced",
        "unconfigured",
    ] {
        f.line(line).await;
    }
    let initial = f.enqueue("quality", plan(&["good", "bad"])).await;
    let replay = f
        .admin
        .enqueue(
            "quality",
            Enqueue {
                expected_version: 1,
                operation_key: "manual-1".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(initial, replay);
    assert_eq!(
        f.admin
            .save(
                "quality",
                SavePlan {
                    expected_version: 0,
                    spec: plan(&["good"])
                }
            )
            .await,
        Err(Error::Conflict)
    );
    let a = f.worker.claim().await.unwrap().unwrap();
    let b = f.worker.claim().await.unwrap().unwrap();
    let (ra, rb) = tokio::join!(
        f.worker.execute(&a, &executor, &port),
        f.worker.execute(&b, &executor, &port)
    );
    ra.unwrap();
    rb.unwrap();
    tokio::time::sleep(Duration::from_millis(1050)).await;
    let c = f.worker.claim().await.unwrap().unwrap();
    assert_eq!(c.snapshot.binding.line_id, "good");
    assert_eq!(c.round, 2);
    f.worker.execute(&c, &executor, &port).await.unwrap();
    let history = f
        .admin
        .history(
            "quality",
            History {
                source: Some(Source::ProtocolFixture),
                ..History::default()
            },
        )
        .await
        .unwrap();
    assert_public_projection(&history);
    assert_eq!(history["items"].as_array().unwrap().len(), 3);
    for item in history["items"].as_array().unwrap() {
        assert_eq!(item["source"], "protocol_fixture");
        assert!(
            item["evidence"]["checks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|c| c["samples"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|s| s["request_attempted"] == true))
        );
    }
    assert_eq!(count.load(Ordering::SeqCst), 15);
    let op = f
        .admin
        .operation(initial["id"].as_str().unwrap())
        .await
        .unwrap();
    let good = op["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["line_id"] == "good")
        .unwrap();
    let bad = op["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["line_id"] == "bad")
        .unwrap();
    assert_eq!(good["reason"], "rounds_completed");
    assert_eq!(bad["reason"], "checks_not_passed");
    assert_eq!(
        f.admin
            .candidate(good["id"].as_str().unwrap())
            .await
            .unwrap()["status"],
        "synthetic_evidence"
    );
    assert!(
        f.admin
            .history(
                "quality",
                History {
                    source: Some(Source::AuthorizedTrial),
                    ..History::default()
                }
            )
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let page = f
        .admin
        .history(
            "quality",
            History {
                limit: Some(1),
                ..History::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        f.admin
            .history(
                "quality",
                History {
                    after: page["next_after"].as_i64(),
                    ..History::default()
                }
            )
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    // 不可变证据与计划版本由数据库约束保护。
    assert!(
        sqlx::query("UPDATE quality_rounds SET outcome='passed'")
            .execute(&f.pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query("UPDATE quality_plan_versions SET spec='{}'")
            .execute(&f.pool)
            .await
            .is_err()
    );

    let before = count.load(Ordering::SeqCst);
    let result = f.enqueue("cancel", one(&["cancel"])).await;
    let claim = f.worker.claim().await.unwrap().unwrap();
    f.admin
        .cancel(
            &job_id(&result, 0),
            Cancel {
                expected_fence: claim.fence,
            },
        )
        .await
        .unwrap();
    f.worker.execute(&claim, &executor, &port).await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), before);
    // 撤销实例管理授权后，已领取任务也不能调用。
    let result = f.enqueue("scope", one(&["scope"])).await;
    let claim = f.worker.claim().await.unwrap().unwrap();
    sqlx::query(
        "DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='configure'",
    )
    .bind(f.actor)
    .bind(f.instance)
    .execute(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        f.admin
            .save(
                "forbidden",
                SavePlan {
                    expected_version: 0,
                    spec: one(&["scope"])
                }
            )
            .await,
        Err(Error::Forbidden)
    );
    f.worker.execute(&claim, &executor, &port).await.unwrap();
    assert_eq!(
        f.admin.job(&job_id(&result, 0)).await.unwrap()["reason"],
        "scope_revoked"
    );
    assert_eq!(count.load(Ordering::SeqCst), before);
    let absent: bool =
        sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM quality_plans WHERE key='forbidden')")
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert!(absent);
    sqlx::query(
        "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')",
    )
    .bind(f.actor)
    .bind(f.instance)
    .execute(&f.pool)
    .await
    .unwrap();
    // 登记撤权同样在发送前阻断。
    let result = f.enqueue("revoke", one(&["revoke"])).await;
    let claim = f.worker.claim().await.unwrap().unwrap();
    let mut revoked = claim.snapshot.clone();
    revoked.registration_version = 2;
    revoked.authorized = false;
    f.register(&revoked).await;
    f.worker.execute(&claim, &executor, &port).await.unwrap();
    assert_eq!(
        f.admin.job(&job_id(&result, 0)).await.unwrap()["status"],
        "blocked"
    );
    assert_eq!(count.load(Ordering::SeqCst), before);

    let mut budget = one(&["budget_a", "budget_b"]);
    budget.plan_budget.requests = 1;
    let result = f.enqueue("budget", budget).await;
    let a = f.worker.claim().await.unwrap().unwrap();
    let b = f.worker.claim().await.unwrap().unwrap();
    let (ra, rb) = tokio::join!(
        f.worker.execute(&a, &executor, &port),
        f.worker.execute(&b, &executor, &port)
    );
    ra.unwrap();
    rb.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), before + 1);
    assert_eq!(
        f.admin.plan("budget").await.unwrap()["reserved"]["requests"],
        1
    );
    let statuses = f
        .admin
        .operation(result["id"].as_str().unwrap())
        .await
        .unwrap();
    assert!(
        statuses["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|j| j["status"] == "budget_exhausted")
    );

    let mut unknown = one(&["unknown"]);
    unknown.selections[0].checks[0].samples = 2;
    let result = f.enqueue("unknown", unknown).await;
    let claim = f.worker.claim().await.unwrap().unwrap();
    let before = count.load(Ordering::SeqCst);
    f.worker.execute(&claim, &executor, &port).await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), before + 1);
    assert_eq!(
        f.admin.job(&job_id(&result, 0)).await.unwrap()["status"],
        "unknown"
    );
    assert!(f.worker.claim().await.unwrap().is_none());
    assert_eq!(
        f.admin.plan("unknown").await.unwrap()["reserved"]["tokens"],
        4096
    );
    f.admin
        .enqueue(
            "unknown",
            Enqueue {
                expected_version: 1,
                operation_key: "manual-1".into(),
            },
        )
        .await
        .unwrap();
    assert!(f.worker.claim().await.unwrap().is_none());

    // 发送后丢失租约，旧领取的迟到结果不能写回；不会因重启重复计费。
    let result = f.enqueue("restart", one(&["restart"])).await;
    f.admin
        .enqueue(
            "restart",
            Enqueue {
                expected_version: 1,
                operation_key: "queued-before-restart".into(),
            },
        )
        .await
        .unwrap();
    let claim = f.worker.claim().await.unwrap().unwrap();
    let before = count.load(Ordering::SeqCst);
    let work = f.worker.clone();
    let p = port.clone();
    let old = claim.clone();
    let handle = tokio::spawn(async move {
        work.execute(&old, &QualityExecutor::new(1).unwrap(), &p)
            .await
    });
    until_count(&count, before + 1).await;
    sqlx::query(
        "UPDATE quality_jobs SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1",
    )
    .bind(&claim.id)
    .execute(&f.pool)
    .await
    .unwrap();
    assert!(f.worker.claim().await.unwrap().is_none());
    handle.await.unwrap().unwrap();
    assert_eq!(
        f.admin.job(&job_id(&result, 0)).await.unwrap()["reason"],
        "restart_unknown"
    );
    assert_eq!(count.load(Ordering::SeqCst), before + 1);
    assert!(
        f.admin
            .history("restart", History::default())
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // 周期幂等；更新方案使已领任务失效。
    let mut periodic = one(&["periodic"]);
    periodic.periodic_seconds = Some(60);
    f.admin
        .save(
            "periodic",
            SavePlan {
                expected_version: 0,
                spec: periodic.clone(),
            },
        )
        .await
        .unwrap();
    f.worker.schedule().await.unwrap();
    f.worker.schedule().await.unwrap();
    let n: i64 =
        sqlx::query_scalar("SELECT count(*) FROM quality_operations WHERE plan_key='periodic'")
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(n, 1);
    let claim = f.worker.claim().await.unwrap().unwrap();
    periodic.enabled = false;
    f.admin
        .save(
            "periodic",
            SavePlan {
                expected_version: 1,
                spec: periodic,
            },
        )
        .await
        .unwrap();
    let before = count.load(Ordering::SeqCst);
    f.worker.execute(&claim, &executor, &port).await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), before);
    // 无计费上界或未接验证器不能按零成本放行。
    for (line, reason) in [
        ("unpriced", "billing_not_configured"),
        ("unconfigured", "not_configured"),
    ] {
        let current: Value = sqlx::query_scalar(
            "SELECT snapshot FROM quality_target_versions WHERE line_id=$1 AND version=1",
        )
        .bind(line)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        let mut s: TargetSnapshot = serde_json::from_value(current).unwrap();
        s.registration_version = 2;
        if line == "unpriced" {
            s.request_cost_micros_cny = 0
        } else {
            s.validator_configured = false
        }
        f.register(&s).await;
        let result = f.enqueue(line, one(&[line])).await;
        assert_eq!(result["items"][0]["reason"], reason);
    }
    assert!(f.worker.claim().await.unwrap().is_none());
    assert_eq!(count.load(Ordering::SeqCst), before);
    server.abort();
    let _ = server.await;
    f.cleanup().await;
}

#[tokio::test]
async fn empty_database_migration_is_repeatable_and_unique() {
    let root = api_manger_runtime::DatabaseConfig::from_env()
        .unwrap()
        .pool();
    let mut conn = root.acquire().await.unwrap();
    let schema = next_test_schema("quality_empty");
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query(&format!("SET search_path TO {schema}"))
        .execute(&mut *conn)
        .await
        .unwrap();
    let all = sqlx::migrate!("../../migrations");
    let versions: std::collections::BTreeSet<_> = all.iter().map(|m| m.version).collect();
    assert_eq!(versions.len(), all.iter().count());
    all.run(&mut *conn).await.unwrap();
    all.run(&mut *conn).await.unwrap();
    sqlx::query("SET search_path TO public")
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&mut *conn)
        .await
        .unwrap();
    drop(conn);
    root.close().await;
}

#[tokio::test]
async fn moved_scope_never_stores_or_exposes_the_new_instance_snapshot() {
    let f = Fixture::new().await;
    let mut target = f.line("moved").await;
    f.admin
        .save(
            "scope_move",
            SavePlan {
                expected_version: 0,
                spec: one(&["moved"]),
            },
        )
        .await
        .unwrap();
    let other: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('未授权实例B') RETURNING id",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    target.registration_version = 2;
    target.instance_id = Some(other);
    target.credential_id = Some(991);
    target.upstream_target_id = Some(992);
    target.credential_version = Some(3);
    f.register(&target).await;
    let receipt = f
        .admin
        .enqueue(
            "scope_move",
            Enqueue {
                expected_version: 1,
                operation_key: "moved".into(),
            },
        )
        .await
        .unwrap();
    let job = f.admin.job(&job_id(&receipt, 0)).await.unwrap();
    let saved: Option<Value> = sqlx::query_scalar("SELECT snapshot FROM quality_jobs WHERE id=$1")
        .bind(job_id(&receipt, 0))
        .fetch_one(&f.pool)
        .await
        .unwrap();
    // 模拟修复前已保存的越权行，读取不能依赖新入队路径已经修正。
    sqlx::query("UPDATE quality_jobs SET snapshot=$2,target_version=2 WHERE id=$1")
        .bind(job_id(&receipt, 0))
        .bind(json!(target))
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO quality_rounds(job_id,round,fence,source,outcome,evidence,snapshot) VALUES($1,1,1,'protocol_fixture','passed',$2,$3)").bind(job_id(&receipt,0)).bind(json!({"outcome":"passed","debug":"never-expose","credential_id":991})).bind(json!(target)).execute(&f.pool).await.unwrap();
    let legacy_job = f.admin.job(&job_id(&receipt, 0)).await.unwrap();
    let legacy_operation = f
        .admin
        .operation(receipt["id"].as_str().unwrap())
        .await
        .unwrap();
    let legacy_history = f
        .admin
        .history("scope_move", History::default())
        .await
        .unwrap();
    let legacy_candidate = f.admin.candidate(&job_id(&receipt, 0)).await.unwrap();
    // 原先没有登记的线路首次登记到 B 后，也不能向安装范围的计划附送快照。
    sqlx::query("INSERT INTO catalog_lines(id,group_id,model_key,model_name,listed) VALUES('unregistered','group','u','u',true)").execute(&f.pool).await.unwrap();
    f.admin
        .save(
            "unregistered",
            SavePlan {
                expected_version: 0,
                spec: one(&["unregistered"]),
            },
        )
        .await
        .unwrap();
    target.binding.line_id = "unregistered".into();
    target.registration_version = 1;
    f.register(&target).await;
    let unregistered = f
        .admin
        .enqueue(
            "unregistered",
            Enqueue {
                expected_version: 1,
                operation_key: "register-to-b".into(),
            },
        )
        .await
        .unwrap();
    f.cleanup().await;
    assert_eq!(job["reason"], "scope_changed");
    assert!(
        saved.is_none(),
        "跨范围阻断不得持久化 B 快照，实际={saved:?}"
    );
    assert!(job["snapshot"].is_null(), "不能在 A 范围回执中返回 B 快照");
    assert!(legacy_job["snapshot"].is_null());
    assert!(legacy_operation["items"][0]["snapshot"].is_null());
    assert!(legacy_history["items"][0]["snapshot"].is_null());
    assert!(legacy_history["items"][0]["evidence"].is_null());
    assert!(legacy_history["items"][0]["source"].is_null());
    assert!(legacy_history["items"][0]["catalog"].is_null());
    assert_eq!(legacy_candidate["status"], "scope_changed");
    assert!(legacy_candidate["candidate"].is_null());
    assert_eq!(unregistered["items"][0]["reason"], "scope_changed");
    assert!(unregistered["items"][0]["snapshot"].is_null());
}

/// 只写隔离历史夹具，不启动执行器或出站请求。
async fn history_round(f: &Fixture, job: &str, round: i32, snapshot: &TargetSnapshot) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO quality_rounds(job_id,round,fence,source,outcome,evidence,snapshot) \
         VALUES($1,$2,1,'protocol_fixture','passed',$3,$4) RETURNING id",
    )
    .bind(job)
    .bind(round)
    .bind(json!({"outcome":"passed","debug":"never-expose","credential_id":991}))
    .bind(json!(snapshot))
    .fetch_one(&f.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn history_channels_are_exact_and_paginate_before_limit() {
    let f = Fixture::new().await;
    let a = f.line("channel-a").await;
    let mut b = f.line("channel-b").await;
    sqlx::raw_sql("INSERT INTO catalog_sites(id,name,entry_url) VALUES('site-b','渠道乙','https://fixture.invalid/b');
        INSERT INTO catalog_groups(id,site_id,upstream_key,name) VALUES('group-b','site-b','b','乙组');
        UPDATE catalog_lines SET group_id='group-b',model_name='channel-a' WHERE id='channel-b';")
        .execute(&f.pool).await.unwrap();
    b.registration_version = 2;
    b.binding.group_id = "group-b".into();
    b.site_id = "site-b".into();
    f.register(&b).await;
    let mut spec = one(&["channel-a", "channel-b"]);
    spec.selections[1].group_id = "group-b".into();
    let receipt = f.enqueue("channel_history", spec).await;
    let job_a = job_id(&receipt, 0);
    let job_b = job_id(&receipt, 1);
    let mut hidden = a.clone();
    hidden.binding.group_id = "group-b".into();
    hidden.site_id = "site-b".into();
    history_round(&f, &job_a, 1, &hidden).await;
    let first_a = history_round(&f, &job_a, 2, &a).await;
    let first_b = history_round(&f, &job_b, 1, &b).await;
    let second_a = history_round(&f, &job_a, 3, &a).await;
    let second_b = history_round(&f, &job_b, 2, &b).await;
    for (site, ids, group) in [
        ("site", [first_a, second_a], "group"),
        ("site-b", [first_b, second_b], "group-b"),
    ] {
        let mut after = None;
        for id in ids {
            let page = f
                .admin
                .history(
                    "channel_history",
                    History {
                        site_id: Some(site.into()),
                        after,
                        limit: Some(1),
                        source: Some(Source::ProtocolFixture),
                        from: Some(Utc::now() - chrono::Duration::minutes(1)),
                        until: Some(Utc::now() + chrono::Duration::minutes(1)),
                    },
                )
                .await
                .unwrap();
            assert_public_projection(&page);
            assert_eq!(page["items"].as_array().unwrap().len(), 1);
            assert_eq!(page["items"][0]["id"], id);
            assert_eq!(page["next_after"], id);
            assert_eq!(page["items"][0]["catalog"]["site_id"], site);
            assert_eq!(page["items"][0]["catalog"]["group_id"], group);
            assert_eq!(page["items"][0]["catalog"].as_object().unwrap().len(), 4);
            after = Some(id);
        }
        let end = f
            .admin
            .history(
                "channel_history",
                History {
                    site_id: Some(site.into()),
                    after,
                    limit: Some(1),
                    ..History::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(end["items"], json!([]));
        assert!(end["next_after"].is_null());
    }
    for site in ["sit", "SITE", "site%", "channel-a", "不存在"] {
        let page = f
            .admin
            .history(
                "channel_history",
                History {
                    site_id: Some(site.into()),
                    ..History::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(page["items"], json!([]));
        assert!(page["next_after"].is_null());
    }
    let legacy = f
        .admin
        .history("channel_history", History::default())
        .await
        .unwrap();
    assert_eq!(legacy["items"].as_array().unwrap().len(), 5);
    assert!(legacy["items"][0]["snapshot"].is_null());
    assert!(legacy["items"][0]["catalog"].is_null());
    assert_eq!(legacy["items"][1]["catalog"]["site_name"], "合成站点");
    assert_eq!(legacy["items"][2]["catalog"]["site_name"], "渠道乙");
    f.cleanup().await;
}

#[tokio::test]
async fn history_catalog_is_current_exact_and_missing_after_identity_drift() {
    let f = Fixture::new().await;
    let snapshot = f.line("catalog-history").await;
    let receipt = f
        .enqueue("catalog_history", one(&["catalog-history"]))
        .await;
    history_round(&f, &job_id(&receipt, 0), 1, &snapshot).await;
    sqlx::raw_sql(
        "UPDATE catalog_sites SET name='当前站名' WHERE id='site';
        UPDATE catalog_groups SET name='当前组名' WHERE id='group';",
    )
    .execute(&f.pool)
    .await
    .unwrap();
    let current = f
        .admin
        .history("catalog_history", History::default())
        .await
        .unwrap();
    assert_eq!(
        current["items"][0]["catalog"],
        json!({
            "site_id":"site","site_name":"当前站名","group_id":"group","group_name":"当前组名"
        })
    );
    // 线路改组时旧证据仍可读，但不能附新组名称；历史原组仍能确认原渠道。
    sqlx::raw_sql("INSERT INTO catalog_groups(id,site_id,upstream_key,name) VALUES('moved-group','site','moved','新组');
        UPDATE catalog_lines SET group_id='moved-group' WHERE id='catalog-history';")
        .execute(&f.pool).await.unwrap();
    let moved = f
        .admin
        .history(
            "catalog_history",
            History {
                site_id: Some("site".into()),
                ..History::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(moved["items"].as_array().unwrap().len(), 1);
    assert!(moved["items"][0]["catalog"].is_null());
    assert!(!moved["items"][0]["snapshot"].is_null());
    // 分组改站后已经无法用当前目录证明旧渠道；不猜测，不改写历史。
    sqlx::raw_sql("INSERT INTO catalog_sites(id,name,entry_url) VALUES('moved-site','新站','https://fixture.invalid/new');
        UPDATE catalog_groups SET site_id='moved-site' WHERE id='group';")
        .execute(&f.pool).await.unwrap();
    let old = f
        .admin
        .history("catalog_history", History::default())
        .await
        .unwrap();
    assert!(old["items"][0]["catalog"].is_null());
    assert!(!old["items"][0]["evidence"].is_null());
    for site in ["site", "moved-site"] {
        let missing = f
            .admin
            .history(
                "catalog_history",
                History {
                    site_id: Some(site.into()),
                    ..History::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(missing["items"], json!([]));
        assert!(missing["next_after"].is_null());
    }
    f.cleanup().await;
}

#[tokio::test]
async fn history_channel_cannot_probe_revoked_or_out_of_scope_rows() {
    let f = Fixture::new().await;
    let mut snapshot = f.line("private-history").await;
    let receipt = f
        .enqueue("private_history", one(&["private-history"]))
        .await;
    let other: i64 = sqlx::query_scalar(
        "INSERT INTO access_instances(display_name) VALUES('无授权实例') RETURNING id",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    snapshot.instance_id = Some(other);
    snapshot.registration_version = 2;
    f.register(&snapshot).await;
    sqlx::query("UPDATE quality_jobs SET snapshot=$2,target_version=2 WHERE id=$1")
        .bind(job_id(&receipt, 0))
        .bind(json!(snapshot))
        .execute(&f.pool)
        .await
        .unwrap();
    history_round(&f, &job_id(&receipt, 0), 1, &snapshot).await;
    let legacy = f
        .admin
        .history("private_history", History::default())
        .await
        .unwrap();
    assert!(legacy["items"][0]["snapshot"].is_null());
    assert!(legacy["items"][0]["catalog"].is_null());
    for site in ["site", "unknown-site"] {
        let page = f
            .admin
            .history(
                "private_history",
                History {
                    site_id: Some(site.into()),
                    ..History::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(page["items"], json!([]));
        assert!(page["next_after"].is_null());
    }
    sqlx::query(
        "DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='read'",
    )
    .bind(f.actor)
    .bind(f.instance)
    .execute(&f.pool)
    .await
    .unwrap();
    // 撤权版本在任何渠道、游标和来源条件下都保持相同拒绝。
    for site in ["site", "unknown-site"] {
        assert_eq!(
            f.admin
                .history(
                    "private_history",
                    History {
                        site_id: Some(site.into()),
                        after: Some(i64::MAX),
                        source: Some(Source::AuthorizedTrial),
                        ..History::default()
                    }
                )
                .await,
            Err(Error::Forbidden)
        );
    }
    f.cleanup().await;
}

#[tokio::test]
async fn already_queued_operation_cannot_send_after_an_unknown_predecessor() {
    let f = Fixture::new().await;
    f.line("unknown").await;
    let first = f.enqueue("unknown_queue", one(&["unknown"])).await;
    let second = f
        .admin
        .enqueue(
            "unknown_queue",
            Enqueue {
                expected_version: 1,
                operation_key: "already-queued".into(),
            },
        )
        .await
        .unwrap();
    let (port, count, server) = server().await;
    let executor = QualityExecutor::new(1).unwrap();
    let first_claim = f.worker.claim().await.unwrap().unwrap();
    f.worker
        .execute(&first_claim, &executor, &port)
        .await
        .unwrap();
    let next = f.worker.claim().await.unwrap();
    if let Some(claim) = &next {
        f.worker.execute(claim, &executor, &port).await.unwrap();
    }
    let sent = count.load(Ordering::SeqCst);
    let budget = f.admin.plan("unknown_queue").await.unwrap();
    let receipts = [
        f.admin
            .operation(first["id"].as_str().unwrap())
            .await
            .unwrap(),
        f.admin
            .operation(second["id"].as_str().unwrap())
            .await
            .unwrap(),
    ];
    let replay = f
        .admin
        .enqueue(
            "unknown_queue",
            Enqueue {
                expected_version: 1,
                operation_key: "already-queued".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(replay["id"], second["id"]);
    server.abort();
    let _ = server.await;
    f.cleanup().await;
    assert_eq!(
        sent, 1,
        "两个操作先排队，首个未知后不得再次发送，回执={receipts:?}"
    );
    assert_eq!(budget["reserved"]["requests"], 1);
    assert_eq!(budget["reserved"]["tokens"], 4096);
    assert!(
        receipts
            .iter()
            .any(|r| r["items"][0]["reason"] == "prior_unknown")
    );
}

fn assert_public_projection(value: &Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                assert!(
                    ![
                        "instance_id",
                        "upstream_target_id",
                        "credential_id",
                        "credential_version",
                        "authorization_version",
                        "authorized",
                        "billing_version",
                        "request_token_ceiling",
                        "request_cost_micros_cny",
                        "validator_configured",
                        "credential_ready",
                        "periodic_allowed",
                        "debug",
                        "concurrency_wait_ms"
                    ]
                    .contains(&key.as_str()),
                    "内部字段不能进入浏览器投影: {key}"
                );
                assert_public_projection(value);
            }
        }
        Value::Array(items) => {
            for item in items {
                assert_public_projection(item)
            }
        }
        _ => {}
    }
}

#[tokio::test]
async fn interrupted_request_intents_survive_revision_and_periodic_reenqueue() {
    let f = Fixture::new().await;
    for line in ["restart", "sibling"] {
        f.line(line).await;
    }
    let first = f.enqueue("interrupted", one(&["restart"])).await;
    f.admin
        .enqueue(
            "interrupted",
            Enqueue {
                expected_version: 1,
                operation_key: "queued-before-interruption".into(),
            },
        )
        .await
        .unwrap();
    let (port, count, server) = server().await;
    let claim = f.worker.claim().await.unwrap().unwrap();
    let jobs = f.worker.clone();
    let p = port.clone();
    let work = tokio::spawn(async move {
        jobs.execute(&claim, &QualityExecutor::new(1).unwrap(), &p)
            .await
    });
    until_count(&count, 1).await;
    let mut revised = one(&["restart", "sibling"]);
    revised.periodic_seconds = Some(60);
    f.admin
        .save(
            "interrupted",
            SavePlan {
                expected_version: 1,
                spec: revised,
            },
        )
        .await
        .unwrap();
    let manual = f
        .admin
        .enqueue(
            "interrupted",
            Enqueue {
                expected_version: 2,
                operation_key: "new-version".into(),
            },
        )
        .await
        .unwrap();
    f.worker.schedule().await.unwrap();
    work.await.unwrap().unwrap();
    let next = f.worker.claim().await.unwrap().unwrap();
    assert_eq!(next.snapshot.binding.line_id, "sibling");
    f.worker
        .execute(&next, &QualityExecutor::new(1).unwrap(), &port)
        .await
        .unwrap();
    let intents:i64=sqlx::query_scalar("SELECT count(*) FROM quality_requests r JOIN quality_jobs j ON j.id=r.job_id WHERE j.line_id='restart'").fetch_one(&f.pool).await.unwrap();
    let blocked:i64=sqlx::query_scalar("SELECT count(*) FROM quality_jobs WHERE plan_version=2 AND line_id='restart' AND reason='prior_unknown'").fetch_one(&f.pool).await.unwrap();
    let old = f
        .admin
        .operation(first["id"].as_str().unwrap())
        .await
        .unwrap();
    assert_public_projection(&old);
    assert_public_projection(&manual);
    let sent = count.load(Ordering::SeqCst);
    server.abort();
    let _ = server.await;
    f.cleanup().await;
    assert_eq!(intents, 1);
    assert_eq!(blocked, 2);
    assert_eq!(sent, 2);
}

#[tokio::test]
async fn final_gate_rechecks_unknown_and_no_intent_recovery_is_safe() {
    let f = Fixture::new().await;
    f.line("safe").await;
    let receipt = f.enqueue("gate", one(&["safe"])).await;
    let old = f.worker.claim().await.unwrap().unwrap();
    sqlx::query(
        "UPDATE quality_jobs SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1",
    )
    .bind(&old.id)
    .execute(&f.pool)
    .await
    .unwrap();
    let claim = f.worker.claim().await.unwrap().unwrap();
    assert!(claim.fence > old.fence);
    // 领取后由服务端提交先前请求的未知结论，最后门禁须独立于领取检查。
    let predecessor = f
        .admin
        .enqueue(
            "gate",
            Enqueue {
                expected_version: 1,
                operation_key: "late-unknown".into(),
            },
        )
        .await
        .unwrap();
    sqlx::query(
        "UPDATE quality_jobs SET status='unknown',reason='request_outcome_unknown' WHERE id=$1",
    )
    .bind(job_id(&predecessor, 0))
    .execute(&f.pool)
    .await
    .unwrap();
    let (port, count, server) = server().await;
    let executor = QualityExecutor::new(1).unwrap();
    f.worker.execute(&old, &executor, &port).await.unwrap();
    f.worker.execute(&claim, &executor, &port).await.unwrap();
    let job = f.admin.job(&job_id(&receipt, 0)).await.unwrap();
    let sent = count.load(Ordering::SeqCst);
    server.abort();
    let _ = server.await;
    f.cleanup().await;
    assert_eq!(sent, 0);
    assert_eq!(job["reason"], "prior_unknown");
    assert_eq!(job["reserved"]["requests"], 0);
}

#[tokio::test]
async fn saturated_and_line_contended_plans_do_not_starve_other_plans() {
    let f = Fixture::new().await;
    for line in ["busy", "waiting", "free"] {
        f.line(line).await;
    }
    let mut limited = one(&["busy", "waiting"]);
    limited.maximum_concurrency = 1;
    f.enqueue("a_saturated", limited).await;
    let active = f.worker.claim().await.unwrap().unwrap();
    f.enqueue("b_same_line", one(&[&active.snapshot.binding.line_id]))
        .await;
    f.enqueue("z_free", one(&["free"])).await;
    let next = f.worker.claim().await.unwrap();
    let actual = next.as_ref().map(|c| c.key.clone());
    f.cleanup().await;
    assert_eq!(
        actual.as_deref(),
        Some("z_free"),
        "满额及同线路互斥只应挡住相关任务"
    );
}

#[tokio::test]
async fn schedule_audits_exact_new_operation_owner_and_version_even_with_blocked_jobs() {
    let f = Fixture::new().await;
    f.line("audit-ready").await;
    let mut blocked = f.line("audit-blocked").await;
    blocked.registration_version = 2;
    blocked.periodic_allowed = false;
    f.register(&blocked).await;
    let mut spec = one(&["audit-ready", "audit-blocked"]);
    spec.periodic_seconds = Some(60);
    for expected_version in [0, 1] {
        f.admin
            .save(
                "audit-periodic",
                SavePlan {
                    expected_version,
                    spec: spec.clone(),
                },
            )
            .await
            .unwrap();
    }
    // 原计划 owner 与当前保存者不同；调度审计必须采用原 owner。
    let owner: i64 = sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) SELECT 'original-owner',password_hash,role FROM access_users WHERE id=$1 RETURNING id")
        .bind(f.actor).fetch_one(&f.pool).await.unwrap();
    sqlx::query("UPDATE quality_plans SET owner_id=$1 WHERE key='audit-periodic'")
        .bind(owner)
        .execute(&f.pool)
        .await
        .unwrap();
    f.worker.schedule().await.unwrap();
    let operations: Vec<(String, i64, i64, bool)> = sqlx::query_as("SELECT id,plan_version,actor_id,periodic FROM quality_operations WHERE plan_key='audit-periodic'")
        .fetch_all(&f.pool).await.unwrap();
    assert_eq!(operations.len(), 1);
    let (id, version, actor, periodic) = &operations[0];
    assert_eq!((*version, *actor, *periodic), (2, owner, true));
    let audits: Vec<(i64, String, i64, String)> = sqlx::query_as(
        "SELECT actor_id,plan_key,version,resource_id FROM quality_audit WHERE operation='enqueue'",
    )
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        audits,
        vec![(owner, "audit-periodic".into(), 2, id.clone())]
    );
    let states: Vec<String> = sqlx::query_scalar(
        "SELECT status FROM quality_jobs WHERE operation_id=$1 ORDER BY line_id",
    )
    .bind(id)
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(states, ["blocked", "queued"]);
    let advanced: bool = sqlx::query_scalar("SELECT next_due_at>o.created_at FROM quality_plans p JOIN quality_operations o ON o.plan_key=p.key WHERE o.id=$1")
        .bind(id).fetch_one(&f.pool).await.unwrap();
    assert!(advanced);
    // 明确排除到期候选，不依赖两次调用恰好落在同一时钟桶。
    sqlx::query("UPDATE quality_plans SET next_due_at='infinity' WHERE key='audit-periodic'")
        .execute(&f.pool)
        .await
        .unwrap();
    let before = scheduler_state(&f.pool).await;
    f.worker.schedule().await.unwrap();
    assert_eq!(scheduler_state(&f.pool).await, before);
    f.cleanup().await;
}

async fn scheduler_state(pool: &PgPool) -> (i64, i64, i64, i64, i64, Vec<String>) {
    let (operations, jobs, audits, requests, rounds): (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM quality_operations),(SELECT count(*) FROM quality_jobs),(SELECT count(*) FROM quality_audit),(SELECT count(*) FROM quality_requests),(SELECT count(*) FROM quality_rounds)",
    ).fetch_one(pool).await.unwrap();
    let due = sqlx::query_scalar("SELECT next_due_at::text FROM quality_plans ORDER BY key")
        .fetch_all(pool)
        .await
        .unwrap();
    (operations, jobs, audits, requests, rounds, due)
}

#[tokio::test]
async fn schedule_audit_write_and_commit_failures_roll_back_jobs_operations_and_due_time() {
    let f = Fixture::new().await;
    f.line("rollback").await;
    let mut spec = one(&["rollback"]);
    spec.periodic_seconds = Some(60);
    f.admin
        .save(
            "rollback",
            SavePlan {
                expected_version: 0,
                spec,
            },
        )
        .await
        .unwrap();
    let before = scheduler_state(&f.pool).await;
    // 两种故障分别位于审计写入和提交阶段；触发器先证实作业确实已经写入。
    sqlx::raw_sql("CREATE FUNCTION fixture_audit_failure() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.operation='enqueue' THEN IF NOT EXISTS(SELECT 1 FROM quality_jobs WHERE operation_id=NEW.resource_id) THEN RAISE EXCEPTION 'fixture missing job'; END IF; RAISE EXCEPTION 'fixture audit failure after jobs'; END IF; RETURN NEW; END; $$;
        CREATE TRIGGER fixture_audit_failure BEFORE INSERT ON quality_audit FOR EACH ROW EXECUTE FUNCTION fixture_audit_failure();")
        .execute(&f.pool).await.unwrap();
    assert_eq!(f.worker.schedule().await, Err(Error::Unavailable));
    assert_eq!(scheduler_state(&f.pool).await, before);
    sqlx::raw_sql("DROP TRIGGER fixture_audit_failure ON quality_audit;
        CREATE CONSTRAINT TRIGGER fixture_audit_failure AFTER INSERT ON quality_audit DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fixture_audit_failure();")
        .execute(&f.pool).await.unwrap();
    assert_eq!(f.worker.schedule().await, Err(Error::Unavailable));
    assert_eq!(scheduler_state(&f.pool).await, before);
    f.cleanup().await;
}

#[tokio::test]
async fn periodic_audit_change_preserves_manual_replay_and_cancel_audits() {
    let f = Fixture::new().await;
    f.line("manual-audit").await;
    let first = f.enqueue("manual-audit", one(&["manual-audit"])).await;
    let replay = f
        .admin
        .enqueue(
            "manual-audit",
            Enqueue {
                expected_version: 1,
                operation_key: "manual-1".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(first, replay);
    let id = job_id(&first, 0);
    f.admin
        .cancel(&id, Cancel { expected_fence: 0 })
        .await
        .unwrap();
    let before = scheduler_state(&f.pool).await;
    assert!(
        f.admin
            .cancel(&id, Cancel { expected_fence: 0 })
            .await
            .is_err()
    );
    f.worker.schedule().await.unwrap();
    assert_eq!(scheduler_state(&f.pool).await, before);
    let audits: Vec<(String, String)> = sqlx::query_as(
        "SELECT operation,resource_id FROM quality_audit WHERE operation<>'save' ORDER BY id",
    )
    .fetch_all(&f.pool)
    .await
    .unwrap();
    let operation = first["id"].as_str().unwrap().to_owned();
    assert_eq!(
        audits,
        vec![
            ("enqueue".into(), operation.clone()),
            ("enqueue".into(), operation),
            ("cancel".into(), id)
        ]
    );
    assert_eq!((before.0, before.1, before.3, before.4), (1, 1, 0, 0));
    f.cleanup().await;
}

#[tokio::test]
async fn failing_periodic_schedule_does_not_skip_manual_claims() {
    let f = Fixture::new().await;
    f.line("scheduled").await;
    f.line("manual").await;
    let mut periodic = one(&["scheduled"]);
    periodic.periodic_seconds = Some(60);
    f.admin
        .save(
            "a_periodic",
            SavePlan {
                expected_version: 0,
                spec: periodic,
            },
        )
        .await
        .unwrap();
    let manual = f.enqueue("manual", one(&["manual"])).await;
    sqlx::raw_sql("CREATE FUNCTION fixture_periodic_failure() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.periodic THEN RAISE EXCEPTION 'fixture scheduler failure'; END IF; RETURN NEW; END; $$; CREATE TRIGGER fixture_periodic_failure BEFORE INSERT ON quality_operations FOR EACH ROW EXECUTE FUNCTION fixture_periodic_failure();").execute(&f.pool).await.unwrap();
    let before = scheduler_state(&f.pool).await;
    assert!(f.worker.schedule().await.is_err());
    assert_eq!(scheduler_state(&f.pool).await, before);
    api_manger_quality_jobs::worker::run(
        f.worker.clone(),
        tokio::time::sleep(Duration::from_millis(800)),
    )
    .await;
    let job = f.admin.job(&job_id(&manual, 0)).await.unwrap();
    f.cleanup().await;
    assert_eq!(job["status"], "blocked");
    assert_eq!(job["reason"], "not_configured");
}

#[tokio::test]
async fn independent_worker_handles_share_the_global_eight_round_limit() {
    let f = Fixture::new().await;
    for index in 0..9 {
        let name = format!("global_{index}");
        f.line(&name).await;
        f.enqueue(&name, one(&[&name])).await;
    }
    for _ in 0..8 {
        let worker = QualityJobs::worker(f.pool.clone());
        assert!(worker.claim().await.unwrap().is_some());
    }
    let ninth = QualityJobs::worker(f.pool.clone()).claim().await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM quality_jobs WHERE status='running'")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    f.cleanup().await;
    assert!(ninth.is_none());
    assert_eq!(count, 8);
}

#[path = "support/artifacts.rs"]
mod artifacts;

#[path = "support/delegation.rs"]
mod delegation;
