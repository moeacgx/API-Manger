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
    async fn recheck_human_use(
        &self,
        _: &mut PgConnection,
        _: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, Error> {
        // 本合成 ACL 无有效期，快照及旧引用对应的 use 行锁已保持至提交。
        Ok(matches!(access.principal(), Principal::Human(_))
            && matches!(access.purpose(), EvidencePurpose::UseKnowledge(_)))
    }
    async fn recheck_history_disclosure(
        &self,
        _: &mut PgConnection,
        _: &Target,
        access: &EvidenceAccess,
    ) -> Result<bool, Error> {
        // 仅本合成 ACL 无有效期；候选引用的精确许可锁已经逐条持有到提交。
        Ok(access.purpose() == EvidencePurpose::DiscloseHistory
            && matches!(access.principal(), Principal::Human(_)))
    }
    async fn lock_snapshot(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, Error> {
        let row=sqlx::query("SELECT payload,business_version,evidence_version FROM fixture_ops_resources WHERE instance_id=$1 AND channel_id=$2 AND group_id=$3 AND model_id=$4 FOR SHARE")
            .bind(target.instance.as_str()).bind(target.channel.as_str()).bind(target.group.as_str()).bind(target.model.as_str()).fetch_optional(&mut *conn).await.map_err(|_|Error::Unavailable)?.ok_or(Error::NotFound)?;
        let evidence: Vec<Evidence> =
            serde_json::from_value(row.try_get("payload").unwrap()).map_err(|_| Error::Invalid)?;
        assert!(matches!(
            access.purpose(),
            EvidencePurpose::UseKnowledge(_) | EvidencePurpose::KnowledgeHypothesisSourceUse
        ));
        let refs: Vec<_> = evidence.iter().map(|e| e.reference.clone()).collect();
        if !source_permission(conn, target, access, &refs, "use").await? {
            return Err(Error::Forbidden);
        }
        Ok(VerifiedSnapshot {
            snapshot: Snapshot {
                target: target.clone(),
                business_version: row.get::<i64, _>("business_version") as u64,
                evidence,
            },
            evidence_version: row.get::<i64, _>("evidence_version") as u64,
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
        source_permission(conn, target, access, refs, "disclose").await
    }
    async fn lock_historical_use(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
        refs: &[EvidenceRef],
    ) -> Result<bool, Error> {
        assert_eq!(
            access.purpose(),
            EvidencePurpose::UseKnowledge(OperationKind::Rollback)
        );
        source_permission(conn, target, access, refs, "use").await
    }
}
struct FixtureAgent;
impl RegisteredAgent for FixtureAgent {
    async fn lock_proposer(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        _: &Id,
    ) -> Result<Id, Error> {
        let registered:Option<bool>=sqlx::query_scalar("SELECT enabled AND expires_at>clock_timestamp() FROM fixture_ops_agents WHERE purpose='knowledge_hypothesis' AND instance_id=$1 AND channel_id=$2 AND group_id=$3 AND model_id=$4 FOR SHARE")
            .bind(target.instance.as_str()).bind(target.channel.as_str()).bind(target.group.as_str()).bind(target.model.as_str()).fetch_optional(&mut *conn).await.map_err(|_|Error::Unavailable)?;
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
    sqlx::raw_sql("CREATE TABLE fixture_ops_source_acl(principal text,kind text,instance_id text,channel_id text,group_id text,model_id text,evidence_id text,evidence_version bigint,purpose text,enabled bool,PRIMARY KEY(principal,kind,instance_id,channel_id,group_id,model_id,evidence_id,evidence_version,purpose))").execute(pool).await.unwrap();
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
        for (principal, kind) in [
            (user.to_string(), "human"),
            ("registered-fixture-agent".to_owned(), "agent"),
        ] {
            for key in ["traffic-observation", "A", "B", "contrary", "recent"] {
                for purpose in ["use", "disclose"] {
                    source_grant(pool, &target, &principal, kind, key, purpose).await;
                }
            }
        }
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
    assert_eq!(
        first.revisions[0]
            .details
            .as_ref()
            .unwrap()
            .qualified_refs
            .len(),
        1
    );
    let original = first.revisions[0]
        .details
        .as_ref()
        .unwrap()
        .revision
        .clone();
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
    assert_eq!(confirmed.number, 2);
    let mut rollback = request(target, "shared", 2, Status::NeedsCheck, Reason::Rollback);
    rollback.operation = Operation::Rollback { source: 1 };
    let restored = replica.write_human(&identity, rollback).await.unwrap();
    assert_eq!(restored.number, 3);
    let restored_view = replica
        .history(&identity, &id("shared"), target, 2, None, 1)
        .await
        .unwrap();
    let restored_detail = restored_view.revisions[0].details.as_ref().unwrap();
    assert_eq!(restored_detail.revision.rollback_of, Some(1));
    assert_eq!(restored_detail.revision.change.status, Status::NeedsCheck);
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
    assert_eq!(
        page.revisions[0].details.as_ref().unwrap().revision,
        original
    );
    let page = replica
        .history(&identity, &id("shared"), target, 1, None, 1)
        .await
        .unwrap();
    assert_eq!(page.revisions[0].number, 2);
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
    assert_eq!(proposed.number, 1);
    let proposed_view = store
        .history(&identity, &id("agent"), target, 0, None, 1)
        .await
        .unwrap();
    let detail = proposed_view.revisions[0].details.as_ref().unwrap();
    assert!(detail.qualified_refs.is_empty());
    assert!(
        detail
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
    review_regressions(pool, &identity, target, user).await;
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
        Err(Error::Unauthenticated)
    ));
    assert_eq!(counts(pool).await, before);
}

async fn source_permission(
    conn: &mut PgConnection,
    target: &Target,
    access: &EvidenceAccess,
    refs: &[EvidenceRef],
    purpose: &str,
) -> Result<bool, Error> {
    let (principal, kind) = match access.principal() {
        Principal::Human(id) => (id, "human"),
        Principal::RegisteredAgent(id) => (id, "agent"),
    };
    for reference in refs {
        let allowed: Option<bool> = sqlx::query_scalar("SELECT enabled FROM fixture_ops_source_acl WHERE principal=$1 AND kind=$2 AND instance_id=$3 AND channel_id=$4 AND group_id=$5 AND model_id=$6 AND evidence_id=$7 AND evidence_version=$8 AND purpose=$9 FOR SHARE")
            .bind(principal.as_str()).bind(kind).bind(target.instance.as_str()).bind(target.channel.as_str()).bind(target.group.as_str()).bind(target.model.as_str()).bind(reference.id.as_str()).bind(reference.version as i64).bind(purpose).fetch_optional(&mut *conn).await.map_err(|_|Error::Unavailable)?;
        if allowed != Some(true) {
            return Ok(false);
        }
    }
    Ok(true)
}
async fn source_grant(
    pool: &PgPool,
    target: &Target,
    principal: &str,
    kind: &str,
    key: &str,
    purpose: &str,
) {
    sqlx::query("INSERT INTO fixture_ops_source_acl VALUES($1,$2,$3,$4,$5,$6,$7,1,$8,true) ON CONFLICT DO NOTHING")
        .bind(principal).bind(kind).bind(target.instance.as_str()).bind(target.channel.as_str()).bind(target.group.as_str()).bind(target.model.as_str()).bind(key).bind(purpose).execute(pool).await.unwrap();
}

async fn rollback_lineage_regressions(
    pool: &PgPool,
    store: &KnowledgeStore<FixtureEvidence>,
    owner: &RequestIdentity,
    restricted: &RequestIdentity,
    target: &Target,
    restricted_id: i64,
    owner_id: i64,
) {
    let mut source = evidence(target);
    source.reference.id = id("A");
    let mut current = evidence(target);
    current.reference.id = id("B");
    for (principal, key) in [(owner_id, "A"), (owner_id, "B")] {
        source_grant(pool, target, &principal.to_string(), "human", key, "use").await;
        source_grant(
            pool,
            target,
            &principal.to_string(),
            "human",
            key,
            "disclose",
        )
        .await;
    }
    payload(pool, target, vec![source]).await;
    store
        .write_human(
            owner,
            request(
                target,
                "rollback-lineage",
                0,
                Status::Reviewed,
                Reason::UserConfirmation,
            ),
        )
        .await
        .unwrap();
    for purpose in ["use", "disclose"] {
        source_grant(
            pool,
            target,
            &restricted_id.to_string(),
            "human",
            "B",
            purpose,
        )
        .await;
    }
    payload(pool, target, vec![current]).await;
    let mut rollback = request(
        target,
        "rollback-lineage",
        1,
        Status::NeedsCheck,
        Reason::Rollback,
    );
    rollback.operation = Operation::Rollback { source: 1 };
    assert!(
        matches!(
            store.write_human(restricted, rollback).await,
            Err(Error::Forbidden)
        ),
        "旧修订来源 A 没有回退使用许可"
    );
    let mut rollback = request(
        target,
        "rollback-lineage",
        1,
        Status::NeedsCheck,
        Reason::Rollback,
    );
    rollback.operation = Operation::Rollback { source: 1 };
    assert_eq!(store.write_human(owner, rollback).await.unwrap().number, 2);
    let owner_view = store
        .history(owner, &id("rollback-lineage"), target, 1, None, 1)
        .await
        .unwrap();
    let detail = owner_view.revisions[0].details.as_ref().unwrap();
    assert_eq!(detail.revision.rollback_of, Some(1));
    assert_eq!(detail.revision.change.lesson, Lesson::CheckTraffic);
    let restricted_view = store
        .history(restricted, &id("rollback-lineage"), target, 1, None, 1)
        .await
        .unwrap();
    assert_eq!(restricted_view.revisions[0].number, 2);
    assert!(
        restricted_view.revisions[0].details.is_none(),
        "当前可读 B 不能披露源版本 A 派生课题"
    );
    sqlx::query("UPDATE fixture_ops_source_acl SET enabled=false WHERE principal=$1 AND evidence_id='A' AND purpose='disclose'").bind(owner_id.to_string()).execute(pool).await.unwrap();
    for version in [1, 2] {
        let view = store
            .history(owner, &id("rollback-lineage"), target, version - 1, None, 1)
            .await
            .unwrap();
        assert!(
            view.revisions[0].details.is_none(),
            "源修订与回退均依赖被撤销的 A"
        );
    }
    sqlx::query("UPDATE fixture_ops_source_acl SET enabled=true WHERE principal=$1 AND evidence_id='A' AND purpose='disclose'").bind(owner_id.to_string()).execute(pool).await.unwrap();
    let mut rollback = request(
        target,
        "rollback-lineage",
        2,
        Status::NeedsCheck,
        Reason::Rollback,
    );
    rollback.operation = Operation::Rollback { source: 2 };
    assert_eq!(store.write_human(owner, rollback).await.unwrap().number, 3);
    let chained = store
        .history(owner, &id("rollback-lineage"), target, 2, None, 1)
        .await
        .unwrap();
    assert_eq!(
        chained.revisions[0]
            .details
            .as_ref()
            .unwrap()
            .revision
            .rollback_of,
        Some(2)
    );
    let mut head = 3;
    for _ in 0..29 {
        let mut rollback = request(
            target,
            "rollback-lineage",
            head,
            Status::NeedsCheck,
            Reason::Rollback,
        );
        rollback.operation = Operation::Rollback { source: head };
        head = store.write_human(owner, rollback).await.unwrap().number;
    }
    assert!(
        store
            .history(owner, &id("rollback-lineage"), target, 0, None, 100)
            .await
            .is_ok(),
        "最大支持深度仍可复核"
    );
    // 制作超出可写端口上限的隔离历史分支，模拟已有损坏/旧版本数据；读取必须拒绝详情。
    let mut tx = pool.begin().await.unwrap();
    for _ in 0..2 {
        let next = head + 1;
        sqlx::query("INSERT INTO ops_knowledge_revisions(entry_id,version,business_version,evidence_version,revision,qualified_refs,rollback_of) SELECT entry_id,$2,business_version,evidence_version,jsonb_set(jsonb_set(revision,'{number}',to_jsonb($2::bigint)),'{rollback_of}',to_jsonb($3::bigint)),qualified_refs,$3 FROM ops_knowledge_revisions WHERE entry_id=$1 AND version=$3")
            .bind("rollback-lineage").bind(next as i64).bind(head as i64).execute(&mut *tx).await.unwrap();
        sqlx::query("INSERT INTO ops_knowledge_audit(entry_id,version,principal_kind,principal_ref,operation) VALUES($1,$2,'human',$3,'rollback')")
            .bind("rollback-lineage").bind(next as i64).bind(owner_id.to_string()).execute(&mut *tx).await.unwrap();
        sqlx::query(
            "UPDATE ops_knowledge_entries SET head=$1 WHERE id='rollback-lineage' AND head=$2",
        )
        .bind(next as i64)
        .bind(head as i64)
        .execute(&mut *tx)
        .await
        .unwrap();
        head = next;
    }
    tx.commit().await.unwrap();
    let deep = store
        .history(owner, &id("rollback-lineage"), target, 0, None, 100)
        .await
        .unwrap();
    assert_eq!(deep.revisions.last().unwrap().number, head);
    assert!(
        deep.revisions.last().unwrap().details.is_none(),
        "超过固定历史深度保留版本信封并隐藏详情"
    );
}
struct ControlledClock {
    first: u64,
    final_time: u64,
    calls: std::sync::atomic::AtomicUsize,
}
impl StoreClock for ControlledClock {
    async fn now(&self, _: &mut PgConnection) -> Result<u64, Error> {
        Ok(
            if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                self.first
            } else {
                self.final_time
            },
        )
    }
}
async fn review_regressions(pool: &PgPool, identity: &RequestIdentity, target: &Target, user: i64) {
    // 同一目标的第二人只具有确认许可，取证使用与知识披露分别登记。
    let second:i64=sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) SELECT 'confirm-only',password_hash,'approver' FROM access_users WHERE id=$1 RETURNING id")
        .bind(user).fetch_one(pool).await.unwrap();
    let token = "b".repeat(64);
    sqlx::query(
        "INSERT INTO access_sessions(token_digest,actor_id,session_version) VALUES($1,$2,1)",
    )
    .bind(format!("{:x}", Sha256::digest(token.as_bytes())))
    .bind(second)
    .execute(pool)
    .await
    .unwrap();
    let confirmer = RequestIdentity::from_cookie(&token).unwrap();
    sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'read')")
        .bind(second)
        .bind(target.instance.as_str().parse::<i64>().unwrap())
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO ops_knowledge_grants SELECT $1,instance_id,channel_id,group_id,model_id,action,expires_at,enabled FROM ops_knowledge_grants WHERE actor_id=$2 AND action='confirm'").bind(second).bind(user).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO ops_knowledge_grants SELECT $1,instance_id,channel_id,group_id,model_id,action,expires_at,enabled FROM ops_knowledge_grants WHERE actor_id=$2 AND action IN ('rollback','edit')")
        .bind(second)
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    let store = KnowledgeStore::with_trusted_evidence(pool.clone(), FixtureEvidence);
    payload(pool, target, vec![evidence(target)]).await;
    let before = counts(pool).await;
    assert!(matches!(
        store
            .write_human(
                &confirmer,
                request(
                    target,
                    "confirm-only",
                    0,
                    Status::Reviewed,
                    Reason::UserConfirmation
                )
            )
            .await,
        Err(Error::Forbidden)
    ));
    assert_eq!(counts(pool).await, before);
    source_grant(
        pool,
        target,
        &second.to_string(),
        "human",
        "traffic-observation",
        "use",
    )
    .await;
    let receipt = store
        .write_human(
            &confirmer,
            request(
                target,
                "confirm-only",
                0,
                Status::Reviewed,
                Reason::UserConfirmation,
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&receipt).unwrap(),
        serde_json::json!({"number":1,"business_version":1})
    );
    // Rollback needs both exact-purpose permissions in the same transaction.
    source_grant(
        pool,
        target,
        &second.to_string(),
        "human",
        "traffic-observation",
        "use",
    )
    .await;
    store
        .write_human(
            identity,
            request(
                target,
                "rollback-only",
                0,
                Status::ObservedSupport,
                Reason::EvidenceUpdate,
            ),
        )
        .await
        .unwrap();
    for (allow_rollback, allow_edit) in [(true, false), (false, true)] {
        for (action, enabled) in [("rollback", allow_rollback), ("edit", allow_edit)] {
            sqlx::query(
                "UPDATE ops_knowledge_grants SET enabled=$1 WHERE actor_id=$2 AND action=$3",
            )
            .bind(enabled)
            .bind(second)
            .bind(action)
            .execute(pool)
            .await
            .unwrap();
        }
        let mut rollback = request(
            target,
            "rollback-only",
            1,
            Status::NeedsCheck,
            Reason::Rollback,
        );
        rollback.operation = Operation::Rollback { source: 1 };
        let before = counts(pool).await;
        assert!(matches!(
            store.write_human(&confirmer, rollback).await,
            Err(Error::Forbidden)
        ));
        assert_eq!(counts(pool).await, before);
    }
    for action in ["rollback", "edit"] {
        sqlx::query("UPDATE ops_knowledge_grants SET enabled=true WHERE actor_id=$1 AND action=$2")
            .bind(second)
            .bind(action)
            .execute(pool)
            .await
            .unwrap();
    }
    let mut rollback = request(
        target,
        "rollback-only",
        1,
        Status::NeedsCheck,
        Reason::Rollback,
    );
    rollback.operation = Operation::Rollback { source: 1 };
    assert_eq!(
        store
            .write_human(&confirmer, rollback)
            .await
            .unwrap()
            .number,
        2
    );
    assert!(matches!(
        store
            .history(&confirmer, &id("confirm-only"), target, 0, None, 10)
            .await,
        Err(Error::Forbidden)
    ));
    // 允许版本历史，但未授予事实来源披露：只能看到最小版本信封。
    sqlx::query("INSERT INTO ops_knowledge_grants SELECT $1,instance_id,channel_id,group_id,model_id,action,expires_at,enabled FROM ops_knowledge_grants WHERE actor_id=$2 AND action='read'").bind(second).bind(user).execute(pool).await.unwrap();
    let view = store
        .history(&confirmer, &id("confirm-only"), target, 0, None, 10)
        .await
        .unwrap();
    assert_eq!(view.revisions[0].number, 1);
    assert!(view.revisions[0].details.is_none());
    let visible = store
        .history(identity, &id("confirm-only"), target, 0, None, 10)
        .await
        .unwrap();
    assert!(visible.revisions[0].details.is_some());
    let mut newer = evidence(target);
    newer.reference.id = id("recent");
    payload(pool, target, vec![evidence(target), newer]).await;
    store
        .write_human(
            identity,
            request(
                target,
                "multi-source",
                0,
                Status::Reviewed,
                Reason::UserConfirmation,
            ),
        )
        .await
        .unwrap();
    let original = store
        .history(identity, &id("multi-source"), target, 0, None, 10)
        .await
        .unwrap();
    let archived = original.revisions[0]
        .details
        .as_ref()
        .unwrap()
        .revision
        .clone();
    sqlx::query("UPDATE fixture_ops_source_acl SET enabled=false WHERE principal=$1 AND evidence_id='traffic-observation' AND purpose='disclose'").bind(user.to_string()).execute(pool).await.unwrap();
    // 当前来源内容改变，不能拿新材料替换旧历史来绕过撤权。
    payload(pool, target, vec![]).await;
    let hidden = store
        .history(identity, &id("multi-source"), target, 0, None, 10)
        .await
        .unwrap();
    assert_eq!(hidden.revisions[0].number, 1);
    assert!(hidden.revisions[0].details.is_none());
    let serialized = serde_json::to_string(&hidden.revisions[0]).unwrap();
    for forbidden in [
        "traffic-observation",
        "recent",
        "qualified_refs",
        "Reviewed",
        "coverage",
        "evidence_version",
    ] {
        assert!(!serialized.contains(forbidden));
    }
    let closed = KnowledgeStore::unconfigured(pool.clone())
        .history(identity, &id("multi-source"), target, 0, None, 10)
        .await
        .unwrap();
    assert!(closed.revisions[0].details.is_none());
    sqlx::query(
        "UPDATE fixture_ops_source_acl SET enabled=true WHERE principal=$1 AND purpose='disclose'",
    )
    .bind(user.to_string())
    .execute(pool)
    .await
    .unwrap();
    let restored = store
        .history(identity, &id("multi-source"), target, 0, None, 10)
        .await
        .unwrap();
    assert_eq!(
        restored.revisions[0].details.as_ref().unwrap().revision,
        archived
    );
    rollback_lineage_regressions(pool, &store, identity, &confirmer, target, second, user).await;
    for (key, all_expired) in [("partial-expiry", false), ("all-expired", true)] {
        let mut older = evidence(target);
        older.window = Some(Window {
            start: 6300,
            end: 6400,
        });
        older.observed_at = Some(6400);
        let mut newer = older.clone();
        newer.reference.id = id("recent");
        if !all_expired {
            newer.window = Some(Window {
                start: 9900,
                end: 9999,
            });
            newer.observed_at = Some(9999);
        }
        payload(pool, target, vec![older, newer]).await;
        let controlled = KnowledgeStore::with_trusted_ports(
            pool.clone(),
            FixtureEvidence,
            ControlledClock {
                first: 10_000,
                final_time: 10_001,
                calls: std::sync::atomic::AtomicUsize::new(0),
            },
        );
        let before = counts(pool).await;
        let result = controlled
            .write_human(
                identity,
                request(target, key, 0, Status::Reviewed, Reason::UserConfirmation),
            )
            .await;
        if all_expired {
            assert!(matches!(result, Err(Error::EvidenceInsufficient)));
            assert_eq!(counts(pool).await, before);
        } else {
            let receipt = result.unwrap();
            let page = store
                .history(identity, &id(key), target, 0, None, 10)
                .await
                .unwrap();
            let persisted = page.revisions[0].details.as_ref().unwrap();
            assert_eq!(receipt.number, persisted.revision.number);
            assert_eq!(persisted.revision.created_at, 10_001);
            assert_eq!(
                persisted.qualified_refs,
                vec![EvidenceRef {
                    id: id("recent"),
                    version: 1
                }]
            );
            assert!(persisted.revision.evidence.flags.contains(&Flag::Stale));
            let refs: serde_json::Value = sqlx::query_scalar(
                "SELECT qualified_refs FROM ops_knowledge_revisions WHERE entry_id=$1",
            )
            .bind(key)
            .fetch_one(pool)
            .await
            .unwrap();
            assert_eq!(
                refs,
                serde_json::to_value(&persisted.qualified_refs).unwrap()
            );
        }
    }
}
