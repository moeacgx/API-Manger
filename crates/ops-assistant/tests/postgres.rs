#![cfg(feature = "postgres-integration")]
use api_manger_access::authorization::RequestIdentity;
use api_manger_ops_assistant::{evidence::*, knowledge::*, store::*, *};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, Row, migrate::Migrator, postgres::PgPoolOptions};
use std::{
    borrow::Cow,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn id(s: &str) -> Id {
    Id::new(s).unwrap()
}
struct FixtureEvidence;
impl VerifiedEvidence for FixtureEvidence {
    async fn lock_snapshot(
        &self,
        conn: &mut PgConnection,
        target: &Target,
    ) -> Result<VerifiedSnapshot, Error> {
        let row=sqlx::query("SELECT payload,business_version,evidence_version FROM fixture_ops_resources WHERE instance_id=$1 AND channel_id=$2 AND group_id=$3 AND model_id=$4 FOR SHARE")
            .bind(target.instance.as_str()).bind(target.channel.as_str()).bind(target.group.as_str()).bind(target.model.as_str()).fetch_optional(conn).await.map_err(|_|Error::Unavailable)?.ok_or(Error::NotFound)?;
        let evidence =
            serde_json::from_value(row.try_get("payload").unwrap()).map_err(|_| Error::Invalid)?;
        Ok(VerifiedSnapshot {
            snapshot: Snapshot {
                target: target.clone(),
                business_version: row.get::<i64, _>("business_version") as u64,
                evidence,
            },
            evidence_version: row.get::<i64, _>("evidence_version") as u64,
        })
    }
}
struct FixtureAgent;
impl RegisteredAgent for FixtureAgent {
    async fn lock_proposer(&self, conn: &mut PgConnection, target: &Target) -> Result<Id, Error> {
        let registered:Option<bool>=sqlx::query_scalar("SELECT enabled AND expires_at>clock_timestamp() FROM fixture_ops_agents WHERE purpose='knowledge_hypothesis' AND instance_id=$1 AND channel_id=$2 AND group_id=$3 AND model_id=$4 FOR SHARE")
            .bind(target.instance.as_str()).bind(target.channel.as_str()).bind(target.group.as_str()).bind(target.model.as_str()).fetch_optional(conn).await.map_err(|_|Error::Unavailable)?;
        if registered != Some(true) {
            return Err(Error::Forbidden);
        }
        Ok(id("registered-fixture-agent"))
    }
}
fn request(target: &Target, key: &str, head: u64, status: Status, reason: Reason) -> Write {
    Write {
        id: id(key),
        target: target.clone(),
        expected_head: head,
        expected_business_version: 1,
        expected_evidence_version: 1,
        operation: Operation::Append(Change {
            lesson: Lesson::CheckTraffic,
            status,
            reason,
        }),
    }
}
fn evidence(target: &Target) -> Evidence {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    Evidence {
        reference: EvidenceRef {
            id: id("traffic-observation"),
            version: 1,
        },
        source: Source::NewApiMaoTraffic,
        resource: id("real-resource-fixture"),
        scope: target.clone(),
        window: Some(Window {
            start: now - 60,
            end: now - 1,
        }),
        observed_at: Some(now),
        coverage: Some(100),
        summary: Summary::Available,
    }
}
async fn payload(pool: &PgPool, target: &Target, items: Vec<Evidence>) {
    sqlx::query("UPDATE fixture_ops_resources SET payload=$1 WHERE instance_id=$2")
        .bind(serde_json::to_value(items).unwrap())
        .bind(target.instance.as_str())
        .execute(pool)
        .await
        .unwrap();
}
async fn counts(pool: &PgPool) -> (i64, i64) {
    (
        sqlx::query_scalar("SELECT count(*) FROM ops_knowledge_revisions")
            .fetch_one(pool)
            .await
            .unwrap(),
        sqlx::query_scalar("SELECT count(*) FROM ops_knowledge_audit")
            .fetch_one(pool)
            .await
            .unwrap(),
    )
}

#[tokio::test]
async fn isolated_postgres_knowledge_store_contract() {
    assert!(std::env::var("CI").is_ok(), "仅运行于 Linux 隔离 CI 数据库");
    let url = std::env::var("DATABASE_URL").expect("隔离 CI 必须显式提供数据库");
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .unwrap();
    let schema = format!(
        "ops_store_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let search = schema.clone();
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .after_connect(move |conn, _| {
            let search = search.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path TO {search}"))
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    // 无本机服务；同时覆盖空库、增量和重复执行。panic 仍由外层任务清理自己创建的 schema。
    let runner = pool.clone();
    let mut task = tokio::spawn(async move { contract(&runner).await });
    let result = tokio::time::timeout(Duration::from_secs(50), &mut task).await;
    if result.is_err() {
        task.abort();
        let _ = task.await;
    }
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
    result.expect("测试须在50秒内完成").expect("契约断言失败");
}
async fn contract(pool: &PgPool) {
    let migrations = sqlx::migrate!("../../migrations");
    let prior = Migrator {
        migrations: Cow::Owned(
            migrations
                .iter()
                .filter(|m| m.version < 202612070020)
                .cloned()
                .collect(),
        ),
        ignore_missing: false,
        locking: true,
        no_tx: false,
    };
    prior.run(pool).await.unwrap();
    migrations.run(pool).await.unwrap();
    migrations.run(pool).await.unwrap();
    sqlx::raw_sql("CREATE TABLE fixture_ops_resources(instance_id text,channel_id text,group_id text,model_id text,business_version bigint,evidence_version bigint,payload jsonb,PRIMARY KEY(instance_id,channel_id,group_id,model_id)); CREATE TABLE fixture_ops_agents(purpose text,instance_id text,channel_id text,group_id text,model_id text,enabled bool,expires_at timestamptz)").execute(pool).await.unwrap();
    let user:i64=sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) VALUES('knowledge-fixture','not-an-authentication-secret','administrator') RETURNING id").fetch_one(pool).await.unwrap();
    let token = "a".repeat(64);
    let digest = format!("{:x}", Sha256::digest(token.as_bytes()));
    sqlx::query(
        "INSERT INTO access_sessions(token_digest,actor_id,session_version) VALUES($1,$2,1)",
    )
    .bind(digest)
    .bind(user)
    .execute(pool)
    .await
    .unwrap();
    let identity = RequestIdentity::from_cookie(&token).unwrap();
    let mut targets = vec![];
    for _ in 0..2 {
        let instance: i64 = sqlx::query_scalar(
            "INSERT INTO access_instances(display_name) VALUES('same-name') RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')",
        )
        .bind(user)
        .bind(instance)
        .execute(pool)
        .await
        .unwrap();
        let target = Target {
            instance: id(&instance.to_string()),
            channel: id("same-channel"),
            group: id("same-group"),
            model: id("same-model"),
        };
        for action in ["read", "edit", "confirm", "invalidate", "rollback"] {
            sqlx::query("INSERT INTO ops_knowledge_grants(actor_id,instance_id,channel_id,group_id,model_id,action,enabled,expires_at) VALUES($1,$2,$3,$4,$5,$6,true,clock_timestamp()+interval '1 hour')")
                .bind(user).bind(instance).bind(target.channel.as_str()).bind(target.group.as_str()).bind(target.model.as_str()).bind(action).execute(pool).await.unwrap();
        }
        sqlx::query("INSERT INTO fixture_ops_resources VALUES($1,$2,$3,$4,1,1,$5)")
            .bind(target.instance.as_str())
            .bind(target.channel.as_str())
            .bind(target.group.as_str())
            .bind(target.model.as_str())
            .bind(serde_json::to_value(vec![evidence(&target)]).unwrap())
            .execute(pool)
            .await
            .unwrap();
        targets.push(target);
    }
    let target = &targets[0];
    let store = KnowledgeStore::with_trusted_evidence(pool.clone(), FixtureEvidence);
    let unconfigured = KnowledgeStore::unconfigured(pool.clone());
    assert!(matches!(
        unconfigured
            .write_human(
                &identity,
                request(
                    target,
                    "unconfigured",
                    0,
                    Status::ObservedSupport,
                    Reason::EvidenceUpdate
                )
            )
            .await,
        Err(Error::Unavailable)
    ));
    assert_eq!(counts(pool).await, (0, 0));
    let (a, b) = tokio::join!(
        store.write_human(
            &identity,
            request(
                target,
                "shared",
                0,
                Status::ObservedSupport,
                Reason::EvidenceUpdate
            )
        ),
        store.write_human(
            &identity,
            request(
                target,
                "shared",
                0,
                Status::ObservedSupport,
                Reason::EvidenceUpdate
            )
        )
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    assert!(matches!(a, Err(Error::Conflict)) || matches!(b, Err(Error::Conflict)));
    assert_eq!(counts(pool).await, (1, 1));
    let replica = KnowledgeStore::with_trusted_evidence(pool.clone(), FixtureEvidence);
    let first = replica
        .history(&identity, &id("shared"), target, 0, None, 1)
        .await
        .unwrap();
    assert_eq!(first.head, 1);
    assert_eq!(first.revisions[0].qualified_refs.len(), 1);
    let original = first.revisions[0].revision.clone();
    assert!(matches!(
        replica
            .write_human(
                &identity,
                request(
                    &targets[1],
                    "shared",
                    1,
                    Status::Reviewed,
                    Reason::UserConfirmation
                )
            )
            .await,
        Err(Error::Forbidden)
    ));
    let mut stale = request(
        target,
        "shared",
        1,
        Status::Reviewed,
        Reason::UserConfirmation,
    );
    stale.expected_business_version = 2;
    assert!(matches!(
        store.write_human(&identity, stale).await,
        Err(Error::Conflict)
    ));
    let mut stale = request(
        target,
        "shared",
        1,
        Status::Reviewed,
        Reason::UserConfirmation,
    );
    stale.expected_evidence_version = 2;
    assert!(matches!(
        store.write_human(&identity, stale).await,
        Err(Error::Conflict)
    ));
    for action in ["confirm", "invalidate", "rollback"] {
        sqlx::query("UPDATE ops_knowledge_grants SET enabled=false WHERE action=$1")
            .bind(action)
            .execute(pool)
            .await
            .unwrap();
        let mut req = request(
            target,
            "shared",
            1,
            Status::Reviewed,
            Reason::UserConfirmation,
        );
        if action == "invalidate" {
            req.operation = Operation::Append(Change {
                lesson: Lesson::CheckTraffic,
                status: Status::Invalidated,
                reason: Reason::EvidenceExpired,
            });
        }
        if action == "rollback" {
            req.operation = Operation::Rollback { source: 1 };
        }
        assert!(matches!(
            store.write_human(&identity, req).await,
            Err(Error::Forbidden)
        ));
        assert_eq!(counts(pool).await, (1, 1));
        sqlx::query("UPDATE ops_knowledge_grants SET enabled=true WHERE action=$1")
            .bind(action)
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE ops_knowledge_grants SET enabled=false WHERE action='read'")
        .execute(pool)
        .await
        .unwrap();
    let confirmed = store
        .write_human(
            &identity,
            request(
                target,
                "shared",
                1,
                Status::Reviewed,
                Reason::UserConfirmation,
            ),
        )
        .await
        .unwrap();
    assert!(
        !format!("{confirmed:?}").contains("traffic-observation"),
        "确认回执不应泄露没有读取许可的证据引用"
    );
    sqlx::query("UPDATE ops_knowledge_grants SET enabled=true WHERE action='read'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(confirmed.revision.number, 2);
    let mut rollback = request(target, "shared", 2, Status::NeedsCheck, Reason::Rollback);
    rollback.operation = Operation::Rollback { source: 1 };
    let restored = replica.write_human(&identity, rollback).await.unwrap();
    assert_eq!(restored.revision.number, 3);
    assert_eq!(restored.revision.rollback_of, Some(1));
    assert_eq!(restored.revision.change.status, Status::NeedsCheck);
    let page = replica
        .history(
            &identity,
            &id("shared"),
            target,
            0,
            Some(first.through),
            100,
        )
        .await
        .unwrap();
    assert_eq!(page.revisions.len(), 1);
    assert_eq!(page.revisions[0].revision, original);
    let page = replica
        .history(&identity, &id("shared"), target, 1, None, 1)
        .await
        .unwrap();
    assert_eq!(page.revisions[0].revision.number, 2);
    assert!(
        sqlx::query("UPDATE ops_knowledge_revisions SET business_version=2")
            .execute(pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query("DELETE FROM ops_knowledge_audit")
            .execute(pool)
            .await
            .is_err()
    );
    for source in [Source::Simulation, Source::Estimate, Source::ManualRecord] {
        let mut e = evidence(target);
        e.source = source;
        payload(pool, target, vec![e]).await;
        assert!(matches!(
            store
                .write_human(
                    &identity,
                    request(
                        target,
                        "weak",
                        0,
                        Status::ObservedSupport,
                        Reason::EvidenceUpdate
                    )
                )
                .await,
            Err(Error::EvidenceInsufficient)
        ));
    }
    payload(pool, target, vec![]).await;
    assert!(matches!(
        store
            .write_human(
                &identity,
                request(
                    target,
                    "missing",
                    0,
                    Status::Reviewed,
                    Reason::UserConfirmation
                )
            )
            .await,
        Err(Error::EvidenceInsufficient)
    ));
    let mut weak = evidence(target);
    weak.coverage = Some(1);
    payload(pool, target, vec![weak]).await;
    assert!(matches!(
        store
            .write_human(
                &identity,
                request(
                    target,
                    "weak",
                    0,
                    Status::ObservedSupport,
                    Reason::EvidenceUpdate
                )
            )
            .await,
        Err(Error::EvidenceInsufficient)
    ));
    let mut contrary = evidence(target);
    contrary.reference.id = id("contrary");
    contrary.summary = Summary::Unavailable;
    payload(pool, target, vec![evidence(target), contrary]).await;
    assert!(matches!(
        store
            .write_human(
                &identity,
                request(
                    target,
                    "weak",
                    0,
                    Status::ObservedSupport,
                    Reason::EvidenceUpdate
                )
            )
            .await,
        Err(Error::EvidenceInsufficient)
    ));
    let before = counts(pool).await;
    assert!(matches!(
        store
            .propose_agent(
                &Unconfigured,
                request(
                    target,
                    "agent",
                    0,
                    Status::Hypothesis,
                    Reason::AgentSuggestion
                )
            )
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        store
            .propose_agent(
                &FixtureAgent,
                request(
                    target,
                    "agent",
                    0,
                    Status::Reviewed,
                    Reason::UserConfirmation
                )
            )
            .await,
        Err(Error::Forbidden)
    ));
    assert_eq!(counts(pool).await, before);
    sqlx::query("INSERT INTO fixture_ops_agents VALUES('knowledge_hypothesis',$1,$2,$3,$4,true,clock_timestamp()+interval '1 hour')")
        .bind(target.instance.as_str()).bind(target.channel.as_str()).bind(target.group.as_str()).bind(target.model.as_str()).execute(pool).await.unwrap();
    let proposed = store
        .propose_agent(
            &FixtureAgent,
            request(
                target,
                "agent",
                0,
                Status::Hypothesis,
                Reason::AgentSuggestion,
            ),
        )
        .await
        .unwrap();
    assert!(proposed.qualified_refs.is_empty());
    assert!(
        proposed
            .revision
            .evidence
            .flags
            .contains(&Flag::Contradictory)
    );
    payload(pool, target, vec![evidence(target)]).await;
    store
        .write_human(
            &identity,
            request(
                target,
                "expiry",
                0,
                Status::ObservedSupport,
                Reason::EvidenceUpdate,
            ),
        )
        .await
        .unwrap();
    let mut expired = evidence(target);
    expired.window = Some(Window { start: 1, end: 2 });
    expired.observed_at = Some(3);
    payload(pool, target, vec![expired]).await;
    let before = counts(pool).await;
    let mut wrong = request(
        target,
        "expiry",
        1,
        Status::Invalidated,
        Reason::EvidenceExpired,
    );
    if let Operation::Append(ref mut c) = wrong.operation {
        c.lesson = Lesson::ReconcileCost;
    }
    assert!(matches!(
        store.write_human(&identity, wrong).await,
        Err(Error::Conflict)
    ));
    assert_eq!(counts(pool).await, before);
    store
        .write_human(
            &identity,
            request(
                target,
                "expiry",
                1,
                Status::Invalidated,
                Reason::EvidenceExpired,
            ),
        )
        .await
        .unwrap();
    let before = counts(pool).await;
    sqlx::query("UPDATE access_grants SET permission='configure' WHERE actor_id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    assert!(matches!(
        store
            .write_human(
                &identity,
                request(
                    target,
                    "revoked",
                    0,
                    Status::NeedsCheck,
                    Reason::EvidenceUpdate
                )
            )
            .await,
        Err(Error::Forbidden)
    ));
    assert_eq!(counts(pool).await, before);
    sqlx::query("UPDATE access_grants SET permission='read' WHERE actor_id=$1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '1 hour'")
        .execute(pool)
        .await
        .unwrap();
    assert!(matches!(
        replica
            .history(&identity, &id("shared"), target, 0, None, 10)
            .await,
        Err(Error::Forbidden)
    ));
    assert_eq!(counts(pool).await, before);
}
