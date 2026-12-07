use super::*;
use api_manger_quality::{
    ArtifactAdapters, HtmlAdapter, ImageAdapter, Outcome, RestrictedArtifactStore, RoundLimits,
};
use api_manger_quality_jobs::{artifacts::ArtifactPolicy, worker::Claim};
use sqlx::{PgConnection, Row};

const HTML: &str = "<!doctype html><script>fetch('https://never.invalid/secret')</script><p>opaque-private-artwork</p>";
#[derive(Clone)]
struct ArtPort {
    base: String,
}
impl AuthorizedTargetPort for ArtPort {
    async fn authorize(&self, binding: &ModelBinding) -> Result<AuthorizedTarget, Reason> {
        AuthorizedTarget::protocol_fixture(
            binding.clone(),
            &self.base,
            "synthetic-artifact-key".into(),
            Capabilities {
                text: true,
                html_drawing: true,
                image_generation: true,
            },
        )?
        .with_artifact_adapters(ArtifactAdapters {
            html: Some(HtmlAdapter::ChatCompletionsV1),
            image: Some(ImageAdapter::ImagesGenerateBase64PngV1),
        })
    }
}
async fn art_server() -> (ArtPort, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let count = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let app=Router::new().route("/v1/chat/completions",post(|State(c):State<Arc<AtomicUsize>>|async move {
        c.fetch_add(1,Ordering::SeqCst);
        Json(json!({"choices":[{"message":{"content":HTML},"finish_reason":"stop"}]}))
    })).route("/v1/images/generations",post(|State(c):State<Arc<AtomicUsize>>|async move {
        c.fetch_add(1,Ordering::SeqCst);
        Json(json!({"data":[{"b64_json":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg=="}]}))
    })).with_state(count.clone());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (ArtPort { base }, count, task)
}

async fn single_connection_reader(f: &Fixture) -> (QualityJobs, PgPool, i32) {
    let search = format!("SET search_path TO {}", f.schema);
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .after_connect(move |conn, _| {
            let search = search.clone();
            Box::pin(async move {
                sqlx::query(&search).execute(conn).await?;
                Ok(())
            })
        })
        .connect_with((*f.root.connect_options()).clone())
        .await
        .unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&pool)
        .await
        .unwrap();
    let identity = RequestIdentity::from_cookie(&"a".repeat(64)).unwrap();
    (QualityJobs::authorized(pool.clone(), identity), pool, pid)
}

async fn wait_until_blocked(
    monitor: &mut PgConnection,
    reader_pid: i32,
    blocker_pid: i32,
    session_deadline: chrono::DateTime<Utc>,
) {
    tokio::time::timeout(Duration::from_millis(450), async {
        loop {
            let (blockers, session_live): (Vec<i32>, bool) =
                sqlx::query_as("SELECT pg_blocking_pids($1),clock_timestamp()<$2")
                    .bind(reader_pid)
                    .bind(session_deadline)
                    .fetch_one(&mut *monitor)
                    .await
                    .unwrap();
            if blockers.contains(&blocker_pid) {
                assert!(session_live, "到达指定计划锁时会话必须仍有效");
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("必须观察到指定计划锁持有者实际阻塞读取后端，其他阻塞不能充当证据");
}

async fn session_near_expiry(
    monitor: &mut PgConnection,
    actor: i64,
    digest: &str,
    expires_during_wait: bool,
) -> (chrono::DateTime<Utc>, chrono::DateTime<Utc>) {
    sqlx::query_as(
        "UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '30 minutes'+make_interval(secs=>$1::double precision) WHERE token_digest=$2 AND actor_id=$3 RETURNING last_seen_at,last_seen_at+interval '30 minutes'",
    )
    .bind(if expires_during_wait { 0.9_f64 } else { 120.0_f64 })
    .bind(digest)
    .bind(actor)
    .fetch_one(monitor)
    .await
    .unwrap()
}

async fn cross_session_deadline(monitor: &mut PgConnection, deadline: chrono::DateTime<Utc>) {
    // 睡眠长度来自数据库剩余时间；每次睡眠后重新读数据库时钟，不能凭主机时间推测到期。
    for _ in 0..4 {
        let remaining: f64 = sqlx::query_scalar(
            "SELECT greatest(extract(epoch FROM ($1::timestamptz-clock_timestamp())),0)::double precision",
        )
        .bind(deadline)
        .fetch_one(&mut *monitor)
        .await
        .unwrap();
        if remaining == 0.0 {
            return;
        }
        assert!(remaining <= 0.9, "只能等待预设的有界临期窗口");
        sqlx::query("SELECT pg_sleep($1)")
            .bind((remaining + 0.002).min(0.9))
            .execute(&mut *monitor)
            .await
            .unwrap();
    }
    panic!("数据库时钟未在限定次数内跨过会话期限");
}

/// 以数据库锁等待跨过正式会话绝对期限；等待状态由 pg_blocking_pids 证实。
async fn artifact_read_expiry_case(download: bool, expires_during_wait: bool) {
    let f = Fixture::new().await;
    // 与 delegation 夹具相同：线路 advisory lock 跨 schema，稳定线路必须携带 schema 身份。
    let line = format!(
        "artifact_read_{}",
        f.schema.strip_prefix("quality_").unwrap()
    );
    assert!(text(&line));
    f.line(&line).await;
    f.enqueue("art", art_plan(&line, &[CheckKind::HtmlDrawing]))
        .await;
    let jobs = f.worker.clone().with_artifact_storage(policy(3600));
    let claim = jobs.claim().await.unwrap().unwrap();
    assert_eq!(claim.snapshot.binding.line_id, line);
    seed_slot(&f, &claim).await;
    let (port, _, server) = art_server().await;
    let evidence = direct_round(&claim, &port, &jobs.artifact_store(&claim)).await;
    let artifact = evidence.checks[0].samples[0].artifact.as_ref().unwrap();
    let reference = artifact.restricted_reference.clone();
    assert!(
        f.admin
            .download_artifact(&claim.id, &reference)
            .await
            .is_ok()
    );

    // 先持计划锁并预热独立监测连接，临期窗口内不等待连接池建连。
    let (reader, reader_pool, reader_pid) = single_connection_reader(&f).await;
    let mut blocker = f.pool.begin().await.unwrap();
    sqlx::query("SELECT key FROM quality_plans WHERE key=$1 FOR UPDATE")
        .bind(&claim.key)
        .fetch_one(&mut *blocker)
        .await
        .unwrap();
    let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *blocker)
        .await
        .unwrap();
    let mut monitor = f.pool.acquire().await.unwrap();
    let monitor_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *monitor)
        .await
        .unwrap();
    assert_ne!(reader_pid, blocker_pid);
    assert_ne!(reader_pid, monitor_pid);
    assert_ne!(blocker_pid, monitor_pid);
    let digest = format!("{:x}", Sha256::digest("a".repeat(64).as_bytes()));
    let (initial_last_seen, session_deadline) =
        session_near_expiry(&mut monitor, f.actor, &digest, expires_during_wait).await;
    let job = claim.id.clone();
    let reference_for_read = reference.clone();
    let read =
        tokio::spawn(async move {
            if download {
                reader.download_artifact(&job, &reference_for_read).await.map(|item| {
                serde_json::json!({"content_length":item.content.len(), "png":item.png})
            })
            } else {
                reader.artifacts(&job).await
            }
        });
    let released = tokio::time::timeout(Duration::from_millis(1500), async {
        wait_until_blocked(&mut monitor, reader_pid, blocker_pid, session_deadline).await;
        if expires_during_wait {
            cross_session_deadline(&mut monitor, session_deadline).await;
        }
        let expired: bool = sqlx::query_scalar("SELECT clock_timestamp()>=$1")
            .bind(session_deadline)
            .fetch_one(&mut *monitor)
            .await
            .unwrap();
        assert_eq!(expired, expires_during_wait, "释放锁前以数据库时间核准边界");
        blocker.commit().await.unwrap();
    })
    .await;
    if released.is_err() {
        read.abort();
        let _ = read.await;
        panic!("观察等待与跨期释放合计超过1.5秒；不得延长生产2秒锁超时");
    }
    let result = tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .expect("读请求应在既有锁时限内结束")
        .unwrap();
    let last_seen_after: chrono::DateTime<Utc> = sqlx::query_scalar(
        "SELECT last_seen_at FROM access_sessions WHERE token_digest=$1 AND actor_id=$2",
    )
    .bind(&digest)
    .bind(f.actor)
    .fetch_one(&mut *monitor)
    .await
    .unwrap();
    assert_eq!(
        last_seen_after, initial_last_seen,
        "读取不得刷新会话活动时间"
    );
    if expires_during_wait {
        assert_eq!(result.unwrap_err(), Error::Unauthenticated);
    } else if download {
        assert_eq!(
            result.unwrap(),
            json!({"content_length": HTML.len(), "png":false})
        );
    } else {
        let listed = result.unwrap();
        assert_eq!(listed["items"].as_array().unwrap().len(), 1);
        assert_eq!(listed["items"][0]["reference"], reference);
        assert_eq!(listed["items"][0]["sha256"], artifact.sha256);
        assert_eq!(listed["items"][0]["job_id"], claim.id);
        assert_eq!(listed["items"][0]["media_type"], "text/html");
    }
    drop(monitor);
    reader_pool.close().await;
    server.abort();
    let _ = server.await;
    f.cleanup().await;
}

#[tokio::test]
async fn session_natural_expiry_during_artifact_list_wait_is_rechecked_before_commit() {
    artifact_read_expiry_case(false, true).await;
}

#[tokio::test]
async fn live_session_control_allows_artifact_list_after_the_same_lock_wait() {
    artifact_read_expiry_case(false, false).await;
}

#[tokio::test]
async fn session_natural_expiry_during_artifact_download_wait_returns_no_bytes() {
    artifact_read_expiry_case(true, true).await;
}

#[tokio::test]
async fn live_session_control_allows_artifact_download_after_the_same_lock_wait() {
    artifact_read_expiry_case(true, false).await;
}
fn art_plan(line: &str, kinds: &[CheckKind]) -> PlanSpec {
    let mut spec = one(&[line]);
    spec.selections[0].checks = kinds
        .iter()
        .map(|kind| CheckSelection {
            kind: *kind,
            required: true,
            samples: 1,
            minimum_samples: 1,
        })
        .collect();
    spec
}
fn policy(retention: i64) -> ArtifactPolicy {
    ArtifactPolicy::bounded(4194304, 8388608, 16777216, retention).unwrap()
}

#[tokio::test]
async fn generated_html_png_are_opaque_scoped_and_never_qualify() {
    let f = Fixture::new().await;
    let line = format!("artifact_generated_{}", f.schema);
    f.line(&line).await;
    let operation = f
        .enqueue(
            "art",
            art_plan(&line, &[CheckKind::HtmlDrawing, CheckKind::ImageGeneration]),
        )
        .await;
    let id = job_id(&operation, 0);
    let jobs = f.worker.clone().with_artifact_storage(policy(3600));
    let claim = jobs.claim().await.unwrap().unwrap();
    assert_eq!(claim.id, id);
    let (port, count, server) = art_server().await;
    jobs.execute(&claim, &QualityExecutor::new(1).unwrap(), &port)
        .await
        .unwrap();
    let items = f.admin.artifacts(&id).await.unwrap();
    assert_eq!(items["items"].as_array().unwrap().len(), 2);
    for item in items["items"].as_array().unwrap() {
        assert_eq!(item["state"], "manual_review_required");
        assert_eq!(item["qualifies_for_intake"], false);
        let download = f
            .admin
            .download_artifact(&id, item["reference"].as_str().unwrap())
            .await
            .unwrap();
        if item["media_type"] == "text/html" {
            assert_eq!(&*download.content, HTML.as_bytes());
            assert!(!download.png)
        } else {
            assert!(download.png);
            assert!(download.content.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
    }
    assert!(f.admin.candidate(&id).await.unwrap()["candidate"].is_null());
    let history = f
        .admin
        .history("art", History::default())
        .await
        .unwrap()
        .to_string();
    for forbidden in [
        HTML,
        "opaque-private-artwork",
        "synthetic-artifact-key",
        "never.invalid",
    ] {
        assert!(!history.contains(forbidden));
        assert!(!items.to_string().contains(forbidden));
    }
    jobs.execute(&claim, &QualityExecutor::new(1).unwrap(), &port)
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 2);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM quality_requests")
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        2
    );
    let reference = items["items"][0]["reference"].as_str().unwrap();
    let other = f.line("other").await;
    let other_op = f
        .enqueue("other", art_plan("other", &[CheckKind::HtmlDrawing]))
        .await;
    assert!(
        f.admin
            .download_artifact(&job_id(&other_op, 0), reference)
            .await
            .is_err()
    );
    let mut changed = claim.snapshot.clone();
    changed.registration_version += 1;
    changed.instance_id = Some(other.instance_id.unwrap() + 1000);
    let new_instance: i64 =
        sqlx::query_scalar("INSERT INTO access_instances(display_name) VALUES('new') RETURNING id")
            .fetch_one(&f.pool)
            .await
            .unwrap();
    changed.instance_id = Some(new_instance);
    f.register(&changed).await;
    assert!(matches!(
        f.admin.artifacts(&id).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        f.admin.download_artifact(&id, reference).await,
        Err(Error::Forbidden)
    ));
    server.abort();
    let _ = server.await;
    f.cleanup().await;
}

#[tokio::test]
async fn default_storage_is_off_and_instance_budget_stops_before_next_send() {
    let f = Fixture::new().await;
    // 线路 advisory lock 跨 schema；两条线路都带夹具标识，仍归属同一实例。
    let line = format!("artifact_budget_{}", f.schema);
    let other_line = format!("artifact_budget_other_{}", f.schema);
    f.line(&line).await;
    let spec = art_plan(&line, &[CheckKind::HtmlDrawing, CheckKind::ImageGeneration]);
    let off = f.enqueue("off", spec.clone()).await;
    let (port, count, server) = art_server().await;
    let claim = f.worker.claim().await.unwrap().unwrap();
    assert_eq!(claim.id, job_id(&off, 0));
    f.worker
        .execute(&claim, &QualityExecutor::new(1).unwrap(), &port)
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let jobs = f
        .worker
        .clone()
        .with_artifact_storage(ArtifactPolicy::bounded(65536, 65536, 65536, 3600).unwrap());
    let operation = f.enqueue("limited", spec).await;
    let id = job_id(&operation, 0);
    let claim = jobs.claim().await.unwrap().unwrap();
    assert_eq!(claim.id, id);
    jobs.execute(&claim, &QualityExecutor::new(1).unwrap(), &port)
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(
        f.admin.job(&id).await.unwrap()["status"],
        "budget_exhausted"
    );
    jobs.execute(&claim, &QualityExecutor::new(1).unwrap(), &port)
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    f.line(&other_line).await;
    let other = f
        .enqueue("other", art_plan(&other_line, &[CheckKind::HtmlDrawing]))
        .await;
    let claim = jobs.claim().await.unwrap().unwrap();
    assert_eq!(claim.id, job_id(&other, 0));
    jobs.execute(&claim, &QualityExecutor::new(1).unwrap(), &port)
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM quality_artifacts")
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        1
    );
    server.abort();
    let _ = server.await;
    f.cleanup().await;
}

/// 合成请求意图用于直接验证端口重放；生产路径只能由发送栅栏创建这些行。
async fn seed_slot(f: &Fixture, claim: &Claim) {
    sqlx::query("INSERT INTO quality_requests(job_id,round,sample_key,fence,reserved_tokens,reserved_cost) VALUES($1,$2,'HtmlDrawing-1',$3,4096,1)").bind(&claim.id).bind(claim.round as i32).bind(claim.fence).execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO quality_artifacts(job_id,round,sample_key,instance_id,plan_key,plan_version,line_id,binding,fence,reserved_bytes,state,expires_at) VALUES($1,$2,'HtmlDrawing-1',$3,$4,$5,$6,$7,$8,65536,'reserved',clock_timestamp()+interval '1 hour')")
        .bind(&claim.id).bind(claim.round as i32).bind(claim.snapshot.instance_id).bind(&claim.key).bind(claim.version).bind(&claim.snapshot.binding.line_id).bind(serde_json::to_value(&claim.snapshot.binding).unwrap()).bind(claim.fence).execute(&f.pool).await.unwrap();
}
async fn direct_round(
    claim: &Claim,
    port: &ArtPort,
    store: &impl RestrictedArtifactStore,
) -> api_manger_quality::RoundEvidence {
    QualityExecutor::new(1)
        .unwrap()
        .run_round_with_artifacts(
            port,
            claim.snapshot.binding.clone(),
            claim
                .spec
                .executor_plan(
                    &claim.key,
                    claim.version,
                    &claim.snapshot.binding.line_id,
                    claim.round,
                )
                .unwrap(),
            RoundLimits {
                maximum_requests: 2,
                maximum_duration: Duration::from_secs(5),
                request_timeout: Duration::from_secs(1),
                maximum_response_bytes: 65536,
            },
            store,
        )
        .await
        .unwrap()
}
#[tokio::test]
async fn idempotent_store_rejects_cross_instance_old_lease_and_conflicting_reference() {
    let f = Fixture::new().await;
    f.line("art").await;
    f.enqueue("art", art_plan("art", &[CheckKind::HtmlDrawing]))
        .await;
    let jobs = f.worker.clone().with_artifact_storage(policy(3600));
    let claim = jobs.claim().await.unwrap().unwrap();
    seed_slot(&f, &claim).await;
    let (port, _count, server) = art_server().await;
    let first = direct_round(&claim, &port, &jobs.artifact_store(&claim)).await;
    assert!(first.checks[0].samples[0].artifact.is_some());
    let second = direct_round(&claim, &port, &jobs.artifact_store(&claim)).await;
    assert_eq!(
        first.checks[0].samples[0]
            .artifact
            .as_ref()
            .unwrap()
            .restricted_reference,
        second.checks[0].samples[0]
            .artifact
            .as_ref()
            .unwrap()
            .restricted_reference
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM quality_artifacts")
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        1
    );
    let mut forged = claim.clone();
    forged.snapshot.instance_id = Some(claim.snapshot.instance_id.unwrap() + 1);
    assert!(
        direct_round(&claim, &port, &jobs.artifact_store(&forged))
            .await
            .checks[0]
            .samples[0]
            .artifact
            .is_none()
    );
    // 更换题项版本会生成不同引用，同一存储槽必须拒绝。
    let mut changed_plan = claim
        .spec
        .executor_plan(
            &claim.key,
            claim.version,
            &claim.snapshot.binding.line_id,
            claim.round,
        )
        .unwrap();
    changed_plan.checks[0].version = "changed".into();
    let conflict = QualityExecutor::new(1)
        .unwrap()
        .run_round_with_artifacts(
            &port,
            claim.snapshot.binding.clone(),
            changed_plan,
            RoundLimits {
                maximum_requests: 1,
                maximum_duration: Duration::from_secs(5),
                request_timeout: Duration::from_secs(1),
                maximum_response_bytes: 65536,
            },
            &jobs.artifact_store(&claim),
        )
        .await
        .unwrap();
    assert!(conflict.checks[0].samples[0].artifact.is_none());
    assert_eq!(conflict.checks[0].reason, Reason::ArtifactStoreUnavailable);
    let row = sqlx::query("SELECT content,reference FROM quality_artifacts")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(row.get::<Vec<u8>, _>("content"), HTML.as_bytes());
    assert_eq!(
        row.get::<String, _>("reference"),
        first.checks[0].samples[0]
            .artifact
            .as_ref()
            .unwrap()
            .restricted_reference
    );
    sqlx::query("UPDATE quality_jobs SET fence=fence+1 WHERE id=$1")
        .bind(&claim.id)
        .execute(&f.pool)
        .await
        .unwrap();
    assert!(
        direct_round(&claim, &port, &jobs.artifact_store(&claim))
            .await
            .checks[0]
            .samples[0]
            .artifact
            .is_none()
    );
    server.abort();
    let _ = server.await;
    f.cleanup().await;
}

#[tokio::test]
async fn expired_content_is_unreadable_then_erased_but_short_status_remains() {
    let f = Fixture::new().await;
    f.line("art").await;
    let operation = f
        .enqueue("art", art_plan("art", &[CheckKind::HtmlDrawing]))
        .await;
    let jobs = f.worker.clone().with_artifact_storage(policy(2));
    let claim = jobs.claim().await.unwrap().unwrap();
    let (port, _count, server) = art_server().await;
    jobs.execute(&claim, &QualityExecutor::new(1).unwrap(), &port)
        .await
        .unwrap();
    let id = job_id(&operation, 0);
    let data = f.admin.artifacts(&id).await.unwrap();
    let reference = data["items"][0]["reference"].as_str().unwrap();
    tokio::time::sleep(Duration::from_millis(2100)).await;
    assert!(matches!(
        f.admin.download_artifact(&id, reference).await,
        Err(Error::NotFound)
    ));
    let expired = f.admin.artifacts(&id).await.unwrap();
    assert_eq!(expired["items"][0]["state"], "expired");
    assert!(expired["items"][0]["reference"].is_null());
    jobs.purge_expired_artifacts().await.unwrap();
    jobs.purge_expired_artifacts().await.unwrap();
    let row = sqlx::query("SELECT content,state,sha256 FROM quality_artifacts")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert!(row.get::<Option<Vec<u8>>, _>("content").is_none());
    assert_eq!(row.get::<String, _>("state"), "expired");
    assert!(row.get::<Option<String>, _>("sha256").is_some());
    server.abort();
    let _ = server.await;
    f.cleanup().await;
}

#[tokio::test]
async fn version_pause_and_permission_revocation_block_pending_persistence_and_reads() {
    for mode in ["version", "pause", "revoke", "session"] {
        let f = Fixture::new().await;
        f.line("art").await;
        let spec = art_plan("art", &[CheckKind::HtmlDrawing]);
        f.enqueue("art", spec.clone()).await;
        let jobs = f.worker.clone().with_artifact_storage(policy(3600));
        let claim = jobs.claim().await.unwrap().unwrap();
        seed_slot(&f, &claim).await;
        let (port, count, server) = art_server().await;
        let evidence = direct_round(&claim, &port, &jobs.artifact_store(&claim)).await;
        let reference = &evidence.checks[0].samples[0]
            .artifact
            .as_ref()
            .unwrap()
            .restricted_reference;
        assert!(
            f.admin
                .download_artifact(&claim.id, reference)
                .await
                .is_ok()
        );
        match mode {
            "version" | "pause" => {
                let mut revised = spec;
                revised.enabled = mode != "pause";
                f.admin
                    .save(
                        "art",
                        SavePlan {
                            expected_version: 1,
                            spec: revised,
                        },
                    )
                    .await
                    .unwrap();
            }
            "revoke" => {
                sqlx::query("DELETE FROM access_grants WHERE actor_id=$1 AND instance_id=$2")
                    .bind(f.actor)
                    .bind(f.instance)
                    .execute(&f.pool)
                    .await
                    .unwrap();
            }
            _ => {
                sqlx::query("DELETE FROM access_sessions")
                    .execute(&f.pool)
                    .await
                    .unwrap();
            }
        }
        assert!(
            f.admin
                .download_artifact(&claim.id, reference)
                .await
                .is_err()
        );
        assert!(f.admin.artifacts(&claim.id).await.is_err());
        if mode != "session" {
            let denied = direct_round(&claim, &port, &jobs.artifact_store(&claim)).await;
            assert!(denied.checks[0].samples[0].artifact.is_none());
            assert_ne!(denied.outcome, Outcome::Passed);
            let before = count.load(Ordering::SeqCst);
            jobs.execute(&claim, &QualityExecutor::new(1).unwrap(), &port)
                .await
                .unwrap();
            assert_eq!(before, count.load(Ordering::SeqCst));
        }
        server.abort();
        let _ = server.await;
        f.cleanup().await;
    }
}
