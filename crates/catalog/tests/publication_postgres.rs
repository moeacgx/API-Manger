#![cfg(feature = "postgres-integration")]
//! 仅隔离 PostgreSQL 使用的合成来源；不访问提供者。
use api_manger_access::{Access, Secret, authorization::RequestIdentity, postgres::PostgresStore};
use api_manger_catalog::{Catalog, Classification, Error, publication::*};
use chrono::{Duration, Utc};
use sqlx::{PgPool, Row, postgres::PgPoolOptions};
use std::borrow::Cow;
struct SyntheticAuthority;
impl PublicationAuthority for SyntheticAuthority {
    fn authorize_source(&self, s: &SourceScope) -> bool {
        s.namespace == "synthetic_publisher" && s.authority_digest == "a".repeat(64)
    }
    fn verify(&self, s: &SourceScope, f: &PublicationFact, c: &PublicationClaim) -> bool {
        self.authorize_source(s)
            && !f.before_listed
            && f.after_listed
            && f.event_id == c.event_id
            && f.site_id == s.site_id
            && f.group_id == s.group_id
            && c.evidence_digest == "b".repeat(64)
    }
}
#[tokio::test]
async fn publication_durable_first_legacy_relist_conflicts_permissions_and_rollback() {
    let url = std::env::var("DATABASE_URL").expect("显式隔离数据库配置");
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    let schema = format!("publication_{}", Utc::now().timestamp_nanos_opt().unwrap());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let empty_schema = format!("{schema}_empty");
    sqlx::query(&format!("CREATE SCHEMA {empty_schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let empty_options = admin
        .connect_options()
        .as_ref()
        .clone()
        .options([("search_path", empty_schema.as_str())]);
    let empty = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(empty_options)
        .await
        .unwrap();
    sqlx::migrate!("../../migrations")
        .run(&empty)
        .await
        .unwrap();
    sqlx::migrate!("../../migrations")
        .run(&empty)
        .await
        .unwrap();
    empty.close().await;
    sqlx::query(&format!("DROP SCHEMA {empty_schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    let options = admin
        .connect_options()
        .as_ref()
        .clone()
        .options([("search_path", schema.as_str())]);
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .unwrap();
    let test_pool = pool.clone();
    let outcome = tokio::spawn(async move {
        tokio::time::timeout(std::time::Duration::from_secs(45), exercise(test_pool))
            .await
            .expect("45秒测试上限")
    })
    .await;
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
    outcome.unwrap();
}
async fn latest(pool: &PgPool, group: &str) -> String {
    sqlx::query_scalar("SELECT id FROM catalog_publication_events WHERE group_id=$1 AND kind='listed' ORDER BY sequence DESC LIMIT 1").bind(group).fetch_one(pool).await.unwrap()
}
async fn read(pool: &PgPool, id: &RequestIdentity) -> serde_json::Value {
    let mut tx = pool.begin().await.unwrap();
    let result = recent_on(&mut tx, id, "codex", "fixture", Utc::now())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    result
}
async fn exercise(pool: PgPool) {
    let mut old = sqlx::migrate!("../../migrations");
    old.migrations = Cow::Owned(
        old.iter()
            .filter(|m| m.version < 202612070219)
            .cloned()
            .collect(),
    );
    old.run(&pool).await.unwrap();
    let catalog = Catalog::new(pool.clone());
    let site_id: String = sqlx::query_scalar("INSERT INTO catalog_sites(name,entry_url) VALUES('虚构站点','https://publication.invalid') RETURNING id")
        .fetch_one(&pool).await.unwrap();
    let legacy = catalog
        .insert_group(&site_id, "legacy", "旧组", "", true)
        .await
        .unwrap();
    let legacy_line = catalog
        .insert_line(&legacy, "fixture", "fixture", true)
        .await
        .unwrap();
    sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
    sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_publication_events")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0, "不回填旧目录");
    let access = Access::new(PostgresStore::new(pool.clone()));
    let secret = Secret::new("publication-isolated-synthetic-2026".into());
    let actor = access
        .initialize("publication.fixture", secret.clone())
        .await
        .unwrap();
    let token = access.login("publication.fixture", secret).await.unwrap();
    let identity = RequestIdentity::from_cookie(token.as_str()).unwrap();
    let authorized = Catalog::authorized(pool.clone(), identity.clone());
    assert!(catalog.collect_site(&site_id).await.is_err());
    let account: String = sqlx::query_scalar(
        "INSERT INTO catalog_upstream_accounts(site_id,display_name) VALUES($1,'fixture account') RETURNING id",
    )
    .bind(&site_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO catalog_site_api_connections(site_id,account_id,envelope_scope,version,api_base_url,method,sealed,verified_at) VALUES($1,$2,'account',1,'https://connected.example.test','key',decode(repeat('ab',33),'hex'),clock_timestamp())")
        .bind(&site_id).bind(&account).execute(&pool).await.unwrap();
    let site = catalog.collect_site(&site_id).await.unwrap();
    catalog
        .set_authorization(&site.id, "authorized")
        .await
        .unwrap();
    sqlx::query("INSERT INTO catalog_favorites(actor_id,site_id) VALUES($1,$2)")
        .bind(actor)
        .bind(&site.id)
        .execute(&pool)
        .await
        .unwrap();
    let group = catalog
        .insert_group(&site.id, "fresh", "新组", "", false)
        .await
        .unwrap();
    let line = catalog
        .insert_line(&group, "fixture", "fixture", false)
        .await
        .unwrap();
    for g in [&group, &legacy] {
        catalog
            .classify(
                g,
                1,
                Classification {
                    category_key: Some("codex".into()),
                    tag_keys: vec![],
                },
            )
            .await
            .unwrap();
    }
    assert_eq!(read(&pool, &identity).await["state"], "unavailable");
    let scope = SourceScope {
        site_id: site.id.clone(),
        group_id: group.clone(),
        namespace: "synthetic_publisher".into(),
        authority_digest: "a".repeat(64),
    };
    assert_eq!(
        catalog
            .publication_source(&scope, 0, true, &SyntheticAuthority)
            .await,
        Err(Error::Unauthenticated)
    );
    assert_eq!(
        authorized
            .publication_source(&scope, 0, true, &DenyPublicationAuthority)
            .await,
        Err(Error::Forbidden)
    );
    assert_eq!(
        authorized
            .publication_source(&scope, 0, true, &SyntheticAuthority)
            .await
            .unwrap(),
        1
    );
    let (left, right) = tokio::join!(
        catalog.set_line_state(&line, 2, true, true),
        catalog.set_line_state(&line, 2, true, true)
    );
    assert!(matches!(
        (&left, &right),
        (Ok(()), Err(Error::Conflict)) | (Err(Error::Conflict), Ok(()))
    ));
    let event = latest(&pool, &group).await;
    let claim = PublicationClaim {
        event_id: event.clone(),
        source_version: 1,
        operation_digest: "c".repeat(64),
        evidence_digest: "b".repeat(64),
        occurred_at: chrono::DateTime::from_timestamp_micros(
            (Utc::now() - Duration::seconds(1)).timestamp_micros(),
        )
        .unwrap(),
        complete_from_origin: true,
    };
    assert_eq!(
        authorized
            .attest_publication(&scope, &claim, &DenyPublicationAuthority)
            .await,
        Err(Error::Forbidden)
    );
    let (a, b) = tokio::join!(
        authorized.attest_publication(&scope, &claim, &SyntheticAuthority),
        authorized.attest_publication(&scope, &claim, &SyntheticAuthority)
    );
    assert_eq!(a.unwrap(), "first_publication");
    assert_eq!(b.unwrap(), "first_publication");
    let mut changed = claim.clone();
    changed.complete_from_origin = false;
    assert_eq!(
        authorized
            .attest_publication(&scope, &changed, &SyntheticAuthority)
            .await,
        Err(Error::Conflict)
    );
    let mut wrong = scope.clone();
    wrong.site_id = "unknown-site".into();
    assert_eq!(
        authorized
            .attest_publication(&wrong, &claim, &SyntheticAuthority)
            .await,
        Err(Error::NotFound)
    );
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_publication_events")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("UPDATE catalog_groups SET listed=false,version=version+1 WHERE id=$1")
        .bind(&group)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM catalog_publication_events")
            .fetch_one(&pool)
            .await
            .unwrap(),
        before
    );
    assert!(
        sqlx::query("UPDATE catalog_publication_events SET generation=999 WHERE id=$1")
            .bind(&event)
            .execute(&pool)
            .await
            .is_err()
    );
    let before_read:serde_json::Value=sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(s)) FROM access_sessions s),(SELECT count(*) FROM catalog_publication_events),(SELECT count(*) FROM catalog_publication_proofs),(SELECT count(*) FROM catalog_publication_source_history))").fetch_one(&pool).await.unwrap();
    let first = read(&pool, &identity).await;
    let after_read:serde_json::Value=sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(s)) FROM access_sessions s),(SELECT count(*) FROM catalog_publication_events),(SELECT count(*) FROM catalog_publication_proofs),(SELECT count(*) FROM catalog_publication_source_history))").fetch_one(&pool).await.unwrap();
    assert_eq!(before_read, after_read, "读取不能刷新会话或写发布事件");
    assert_eq!(first["items"][0]["classification"], "first_publication");
    assert_eq!(first["items"][0]["currently_available"], true);
    catalog
        .set_line_state(&line, 3, false, false)
        .await
        .unwrap();
    assert_eq!(
        read(&pool, &identity).await["items"][0]["currently_available"],
        false
    );
    catalog.set_line_state(&line, 4, true, true).await.unwrap();
    let mut relist = claim.clone();
    relist.event_id = latest(&pool, &group).await;
    relist.operation_digest = "d".repeat(64);
    // 一个来源操作键不能选择性重放到不同事件。
    let mut reused = relist.clone();
    reused.operation_digest = claim.operation_digest.clone();
    assert_eq!(
        authorized
            .attest_publication(&scope, &reused, &SyntheticAuthority)
            .await,
        Err(Error::Conflict)
    );
    assert_eq!(
        authorized
            .attest_publication(&scope, &relist, &SyntheticAuthority)
            .await
            .unwrap(),
        "relist"
    );
    catalog
        .set_line_state(&legacy_line, 2, false, false)
        .await
        .unwrap();
    catalog
        .set_line_state(&legacy_line, 3, true, true)
        .await
        .unwrap();
    let legacy_scope = SourceScope {
        group_id: legacy.clone(),
        ..scope.clone()
    };
    authorized
        .publication_source(&legacy_scope, 0, true, &SyntheticAuthority)
        .await
        .unwrap();
    let legacy_claim = PublicationClaim {
        event_id: latest(&pool, &legacy).await,
        operation_digest: "e".repeat(64),
        ..claim.clone()
    };
    assert_eq!(
        authorized
            .attest_publication(&legacy_scope, &legacy_claim, &SyntheticAuthority)
            .await
            .unwrap(),
        "verified_publication"
    );
    let restarted = Catalog::authorized(pool.clone(), identity.clone());
    assert_eq!(
        restarted
            .attest_publication(&scope, &claim, &SyntheticAuthority)
            .await
            .unwrap(),
        "first_publication"
    );
    authorized
        .publication_source(&scope, 1, false, &DenyPublicationAuthority)
        .await
        .unwrap();
    assert_eq!(
        authorized
            .attest_publication(&scope, &claim, &SyntheticAuthority)
            .await,
        Err(Error::Forbidden)
    );
    assert!(
        read(&pool, &identity).await["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["group_id"] != group)
    );
    authorized
        .publication_source(&scope, 2, true, &SyntheticAuthority)
        .await
        .unwrap();
    assert!(
        read(&pool, &identity).await["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["group_id"] != group),
        "旧代数不复活"
    );
    sqlx::query("UPDATE access_users SET role='reader' WHERE id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        authorized
            .publication_source(&scope, 3, false, &DenyPublicationAuthority)
            .await,
        Err(Error::Forbidden)
    );
    sqlx::query("DELETE FROM catalog_favorites WHERE actor_id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        read(&pool, &identity).await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let row = sqlx::query("SELECT count(*) count FROM catalog_publication_proofs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<i64, _>("count"), 3);
    sqlx::query("UPDATE access_users SET role='administrator' WHERE id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    signed_native_port(&pool, &catalog, &authorized, &site.id).await;
}

// 固定合成密钥只用于隔离测试；通过实际事务端口验证，不伪造验真回调。
async fn signed_native_port(pool: &PgPool, catalog: &Catalog, authorized: &Catalog, site: &str) {
    use api_manger_catalog::publication::signed::{OriginPermission, PinnedPublisher};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let signer = Ed25519KeyPair::from_seed_unchecked(&[37; 32]).unwrap();
    let group = catalog
        .insert_group(site, "signed", "签名合成组", "", false)
        .await
        .unwrap();
    let line = catalog
        .insert_line(&group, "fixture", "fixture", false)
        .await
        .unwrap();
    let pin = PinnedPublisher::install(
        site,
        &group,
        "signed_fixture",
        signer.public_key().as_ref().try_into().unwrap(),
        OriginPermission::CompleteHistory,
    )
    .unwrap();
    let signature = signer.sign(&pin.source_message(1).unwrap());
    let source = pin.source_authority(1, signature.as_ref()).unwrap();
    assert_eq!(
        authorized
            .publication_source(pin.scope(), 0, true, &source)
            .await
            .unwrap(),
        1
    );
    catalog.set_line_state(&line, 1, true, true).await.unwrap();
    let event = latest(pool, &group).await;
    let e = sqlx::query("SELECT e.*,p.kind previous_kind FROM catalog_publication_events e JOIN catalog_publication_events p ON p.id=e.predecessor WHERE e.id=$1")
        .bind(&event).fetch_one(pool).await.unwrap();
    let fact = PublicationFact {
        site_id: site.into(),
        group_id: group.clone(),
        event_id: event.clone(),
        group_version: e.get("group_version"),
        generation: e.get("generation"),
        before_listed: e.get("before_listed"),
        after_listed: e.get("after_listed"),
        predecessor_kind: e.get("previous_kind"),
        predecessor: e.get("predecessor"),
        recorded_at: e.get("recorded_at"),
    };
    let claim = PublicationClaim {
        event_id: event,
        source_version: 1,
        operation_digest: "8".repeat(64),
        evidence_digest: "9".repeat(64),
        occurred_at: fact.recorded_at,
        complete_from_origin: true,
    };
    let signature = signer.sign(&pin.publication_message(&fact, &claim).unwrap());
    let proof = pin.publication_authority(signature.as_ref()).unwrap();
    let count_before: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_publication_proofs")
        .fetch_one(pool)
        .await
        .unwrap();
    let mut tampered = claim.clone();
    tampered.evidence_digest = "7".repeat(64);
    assert_eq!(
        authorized
            .attest_publication(pin.scope(), &tampered, &proof)
            .await,
        Err(Error::Forbidden)
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM catalog_publication_proofs")
            .fetch_one(pool)
            .await
            .unwrap(),
        count_before
    );
    for _ in 0..2 {
        assert_eq!(
            authorized
                .attest_publication(pin.scope(), &claim, &proof)
                .await
                .unwrap(),
            "first_publication"
        );
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM catalog_publication_proofs")
            .fetch_one(pool)
            .await
            .unwrap(),
        count_before + 1
    );
    assert_eq!(
        authorized
            .publication_source(pin.scope(), 1, false, &DenyPublicationAuthority)
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        authorized
            .publication_source(pin.scope(), 2, true, &source)
            .await,
        Err(Error::Forbidden)
    );
    let signature = signer.sign(&pin.source_message(3).unwrap());
    let renewed = pin.source_authority(3, signature.as_ref()).unwrap();
    assert_eq!(
        authorized
            .publication_source(pin.scope(), 2, true, &renewed)
            .await
            .unwrap(),
        3
    );
    assert_eq!(
        authorized
            .attest_publication(pin.scope(), &claim, &proof)
            .await,
        Err(Error::Forbidden)
    );
    let mut renewed_claim = claim.clone();
    renewed_claim.source_version = 3;
    assert_eq!(
        authorized
            .attest_publication(pin.scope(), &renewed_claim, &proof)
            .await,
        Err(Error::Forbidden)
    );
}
