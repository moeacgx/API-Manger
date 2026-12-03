use super::*;
use api_manger_quality::{
    ArtifactAdapters, HtmlAdapter, ImageAdapter, Outcome, RestrictedArtifactStore, RoundLimits,
};
use api_manger_quality_jobs::{artifacts::ArtifactPolicy, worker::Claim};
use sqlx::Row;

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
    f.line("art").await;
    let operation = f
        .enqueue(
            "art",
            art_plan("art", &[CheckKind::HtmlDrawing, CheckKind::ImageGeneration]),
        )
        .await;
    let id = job_id(&operation, 0);
    let jobs = f.worker.clone().with_artifact_storage(policy(3600));
    let claim = jobs.claim().await.unwrap().unwrap();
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
    f.line("art").await;
    let spec = art_plan("art", &[CheckKind::HtmlDrawing, CheckKind::ImageGeneration]);
    f.enqueue("off", spec.clone()).await;
    let (port, count, server) = art_server().await;
    let claim = f.worker.claim().await.unwrap().unwrap();
    f.worker
        .execute(&claim, &QualityExecutor::new(1).unwrap(), &port)
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let jobs = f
        .worker
        .clone()
        .with_artifact_storage(ArtifactPolicy::bounded(65536, 65536, 65536, 3600).unwrap());
    let operation = f.enqueue("limited", spec.clone()).await;
    let claim = jobs.claim().await.unwrap().unwrap();
    jobs.execute(&claim, &QualityExecutor::new(1).unwrap(), &port)
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let id = job_id(&operation, 0);
    assert_eq!(
        f.admin.job(&id).await.unwrap()["status"],
        "budget_exhausted"
    );
    jobs.execute(&claim, &QualityExecutor::new(1).unwrap(), &port)
        .await
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    f.line("other").await;
    f.enqueue("other", art_plan("other", &[CheckKind::HtmlDrawing]))
        .await;
    let claim = jobs.claim().await.unwrap().unwrap();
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
