#![cfg(feature = "postgres-integration")]
//! 仅正常 Backend push CI 的隔离 PostgreSQL；无外网、浏览器或本机数据库。
use api_manger_access::{
    Access, Error, Permission, Secret,
    authorization::RequestIdentity,
    credentials::{Credentials, KeyRing, Purpose, Reason, Reference, Scope, Validator, Verdict},
    postgres::PostgresStore,
};
use api_manger_runtime::DatabaseConfig;
use api_server::{auth::AuthConfig, credential_commands::TrustedValidators};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;
use tower::ServiceExt;

const SETUP: &str = "/api/v1/access/setup/commands";
const CREDS: &str = "/api/v1/access/credentials";
const PASSWORD: &str = "synthetic-setup-passphrase";
const CANDIDATE: &str = "synthetic-one-time-candidate";
fn keys() -> KeyRing {
    KeyRing::from_test_config(Secret::new(format!("1;1:{}", "04".repeat(32)))).unwrap()
}
fn config() -> AuthConfig {
    AuthConfig::parse(
        "https://localhost",
        false,
        "127.0.0.1:8080".parse().unwrap(),
    )
    .unwrap()
}
async fn call(
    app: &Router,
    token: &str,
    method: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("origin", "https://localhost")
                .header("content-type", "application/json")
                .header("cookie", format!("__Host-api_manger_session={token}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let bytes = to_bytes(response.into_body(), 100_000).await.unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(!text.contains(CANDIDATE));
    assert!(!text.contains(PASSWORD));
    (status, serde_json::from_slice(&bytes).unwrap())
}
async fn command(app: &Router, token: &str, body: Value) -> Value {
    let (status, value) = call(app, token, "POST", SETUP, body).await;
    assert_eq!(status, StatusCode::OK, "固定结果码：{}", value["status"]);
    value
}
async fn version(pool: &PgPool, user: i64) -> i64 {
    sqlx::query_scalar("SELECT management_version FROM access_users WHERE id=$1")
        .bind(user)
        .fetch_one(pool)
        .await
        .unwrap()
}
async fn grant(
    app: &Router,
    token: &str,
    pool: &PgPool,
    user: i64,
    instance: i64,
    permission: &str,
    granted: bool,
) {
    command(app,token,json!({"command":"instance_grant","user_id":user,"instance_id":instance,"permission":permission,"granted":granted,"expected_version":version(pool,user).await})).await;
}
async fn purpose_grant(
    app: &Router,
    token: &str,
    pool: &PgPool,
    user: i64,
    scope: Scope,
    purpose: Purpose,
    granted: bool,
) {
    command(app,token,json!({"command":"credential_grant","user_id":user,"instance_id":scope.instance_id,"target_id":scope.upstream_target_id,"purpose":purpose,"granted":granted,"expected_version":version(pool,user).await})).await;
}
#[derive(Clone)]
struct Synthetic {
    scope: Scope,
    purpose: Purpose,
    started: Arc<Notify>,
    resume: Arc<Notify>,
}
impl Validator for Synthetic {
    async fn validate(&self, scope: Scope, purpose: Purpose, candidate: &Secret) -> Verdict {
        if scope != self.scope || purpose != self.purpose {
            return Verdict::Rejected;
        }
        if candidate.as_str() == "synthetic-wait-candidate" {
            self.started.notify_one();
            self.resume.notified().await;
            return Verdict::Approved;
        }
        if candidate.as_str() == CANDIDATE {
            Verdict::Approved
        } else {
            Verdict::Rejected
        }
    }
}

#[tokio::test]
async fn empty_installation_has_explicit_versioned_human_and_credential_commands() {
    let root = DatabaseConfig::from_env()
        .expect("必须使用 CI 专用数据库")
        .pool();
    let schema = format!(
        "setup_{}",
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
        .max_connections(8)
        .connect_with(options)
        .await
        .unwrap();
    sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
    tokio::time::timeout(Duration::from_secs(45), exercise(&pool))
        .await
        .expect("隔离设置回归必须在 45 秒内完成");
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&root)
        .await
        .unwrap();
    root.close().await;
}

async fn exercise(pool: &PgPool) {
    let store = PostgresStore::new(pool.clone());
    let access = Access::new(store.clone());
    let admin = access
        .initialize("setup_admin", Secret::new(PASSWORD.into()))
        .await
        .unwrap();
    let admin_token = access
        .login("setup_admin", Secret::new(PASSWORD.into()))
        .await
        .unwrap();
    let token = admin_token.as_str();
    let app = api_server::router(pool.clone());
    let a = command(
        &app,
        token,
        json!({"command":"create_instance","display_name":"合成同名实例","expected_version":0}),
    )
    .await;
    let b = command(
        &app,
        token,
        json!({"command":"create_instance","display_name":"合成同名实例","expected_version":0}),
    )
    .await;
    let instance = a["object_id"].as_i64().unwrap();
    let other = b["object_id"].as_i64().unwrap();
    assert_ne!(a["stable_key"], b["stable_key"]);
    assert!(matches!(
        access
            .authorize(token, instance, Permission::Configure)
            .await,
        Err(Error::Forbidden)
    ));
    assert_eq!(call(&app,token,"POST",SETUP,json!({"command":"create_instance","display_name":"合成","stable_key":"replace","expected_version":0})).await.0,StatusCode::BAD_REQUEST);
    // 最后一位可登录安装管理员不能被禁用或降权。
    for (role, enabled) in [("reader", true), ("administrator", false)] {
        let result=call(&app,token,"POST",SETUP,json!({"command":"update_user","user_id":admin,"role":role,"enabled":enabled,"expected_version":1})).await;
        assert_eq!(result.1["status"], "last_administrator");
    }
    let mut people = Vec::new();
    for (login, role) in [
        ("setup_reader", "reader"),
        ("setup_config", "configurator"),
        ("setup_approver", "approver"),
    ] {
        let created=command(&app,token,json!({"command":"create_user","login":login,"role":role,"password":PASSWORD,"expected_version":0})).await;
        let id = created["object_id"].as_i64().unwrap();
        let session = access
            .login(login, Secret::new(PASSWORD.into()))
            .await
            .unwrap();
        // 给三种权限也不能越过角色职责。
        for permission in ["read", "configure", "approve_bind"] {
            grant(&app, token, pool, id, instance, permission, true).await;
        }
        people.push((id, session));
    }
    for (index, (_, session)) in people.iter().enumerate() {
        assert!(
            access
                .authorize(session.as_str(), instance, Permission::Read)
                .await
                .is_ok()
        );
        assert_eq!(
            access
                .authorize(session.as_str(), instance, Permission::Configure)
                .await
                .is_ok(),
            index == 1
        );
        assert_eq!(
            access
                .authorize(session.as_str(), instance, Permission::ApproveBind)
                .await
                .is_ok(),
            index == 2
        );
        assert!(matches!(
            access
                .authorize(session.as_str(), other, Permission::Read)
                .await,
            Err(Error::Forbidden)
        ));
        assert_eq!(
            call(
                &app,
                session.as_str(),
                "GET",
                "/api/v1/access/setup",
                Value::Null
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    let reader = people[0].1.as_str();
    let identity = RequestIdentity::from_cookie(reader).unwrap();
    let mut tx = pool.begin().await.unwrap();
    assert!(
        identity
            .target(&mut tx, a["stable_key"].as_str().unwrap(), Permission::Read)
            .await
            .is_ok()
    );
    assert!(matches!(
        identity
            .target(&mut tx, b["stable_key"].as_str().unwrap(), Permission::Read)
            .await,
        Err(Error::Forbidden)
    ));
    tx.rollback().await.unwrap();
    grant(&app, token, pool, people[0].0, instance, "read", false).await;
    assert!(matches!(
        access.authorize(reader, instance, Permission::Read).await,
        Err(Error::Forbidden)
    ));
    let stale=call(&app,token,"POST",SETUP,json!({"command":"instance_grant","user_id":people[0].0,"instance_id":instance,"permission":"read","granted":true,"expected_version":1})).await;
    assert_eq!(stale.1["status"], "stale_version");
    let target = command(
        &app,
        token,
        json!({"command":"create_target","instance_id":instance,"expected_version":1}),
    )
    .await;
    let target_id = target["target_id"].as_i64().unwrap();
    let scope = Scope {
        instance_id: instance,
        upstream_target_id: Some(target_id),
    };
    let downstream = Scope {
        instance_id: instance,
        upstream_target_id: None,
    };
    let config_user = people[1].0;
    let config_token = people[1].1.as_str();
    let started = Arc::new(Notify::new());
    let resume = Arc::new(Notify::new());
    let mut validators = TrustedValidators::default();
    for (purpose, scope) in [
        (Purpose::UpstreamAdmin, scope),
        (Purpose::ModelTest, scope),
        (Purpose::DownstreamAdmin, downstream),
    ] {
        purpose_grant(&app, token, pool, config_user, scope, purpose, true).await;
        validators
            .register(
                purpose,
                Synthetic {
                    scope,
                    purpose,
                    started: started.clone(),
                    resume: resume.clone(),
                },
            )
            .unwrap();
    }
    let wired =
        api_server::router_with_trusted_credentials(pool.clone(), config(), keys(), validators)
            .unwrap();
    let closed=call(&app,config_token,"POST",CREDS,json!({"command":"create","scope":scope,"purpose":"model_test","expected_version":0,"candidate":CANDIDATE})).await;
    assert_eq!(closed.1["status"], "unproven");
    let metadata = call(
        &app,
        config_token,
        "GET",
        &format!("{CREDS}?instance_id={instance}&target_id={target_id}&purpose=model_test"),
        Value::Null,
    )
    .await;
    assert_eq!(metadata.1["write_status"], "validator_unconfigured");
    let mut references = Vec::new();
    for (purpose, scope) in [
        (Purpose::UpstreamAdmin, scope),
        (Purpose::ModelTest, scope),
        (Purpose::DownstreamAdmin, downstream),
    ] {
        let result=call(&wired,config_token,"POST",CREDS,json!({"command":"create","scope":scope,"purpose":purpose,"expected_version":0,"candidate":CANDIDATE})).await;
        assert_eq!(result.0, StatusCode::OK);
        references
            .push(serde_json::from_value::<Reference>(result.1["reference"].clone()).unwrap());
    }
    let service = Credentials::new(
        store.clone(),
        keys(),
        Synthetic {
            scope,
            purpose: Purpose::ModelTest,
            started: started.clone(),
            resume: resume.clone(),
        },
        Duration::from_secs(10),
    )
    .unwrap();
    for reference in &references {
        assert!(
            service
                .read_for_command(config_token, *reference, reference.scope, reference.purpose)
                .await
                .is_ok()
        );
        for purpose in [
            Purpose::UpstreamAdmin,
            Purpose::ModelTest,
            Purpose::DownstreamAdmin,
        ] {
            if purpose != reference.purpose {
                assert!(matches!(
                    service
                        .read_for_command(config_token, *reference, reference.scope, purpose)
                        .await,
                    Err(Reason::Forbidden)
                ));
            }
        }
    }
    let mut reference = references[1];
    let rejected=call(&wired,config_token,"POST",CREDS,json!({"command":"rotate","reference":reference,"expected_version":reference.version,"candidate":"synthetic-rejected-candidate"})).await;
    assert_eq!(rejected.1["status"], "rejected");
    assert!(
        service
            .read_for_command(config_token, reference, scope, Purpose::ModelTest)
            .await
            .is_ok()
    );
    let rotated=call(&wired,config_token,"POST",CREDS,json!({"command":"rotate","reference":reference,"expected_version":reference.version,"candidate":CANDIDATE})).await;
    assert_eq!(rotated.0, StatusCode::OK);
    let previous = reference;
    reference = serde_json::from_value(rotated.1["reference"].clone()).unwrap();
    assert_eq!(reference.version, previous.version + 1);
    assert!(matches!(
        service
            .read_for_command(config_token, previous, scope, Purpose::ModelTest)
            .await,
        Err(Reason::StaleVersion)
    ));
    assert!(
        service
            .read_for_command(config_token, reference, scope, Purpose::ModelTest)
            .await
            .is_ok()
    );
    assert_eq!(call(&wired,config_token,"POST",CREDS,json!({"command":"create","scope":{"instance_id":other,"upstream_target_id":null},"purpose":"downstream_admin","expected_version":0,"candidate":CANDIDATE})).await.0,StatusCode::FORBIDDEN);
    // 网络验证已经开始后提交撤权，并重授；旧候选不得利用新授权复活。
    let waiting = call(
        &wired,
        config_token,
        "POST",
        CREDS,
        json!({"command":"rotate","reference":reference,"expected_version":reference.version,"candidate":"synthetic-wait-candidate"}),
    );
    let revoke = async {
        started.notified().await;
        purpose_grant(
            &app,
            token,
            pool,
            config_user,
            scope,
            Purpose::ModelTest,
            false,
        )
        .await;
        purpose_grant(
            &app,
            token,
            pool,
            config_user,
            scope,
            Purpose::ModelTest,
            true,
        )
        .await;
        resume.notify_one();
    };
    let (result, ()) = tokio::join!(waiting, revoke);
    assert_eq!(result.1["status"], "forbidden");
    assert!(
        service
            .read_for_command(config_token, reference, scope, Purpose::ModelTest)
            .await
            .is_ok()
    );
    // 撤销凭据只使引用失效；不同用途仍能用于其授权命令。
    let revoked = call(
        &wired,
        config_token,
        "POST",
        CREDS,
        json!({"command":"revoke","reference":references[0],"expected_version":1}),
    )
    .await;
    assert_eq!(revoked.0, StatusCode::OK);
    assert!(matches!(
        service
            .read_for_command(config_token, references[0], scope, Purpose::UpstreamAdmin)
            .await,
        Err(Reason::StaleVersion)
    ));
    assert!(
        service
            .read_for_command(
                config_token,
                references[2],
                downstream,
                Purpose::DownstreamAdmin
            )
            .await
            .is_ok()
    );
    // 降权使旧会话版本失效，在途凭据不得写入。
    let waiting = call(
        &wired,
        config_token,
        "POST",
        CREDS,
        json!({"command":"rotate","reference":reference,"expected_version":reference.version,"candidate":"synthetic-wait-candidate"}),
    );
    let downgrade = async {
        started.notified().await;
        command(&app,token,json!({"command":"update_user","user_id":config_user,"role":"reader","enabled":true,"expected_version":version(pool,config_user).await})).await;
        resume.notify_one();
    };
    let (result, ()) = tokio::join!(waiting, downgrade);
    assert_eq!(result.1["status"], "unauthenticated");
    assert!(matches!(
        access.current(config_token).await,
        Err(Error::Unauthenticated)
    ));
    let stored: i64 = sqlx::query_scalar("SELECT version FROM access_credentials WHERE id=$1")
        .bind(reference.id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(stored, reference.version);
    // 禁用、过期与密码重置均不影响其他人的会话；不允许管理 Agent 身份。
    command(&app,token,json!({"command":"update_user","user_id":people[2].0,"role":"approver","enabled":false,"expected_version":version(pool,people[2].0).await})).await;
    assert!(matches!(
        access.current(people[2].1.as_str()).await,
        Err(Error::Unauthenticated)
    ));
    let agent:i64=sqlx::query_scalar("INSERT INTO access_users(login,password_hash,role) SELECT 'synthetic_agent',password_hash,'agent' FROM access_users WHERE id=$1 RETURNING id").bind(admin).fetch_one(pool).await.unwrap();
    assert_eq!(call(&app,token,"POST",SETUP,json!({"command":"reset_password","user_id":agent,"password":PASSWORD,"expected_version":1})).await.0,StatusCode::FORBIDDEN);
    command(&app,token,json!({"command":"reset_password","user_id":people[0].0,"password":PASSWORD,"expected_version":version(pool,people[0].0).await})).await;
    assert!(matches!(
        access.current(reader).await,
        Err(Error::Unauthenticated)
    ));
    assert!(access.current(token).await.is_ok());
    let audit: Value =
        sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(a)) FROM access_setup_audit a")
            .fetch_one(pool)
            .await
            .unwrap();
    assert!(!audit.to_string().contains(CANDIDATE));
    assert!(!audit.to_string().contains(PASSWORD));
    for entry in audit.as_array().unwrap() {
        assert!(entry["object_id"].as_i64().unwrap() > 0);
        assert!(
            entry["committed_version"].as_i64().unwrap()
                > entry["expected_version"].as_i64().unwrap()
        );
    }
    let operations: Value =
        sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(a)) FROM access_credential_operations a")
            .fetch_one(pool)
            .await
            .unwrap();
    assert!(!operations.to_string().contains(CANDIDATE));
    assert!(!operations.to_string().contains("synthetic-wait-candidate"));
    assert_eq!(
        operations
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["result"] == "succeeded")
            .count(),
        4
    );
    sqlx::query("UPDATE access_sessions SET last_seen_at=clock_timestamp()-interval '31 minutes' WHERE actor_id=$1").bind(admin).execute(pool).await.unwrap();
    assert_eq!(
        call(
            &app,
            token,
            "POST",
            SETUP,
            json!({"command":"create_instance","display_name":"合成过期","expected_version":0})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
}
