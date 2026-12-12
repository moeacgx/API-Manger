//! 复用 discovery_application 隔离库与会话；只构造普通数据库读写，不调用采集器。
use api_manger_catalog::Error;
use api_manger_discovery::{Discovery, FetchState};
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;

fn receipt(source: &str, status: &str) -> Value {
    json!({
        "source_id": source, "operation_id": "snapshot_read", "status": status,
        "captured_at": "2026-12-01T00:00:00Z", "source_kind": "original_new_api",
        "permission": "approved_export", "permission_reference": "synthetic-read-contract",
        "acquisition": "server_fetch", "snapshots": []
    })
}

async fn fingerprint(pool: &PgPool) -> Value {
    // 比较完整行（含 xmin），同时观察目录、授权、会话和审计；读连接另设只读约束。
    sqlx::query_scalar("SELECT jsonb_build_array(
        (SELECT jsonb_agg(to_jsonb(o) || jsonb_build_object('xmin',o.xmin::text) ORDER BY source_id,operation_id) FROM discovery_fetch_operations o),
        (SELECT jsonb_agg(to_jsonb(o) || jsonb_build_object('xmin',o.xmin::text) ORDER BY source_id,operation_id) FROM discovery_operations o),
        (SELECT jsonb_agg(to_jsonb(a) ORDER BY source_id) FROM discovery_source_authorizations a),
        (SELECT count(*) FROM catalog_sites), (SELECT count(*) FROM catalog_snapshots),
        (SELECT count(*) FROM access_business_audit),
        (SELECT jsonb_agg(jsonb_build_array(actor_id,session_version,created_at,last_seen_at) ORDER BY actor_id,created_at) FROM access_sessions),
        (SELECT count(*) FROM catalog_site_icons), (SELECT count(*) FROM discovery_icon_cache))")
        .fetch_one(pool).await.unwrap()
}

async fn get(app: &axum::Router, token: &str, source: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/discovery/sources/{source}/operations/snapshot_read"
                ))
                .header("cookie", format!("__Host-api_manger_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body =
        serde_json::from_slice(&to_bytes(response.into_body(), 16_384).await.unwrap()).unwrap();
    (status, body)
}

pub(super) async fn snapshot_contract(pool: &PgPool, token: &str) {
    let sources = [
        "snapshot_a",
        "snapshot_b",
        "snapshot_empty",
        "snapshot_missing",
    ];
    let actor: i64 = sqlx::query_scalar("SELECT id FROM access_users WHERE login='fetch_admin'")
        .fetch_one(pool)
        .await
        .unwrap();
    for source in &sources[..3] {
        sqlx::query("INSERT INTO discovery_fetch_operations(source_id,operation_id,config_version,actor_id,state,version) VALUES($1,'snapshot_read',repeat('a',64),$2,'unknown',2)")
            .bind(source).bind(actor).execute(pool).await.unwrap();
    }
    // 相同操作号、不同来源：B 已失败且有证明，empty 已失败但无证明。
    sqlx::query("UPDATE discovery_fetch_operations SET state='failed',failure_code='network',version=3,finished_at=clock_timestamp() WHERE source_id IN ('snapshot_b','snapshot_empty') AND operation_id='snapshot_read'")
        .execute(pool).await.unwrap();
    for source in ["snapshot_b", "snapshot_missing"] {
        sqlx::query("INSERT INTO discovery_operations(source_id,operation_id,request_hash,status,receipt) VALUES($1,'snapshot_read','synthetic','failed',$2)")
            .bind(source).bind(receipt(source, "failed")).execute(pool).await.unwrap();
    }

    // 保留隔离 schema 的原连接参数；新池只读且有限时，不产生额外锁等待夹具。
    let read_pool = PgPoolOptions::new()
        .max_connections(2)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET default_transaction_read_only=on")
                    .execute(&mut *conn)
                    .await?;
                sqlx::query("SET statement_timeout='2s'")
                    .execute(&mut *conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let discovery = Discovery::new(read_pool.clone());
    // HTTP 鉴权沿用会话行锁，不能放入只读事务；正式业务读取另由只读池验证。
    let app = api_server::router_with_sources(
        pool.clone(),
        api_server::auth::AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap(),
        sources
            .iter()
            .map(|id| {
                let mut config = super::source(false, "synthetic-read-contract");
                config.id = (*id).into();
                config
            })
            .collect(),
    );
    let before = fingerprint(pool).await;
    let pending = discovery
        .fetch_operation("snapshot_a", "snapshot_read")
        .await
        .unwrap();
    assert_eq!(pending.state, FetchState::Unknown);
    assert_eq!(pending.version, 2);
    assert!(pending.receipt.is_none());
    assert!(pending.finished_at.is_none());
    let failed = discovery
        .fetch_operation("snapshot_b", "snapshot_read")
        .await
        .unwrap();
    assert_eq!(failed.state, FetchState::Failed);
    assert_eq!(failed.failure_code.as_deref(), Some("network"));
    assert_eq!(failed.receipt.as_ref().unwrap().source_id, "snapshot_b");
    assert_eq!(
        failed.receipt.as_ref().unwrap().status,
        api_manger_discovery::Status::Failed
    );
    let empty = discovery
        .fetch_operation("snapshot_empty", "snapshot_read")
        .await
        .unwrap();
    assert_eq!(empty.state, FetchState::Failed);
    assert!(empty.receipt.is_none());
    assert_eq!(
        discovery
            .fetch_operation("snapshot_missing", "snapshot_read")
            .await
            .unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        discovery
            .fetch_operation("snapshot_a", "absent")
            .await
            .unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        get(&app, token, "snapshot_missing").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&app, token, "not_configured").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(fingerprint(pool).await, before);

    // 明确同步点：写事务的两项写入已完成但尚未提交，普通读必须立刻看到旧的一对。
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("UPDATE discovery_fetch_operations SET state='succeeded',failure_code=NULL,version=3,finished_at=clock_timestamp() WHERE source_id='snapshot_a' AND operation_id='snapshot_read'")
        .execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO discovery_operations(source_id,operation_id,request_hash,status,receipt) VALUES('snapshot_a','snapshot_read','synthetic','success',$1)")
        .bind(receipt("snapshot_a", "success")).execute(&mut *tx).await.unwrap();
    assert_eq!(
        serde_json::to_value(
            discovery
                .fetch_operation("snapshot_a", "snapshot_read")
                .await
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(&pending).unwrap()
    );
    let (status, old) = get(&app, token, "snapshot_a").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(old, serde_json::to_value(&pending).unwrap());
    assert_eq!(fingerprint(pool).await, before);
    tx.commit().await.unwrap();

    let committed = fingerprint(pool).await;
    let (status, new) = get(&app, token, "snapshot_a").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(new["state"], "succeeded");
    assert_eq!(new["version"], 3);
    assert_eq!(new["started_at"], old["started_at"]);
    assert!(new["finished_at"].is_string());
    assert_eq!(new["receipt"]["source_id"], "snapshot_a");
    assert_eq!(new["receipt"]["operation_id"], "snapshot_read");
    assert_eq!(new["receipt"]["status"], "success");
    assert_eq!(
        serde_json::to_value(
            discovery
                .fetch_operation("snapshot_a", "snapshot_read")
                .await
                .unwrap()
        )
        .unwrap(),
        new
    );
    assert_eq!(
        get(&app, token, "snapshot_b").await.1,
        serde_json::to_value(&failed).unwrap()
    );
    assert_eq!(fingerprint(pool).await, committed);

    // 存量异常仅置于合成库：固定拒绝且不回显，也不自动修复原行。
    for malformed in [
        json!({"diagnostic": "synthetic-private-marker"}),
        receipt("another_source", "failed"),
    ] {
        sqlx::query("UPDATE discovery_operations SET receipt=$1 WHERE source_id='snapshot_b' AND operation_id='snapshot_read'")
            .bind(malformed).execute(pool).await.unwrap();
        let before = fingerprint(pool).await;
        assert_eq!(
            discovery
                .fetch_operation("snapshot_b", "snapshot_read")
                .await
                .unwrap_err(),
            Error::Unavailable
        );
        let (status, error) = get(&app, token, "snapshot_b").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            error,
            json!({"error": {"code": "unavailable", "message": "目录暂不可用"}})
        );
        assert_eq!(fingerprint(pool).await, before);
    }
    drop(app);
    read_pool.close().await;
}
