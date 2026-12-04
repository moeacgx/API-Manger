//! 只由隔离工作流编译；没有 HTTP 入口，密码仅从本次作业环境读取。
use api_manger_access::{Access, Secret, postgres::PostgresStore};
use api_manger_catalog::{Catalog, Classification, CreateSite, CreateTag, domain::QuoteInput};
use api_manger_intake::{Intake, postgres::UpdateRule};
mod credential_fixture;
#[path = "credential_fixture/seed.rs"]
mod credential_modes;
#[cfg(feature = "isolated-loss-fixture")]
mod m2_finance_fixture {
    //! 严格隔离模式使用非默认合成能力，不安装原生 verifier。
    use crate::credential_fixture::{self, Gate};
    use api_manger_access::{
        Access, Permission, Role, Secret, authorization::RequestIdentity, postgres::PostgresStore,
    };
    use api_manger_finance::{
        Side,
        closure::isolated_loss::{
            Capability, LEDGER, SOURCE, TARGET, expected_material, registration, registration_value,
        },
    };
    use serde_json::Value;
    use sqlx::PgPool;
    use std::{ffi::OsString, time::Duration};
    const MODE: &str = "finance-loss-seed";
    const FAILURE: &str = "隔离合成财务种子操作失败";
    const REPLAY: &str = "隔离合成财务种子为一次性操作，已有登记或账本，拒绝重放";
    type Result<T> = std::result::Result<T, &'static str>;

    fn invocation(args: &[OsString]) -> Result<()> {
        if args.len() == 1 && args[0] == MODE {
            Ok(())
        } else {
            Err(FAILURE)
        }
    }

    const BUDGET_ENV: &str = "M2_FINANCE_LOSS_SEED_BUDGET_MS";
    const CLEANUP_STAGE: Duration = Duration::from_secs(5);
    const CLEANUP_RESERVE: Duration = Duration::from_secs(10);

    #[derive(Clone, Copy)]
    struct Budget {
        work_deadline: tokio::time::Instant,
    }
    impl Budget {
        fn parse(start: tokio::time::Instant, raw: Option<&str>) -> Result<Self> {
            let raw = raw.ok_or(FAILURE)?;
            // 仅规范 ASCII 十进制；范围内都是五位，不接受符号、前导零或空白。
            if raw.len() != 5 || !raw.bytes().all(|b| b.is_ascii_digit()) {
                return Err(FAILURE);
            }
            let millis: u64 = raw.parse().map_err(|_| FAILURE)?;
            if !(20_000..=33_000).contains(&millis) {
                return Err(FAILURE);
            }
            Ok(Self {
                work_deadline: start + Duration::from_millis(millis) - CLEANUP_RESERVE,
            })
        }

        fn stage_deadline(self, now: tokio::time::Instant, cap: Duration) -> tokio::time::Instant {
            self.work_deadline.min(now + cap)
        }

        async fn work<T>(
            self,
            cap: Duration,
            future: impl std::future::Future<Output = Result<T>>,
        ) -> Result<T> {
            let now = tokio::time::Instant::now();
            // timeout 允许先轮询立即就绪的 future；过期后必须先拒绝，不能再开始操作。
            if now >= self.work_deadline {
                return Err(FAILURE);
            }
            tokio::time::timeout_at(self.stage_deadline(now, cap), future)
                .await
                .map_err(|_| FAILURE)
                .and_then(std::convert::identity)
        }
    }

    pub async fn run(args: Vec<OsString>) -> Result<()> {
        let start = tokio::time::Instant::now();
        invocation(&args)?;
        let raw = std::env::var(BUDGET_ENV).map_err(|_| FAILURE)?;
        let budget = Budget::parse(start, Some(&raw))?;
        run_checked(budget).await
    }

    async fn run_checked(budget: Budget) -> Result<()> {
        // 仅通过参数与预算校验后才读取原门禁、密码并创建独占池，预算不授予任何能力。
        let _gate = Gate::from_env().map_err(|_| FAILURE)?;
        let secret = Secret::new(std::env::var("M2_FIXTURE_PASSWORD").map_err(|_| FAILURE)?);
        let capability = Capability::from_env().map_err(|_| FAILURE)?;
        let mut operations = FixtureOperations {
            access: Access::new(PostgresStore::new(capability.pool().clone())),
            capability: &capability,
            secret: Some(secret),
        };
        let result = execute(budget, &mut operations).await;
        if result == Err(REPLAY) {
            eprintln!("{REPLAY}");
        }
        result?;
        println!("隔离合成失败重试与缓存亏损样本已封窗（非真实供应方证据）");
        Ok(())
    }

    // 私有端口仅用于把生产操作和无数据库顺序测试放在同一生命周期中，不提供外部安装入口。
    trait Operations {
        type Session;
        async fn validate(&mut self) -> Result<()>;
        async fn login(&mut self) -> Result<Self::Session>;
        async fn seed(&mut self, session: &Self::Session) -> Result<()>;
        async fn logout(&mut self, session: &Self::Session) -> Result<()>;
        async fn close(&mut self) -> Result<()>;
    }

    async fn cleanup(future: impl std::future::Future<Output = Result<()>>) -> Result<()> {
        // 不沿用工作截止；注销和关池各自拥有完整五秒。Tokio 超时不是 OS 硬限。
        tokio::time::timeout(CLEANUP_STAGE, future)
            .await
            .map_err(|_| FAILURE)
            .and_then(std::convert::identity)
    }

    async fn finish_session<O: Operations>(
        budget: Budget,
        operations: &mut O,
        session: &O::Session,
    ) -> Result<()> {
        let work = budget
            .work(Duration::from_secs(20), operations.seed(session))
            .await;
        let logout = cleanup(operations.logout(session)).await;
        work.and(logout)
    }

    async fn execute<O: Operations>(budget: Budget, operations: &mut O) -> Result<()> {
        let result = async {
            budget
                .work(Duration::from_secs(3), operations.validate())
                .await?;
            let session = budget
                .work(Duration::from_secs(5), operations.login())
                .await?;
            finish_session(budget, operations, &session).await
        }
        .await;
        // 无论验证、登录、种子或注销结果如何，池都进入独立关闭阶段。
        let closed = cleanup(operations.close()).await;
        result.and(closed)
    }

    struct FixtureOperations<'a> {
        capability: &'a Capability,
        access: Access<PostgresStore>,
        secret: Option<Secret>,
    }
    impl Operations for FixtureOperations<'_> {
        type Session = api_manger_access::SessionToken;
        async fn validate(&mut self) -> Result<()> {
            self.capability
                .validate_database()
                .await
                .map_err(|_| FAILURE)
        }
        async fn login(&mut self) -> Result<Self::Session> {
            self.access
                .login("m2_admin", self.secret.take().ok_or(FAILURE)?)
                .await
                .map_err(|_| FAILURE)
        }
        async fn seed(&mut self, session: &Self::Session) -> Result<()> {
            let identity = RequestIdentity::from_cookie(session.as_str()).map_err(|_| FAILURE)?;
            seed(self.capability, &identity).await
        }
        async fn logout(&mut self, session: &Self::Session) -> Result<()> {
            self.access
                .logout(session.as_str())
                .await
                .map_err(|_| FAILURE)
        }
        async fn close(&mut self) -> Result<()> {
            api_manger_runtime::close_pool(self.capability.pool())
                .await
                .map_err(|_| FAILURE)
        }
    }

    async fn seed(capability: &Capability, identity: &RequestIdentity) -> Result<()> {
        let pool = capability.pool();
        register(pool, identity).await?;
        capability.ingest(identity).await.map_err(|_| FAILURE)?;
        // 能力内部仍使用 prepare 与 ClosureWriter::seal 的同一事务授权和时效链。
        capability.seal(identity).await.map_err(|_| FAILURE)
    }
    async fn authorize(
        conn: &mut sqlx::PgConnection,
        identity: &RequestIdentity,
        instance: i64,
    ) -> Result<()> {
        let actor = identity.lock(conn).await.map_err(|_| FAILURE)?;
        if actor.login != "m2_admin" || actor.role != Role::Administrator {
            return Err(FAILURE);
        }
        identity
            .instance(conn, instance, Permission::Read)
            .await
            .map_err(|_| FAILURE)?;
        identity
            .instance(conn, instance, Permission::Configure)
            .await
            .map_err(|_| FAILURE)
    }

    async fn register(pool: &PgPool, identity: &RequestIdentity) -> Result<(i64, Value)> {
        let mut tx = credential_fixture::transaction(pool, false)
            .await
            .map_err(|_| FAILURE)?;
        let instance = identity
            .target(&mut tx, "m2-fixture", Permission::Read)
            .await
            .map_err(|_| FAILURE)?;
        authorize(&mut tx, identity, instance).await?;
        let same: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM access_instances WHERE id=$1 AND display_name='隔离模拟实例' AND enabled)")
        .bind(instance).fetch_one(&mut *tx).await.map_err(|_| FAILURE)?;
        if !same {
            return Err(FAILURE);
        }
        // 固定选择器充当一次性占位；先检查所有专属来源/实例残留，不恢复或覆盖任何旧状态。
        let present: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM access_instance_targets WHERE stable_key=$1) OR EXISTS(SELECT 1 FROM finance_read_targets WHERE target_key=$1 OR ledger_instance_id=$2) OR EXISTS(SELECT 1 FROM finance_read_sources WHERE source_namespace=$3) OR EXISTS(SELECT 1 FROM finance_ledger_source_fences WHERE instance_id=$2 OR source_namespace=$3) OR EXISTS(SELECT 1 FROM finance_ledger_batches WHERE instance_id=$2 OR source_namespace=$3) OR EXISTS(SELECT 1 FROM finance_ledger_events WHERE instance_id=$2 OR source_namespace=$3)")
        .bind(TARGET).bind(LEDGER).bind(SOURCE).fetch_one(&mut *tx).await.map_err(|_| FAILURE)?;
        if present {
            return Err(REPLAY);
        }
        sqlx::query("INSERT INTO access_instance_targets(stable_key,instance_id) VALUES($1,$2)")
            .bind(TARGET)
            .bind(instance)
            .execute(&mut *tx)
            .await
            .map_err(|_| FAILURE)?;
        let contract = registration_value(instance);
        // 使用同一构造函数绑定完整登记；数据库只补充创建时间，不用默认样本门槛。
        let registered: Value = sqlx::query_scalar("INSERT INTO finance_read_targets AS t (target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules,exchange_rates,low_margin,cache_deviation,minimum_samples) SELECT x.target_key,x.instance_id,x.ledger_instance_id,x.channel_id,x.group_id,x.requested_model,x.upstream_model,x.purpose,x.binding_generation,x.billing_unit,x.currency,x.period_start,x.period_end,x.registration_revision,x.provenance,x.max_age_seconds,x.billing_rules,x.exchange_rates,x.low_margin,x.cache_deviation,x.minimum_samples FROM jsonb_populate_record(NULL::finance_read_targets,$1) x RETURNING (to_jsonb(t)-'low_margin'-'cache_deviation') || jsonb_build_object('low_margin',t.low_margin::text,'cache_deviation',t.cache_deviation::text)")
        .bind(contract).fetch_one(&mut *tx).await.map_err(|_| FAILURE)?;
        for namespace in registration().namespaces {
            let side = match namespace.side {
                Side::Downstream => "downstream",
                Side::Upstream => "upstream",
            };
            sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES($1,$2,$3)")
            .bind(TARGET).bind(namespace.source).bind(side).execute(&mut *tx).await.map_err(|_| FAILURE)?;
        }
        expected_material(instance, registered.clone())?;
        tx.commit().await.map_err(|_| FAILURE)?;
        Ok((instance, registered))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn budget_requires_canonical_ascii_and_reserves_ten_seconds() {
            let start = tokio::time::Instant::now();
            for millis in 20_000..=33_000 {
                let raw = millis.to_string();
                let budget = Budget::parse(start, Some(&raw)).expect("合法范围");
                assert_eq!(
                    budget.work_deadline + CLEANUP_RESERVE,
                    start + Duration::from_millis(millis)
                );
            }
            for raw in [
                None,
                Some(""),
                Some("19999"),
                Some("33001"),
                Some("020000"),
                Some("+20000"),
                Some("-20000"),
                Some("20000 "),
                Some(" 20000"),
                Some("20000\n"),
                Some("20000\t"),
                Some("20_000"),
                Some("2e4"),
                Some("20000.0"),
                Some("２００００"),
                Some("٢٠٠٠٠"),
                Some("2000\0"),
                Some("99999999999999999999"),
            ] {
                assert!(Budget::parse(start, raw).is_err());
            }
        }

        #[test]
        fn stages_share_work_deadline_without_consuming_cleanup_reserve() {
            let start = tokio::time::Instant::now();
            let budget = Budget::parse(start, Some("20000")).unwrap();
            assert_eq!(
                budget.stage_deadline(start, Duration::from_secs(3)),
                start + Duration::from_secs(3)
            );
            assert_eq!(
                budget.stage_deadline(start + Duration::from_secs(3), Duration::from_secs(5)),
                start + Duration::from_secs(8)
            );
            assert_eq!(
                budget.stage_deadline(start + Duration::from_secs(8), Duration::from_secs(20)),
                start + Duration::from_secs(10)
            );
            let maximum = Budget::parse(start, Some("33000")).unwrap();
            assert_eq!(
                maximum.stage_deadline(start, Duration::from_secs(20)),
                start + Duration::from_secs(20)
            );
            assert_eq!(
                maximum.stage_deadline(start + Duration::from_secs(8), Duration::from_secs(20)),
                start + Duration::from_secs(23)
            );
            assert_eq!(CLEANUP_STAGE + CLEANUP_STAGE, CLEANUP_RESERVE);
        }

        #[derive(Default)]
        struct Fake {
            events: Vec<&'static str>,
            fail: Option<&'static str>,
        }
        impl Fake {
            fn step(&mut self, name: &'static str) -> Result<()> {
                self.events.push(name);
                if self.fail == Some(name) {
                    Err(if name == "seed" { REPLAY } else { FAILURE })
                } else {
                    Ok(())
                }
            }
        }
        impl Operations for Fake {
            type Session = ();
            async fn validate(&mut self) -> Result<()> {
                self.step("validate")
            }
            async fn login(&mut self) -> Result<()> {
                self.step("login")
            }
            async fn seed(&mut self, _: &()) -> Result<()> {
                self.step("seed")
            }
            async fn logout(&mut self, _: &()) -> Result<()> {
                self.step("logout")
            }
            async fn close(&mut self) -> Result<()> {
                self.step("close")
            }
        }

        #[tokio::test]
        async fn every_returned_session_is_logged_out_and_pool_always_closes() {
            for fail in [
                None,
                Some("validate"),
                Some("login"),
                Some("seed"),
                Some("logout"),
                Some("close"),
            ] {
                let budget = Budget::parse(tokio::time::Instant::now(), Some("20000")).unwrap();
                let mut fake = Fake {
                    fail,
                    ..Default::default()
                };
                let result = execute(budget, &mut fake).await;
                assert_eq!(result.is_ok(), fail.is_none());
                let expected: &[&str] = match fail {
                    Some("validate") => &["validate", "close"],
                    Some("login") => &["validate", "login", "close"],
                    _ => &["validate", "login", "seed", "logout", "close"],
                };
                assert_eq!(fake.events, expected);
                if fail == Some("seed") {
                    assert_eq!(result, Err(REPLAY));
                }
            }
        }

        #[tokio::test]
        async fn expired_work_never_polls_but_existing_session_still_gets_cleanup() {
            let budget = Budget {
                work_deadline: tokio::time::Instant::now() - Duration::from_secs(1),
            };
            let mut fake = Fake::default();
            assert_eq!(finish_session(budget, &mut fake, &()).await, Err(FAILURE));
            assert_eq!(cleanup(fake.close()).await, Ok(()));
            assert_eq!(fake.events, ["logout", "close"]);
            let mut fake = Fake::default();
            assert_eq!(execute(budget, &mut fake).await, Err(FAILURE));
            assert_eq!(fake.events, ["close"]);
        }

        /// 只允许在已经完成默认 seed 的一次性 GitHub PG 夹具运行；本轮只预编译并列名。
        #[tokio::test]
        #[ignore = "需要固定 GitHub Actions 合成 PG 夹具，本轮禁止执行"]
        async fn isolated_loss_pg_seed_seal_projection_and_native_rejection() {
            use api_manger_finance::closure::{self, ClosureWriter, NativeStatementVerifier};
            use axum::{body::Body, http::Request};
            use futures_util::FutureExt;
            use tower::ServiceExt;
            struct NeverNative;
            impl NativeStatementVerifier for NeverNative {
                fn verifier_id(&self) -> &str {
                    "isolated_test_never_native"
                }
                fn verify(
                    &self,
                    _: &closure::Material,
                    _: &closure::SealProof,
                ) -> std::result::Result<(), closure::Error> {
                    panic!("原生入口必须在 verifier 前拒绝合成登记")
                }
            }
            invocation(&[MODE.into()]).expect("精确模式");
            let budget = Budget::parse(tokio::time::Instant::now(), Some("33000"))
                .expect("同一受检预算合同");
            run_checked(budget)
                .await
                .expect("固定种子应走完整摄取与封窗链");
            let capability = Capability::from_env().expect("严格作业门禁");
            capability
                .validate_database()
                .await
                .expect("实际隔离数据库身份");
            let pool = capability.pool().clone();
            let access = Access::new(PostgresStore::new(pool.clone()));
            let token = access
                .login(
                    "m2_admin",
                    Secret::new(std::env::var("M2_FIXTURE_PASSWORD").expect("作业密码")),
                )
                .await
                .expect("独立测试会话");
            let identity = RequestIdentity::from_cookie(token.as_str()).expect("会话身份");
            let outcome = std::panic::AssertUnwindSafe(async {
                let material = capability
                    .prepare(&identity)
                    .await
                    .expect("实际 SQL 快照必须匹配固定构造");
                assert_eq!(material.records.len(), 6);
                assert_eq!(
                    material
                        .sources
                        .iter()
                        .map(|s| s.record_count)
                        .collect::<Vec<_>>(),
                    vec![4, 2]
                );
                assert!(matches!(
                    closure::prepare(&pool, &identity, TARGET).await,
                    Err(closure::Error::Denied)
                ));
                let value: Value = sqlx::query_scalar(
                    "SELECT proof FROM finance_window_seals WHERE target_key=$1",
                )
                .bind(TARGET)
                .fetch_one(&pool)
                .await
                .expect("持久封窗由正式写入器创建");
                let proof = serde_json::from_value(value).expect("正式声明格式");
                assert_eq!(
                    ClosureWriter::new(pool.clone(), Some(std::sync::Arc::new(NeverNative)))
                        .seal(&identity, TARGET, &proof)
                        .await,
                    Err(closure::Error::Denied)
                );
                let mut tx = pool.begin().await.expect("读事务");
                identity
                    .instance(
                        &mut tx,
                        material.registration["instance_id"].as_i64().expect("实例"),
                        Permission::Read,
                    )
                    .await
                    .expect("当前读授权");
                assert!(
                    !closure::current_seal_on(&mut tx, TARGET)
                        .await
                        .expect("原生不接收合成封窗")
                );
                tx.rollback().await.expect("结束读事务");
                let app =
                    api_server::isolated_finance::router(capability.clone()).expect("隔离读取装配");
                let response = app
                    .oneshot(
                        Request::builder()
                            .uri("/api/v1/finance/targets/m2-reconciled-loss")
                            .header("origin", "http://127.0.0.1:8080")
                            .header(
                                "cookie",
                                format!("api_manger_local_session={}", token.as_str()),
                            )
                            .body(Body::empty())
                            .expect("固定请求"),
                    )
                    .await
                    .expect("本地 Router 调用");
                assert_eq!(response.status(), axum::http::StatusCode::OK);
                let value: Value = serde_json::from_slice(
                    &axum::body::to_bytes(response.into_body(), 100000)
                        .await
                        .expect("有界响应"),
                )
                .expect("响应 JSON");
                assert!(value["scope_complete"] == true && value["state"] == "Complete");
                assert!(
                    value["provenance"] == "synthetic"
                        && value["report"]["provenance"] == "synthetic"
                );
                assert!(
                    value["report"]["multiplier"]["provenance"] == "synthetic"
                        && value["report"]["multiplier"]["real_coverage"].is_null()
                );
                for (field, expected) in
                    [("actual_cost", 4), ("reconciled_cost", 4), ("revenue", 3)]
                {
                    assert_eq!(
                        value["report"][field]["total"]
                            .as_str()
                            .expect("金额")
                            .parse::<rust_decimal::Decimal>()
                            .expect("十进制"),
                        rust_decimal::Decimal::from(expected)
                    );
                }
                assert_eq!(
                    value["report"]["gross_profit"]
                        .as_str()
                        .expect("毛利")
                        .parse::<rust_decimal::Decimal>()
                        .expect("十进制"),
                    rust_decimal::Decimal::NEGATIVE_ONE
                );
                assert_eq!(
                    value["report"]["multiplier"]["value"]
                        .as_str()
                        .expect("倍率")
                        .parse::<rust_decimal::Decimal>()
                        .expect("十进制"),
                    rust_decimal::Decimal::from(4)
                );
            })
            .catch_unwind()
            .await;
            let logout = access.logout(token.as_str()).await;
            let closed = api_manger_runtime::close_pool(&pool).await;
            assert!(logout.is_ok() && closed.is_ok(), "必须正常注销和关闭连接池");
            if let Err(panic) = outcome {
                std::panic::resume_unwind(panic);
            }
        }
        #[test]
        fn exact_mode_and_argument_count() {
            assert!(invocation(&[MODE.into()]).is_ok());
            for args in [
                vec![],
                vec!["seed".into()],
                vec!["finance-loss-seed ".into()],
                vec!["FINANCE-LOSS-SEED".into()],
                vec![MODE.into(), "extra".into()],
            ] {
                assert_eq!(invocation(&args), Err(FAILURE));
            }
        }
    }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    if std::env::args()
        .nth(1)
        .as_deref()
        .is_some_and(|mode| credential_modes::is_mode(mode) || mode.starts_with("finance-"))
    {
        std::panic::set_hook(Box::new(|_| eprintln!("隔离种子操作失败")));
    }
    if run().await.is_err() {
        eprintln!("隔离种子操作失败");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "seed".into());
    if mode.starts_with("finance-") {
        #[cfg(feature = "isolated-loss-fixture")]
        {
            return m2_finance_fixture::run(std::env::args_os().skip(1).collect())
                .await
                .map_err(Into::into);
        }
        #[cfg(not(feature = "isolated-loss-fixture"))]
        {
            return Err("隔离合成财务模式未编译".into());
        }
    }
    if credential_modes::is_mode(&mode) {
        if std::env::args_os().len() != 2 {
            return Err(credential_fixture::FAILURE.into());
        }
        return credential_modes::run(&mode).await.map_err(Into::into);
    }
    if std::env::var("M2_ISOLATED_FIXTURE").as_deref() != Ok("1") {
        return Err("仅隔离作业".into());
    }
    let db = std::env::var("DATABASE_URL")?;
    let parsed = url::Url::parse(&db)?;
    if parsed.path() != "/m2_fixture" || parsed.host_str() != Some("127.0.0.1") {
        return Err("数据库不匹配".into());
    }
    let pool = api_manger_runtime::DatabaseConfig::parse(&db)?.pool();
    if mode == "approval-proof" {
        // 只读计数用于证明回放没有创建第二任务；只输出数量，不输出会话或请求正文。
        let proof: serde_json::Value = sqlx::query_scalar("SELECT jsonb_build_object('tasks',(SELECT count(*) FROM intake_binding_tasks),'versions',(SELECT count(*) FROM intake_approval_versions),'intents',(SELECT count(*) FROM downstream_binding_intents))")
            .fetch_one(&pool).await?;
        println!("{proof}");
    } else if mode == "expire" {
        sqlx::query("UPDATE catalog_sites SET authorization_state='expired',version=version+1 WHERE entry_url='https://m2-fixture.example.test'").execute(&pool).await?;
    } else if mode == "revoke" {
        sqlx::query("UPDATE access_users SET enabled=false WHERE login='m2_admin'")
            .execute(&pool)
            .await?;
    } else if mode == "restore" {
        sqlx::query("UPDATE access_users SET enabled=true,session_version=session_version+1 WHERE login='m2_admin'").execute(&pool).await?;
    } else if mode == "seed" {
        let access = Access::new(PostgresStore::new(pool.clone()));
        let actor = access
            .initialize(
                "m2_admin",
                Secret::new(std::env::var("M2_FIXTURE_PASSWORD")?),
            )
            .await
            .map_err(|_| "初始化失败")?;
        sqlx::query("INSERT INTO access_users(login,password_hash,role) SELECT 'm2_reader',password_hash,'reader' FROM access_users WHERE id=$1").bind(actor).execute(&pool).await?;
        let instance: i64 = sqlx::query_scalar(
            "INSERT INTO access_instances(display_name) VALUES('隔离模拟实例') RETURNING id",
        )
        .fetch_one(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO access_instance_targets(stable_key,instance_id) VALUES('m2-fixture',$1)",
        )
        .bind(instance)
        .execute(&pool)
        .await?;
        sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) SELECT id,$1,p FROM access_users CROSS JOIN unnest(ARRAY['read','configure']) p").bind(instance).execute(&pool).await?;
        // 仅本次隔离实例允许管理员审批；读角色不获得审批或凭据操作能力。
        sqlx::query("INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'approve_bind')")
            .bind(actor).bind(instance).execute(&pool).await?;
        sqlx::query("INSERT INTO downstream_simulation_targets(instance_id,stable_key,group_id,enabled,allow_bind) VALUES($1,'m2-fixture','no-downstream',true,true)")
            .bind(instance).execute(&pool).await?;
        // 只登记合成读取范围，不写账单、观测或调用采集器；空证据必须保持未知。
        let rule = api_manger_finance::BillingRule {
            version: api_manger_finance::Version {
                id: "m2-rule".into(),
                revision: 1,
            },
            model: "simulation/pass".into(),
            purpose: "chat".into(),
            unit: api_manger_finance::Unit::MillionTokens,
            valid: api_manger_finance::Window {
                start: 100,
                end: 200,
            },
            estimated: vec![api_manger_finance::Rate {
                component: api_manger_finance::Component::InputMiss,
                price: api_manger_finance::Money {
                    amount: "1".parse()?,
                    currency: Some("CNY".into()),
                    fx: None,
                },
            }],
            reference: vec![],
        };
        sqlx::query("INSERT INTO finance_read_targets(target_key,instance_id,ledger_instance_id,channel_id,group_id,requested_model,upstream_model,purpose,binding_generation,billing_unit,currency,period_start,period_end,registration_revision,provenance,max_age_seconds,billing_rules) VALUES('m2-fixture',$1,'m2-ledger','m2-channel','no-downstream','simulation/pass','simulation/pass','chat',1,'million_tokens','CNY',100,200,1,'synthetic',3600,$2)")
            .bind(instance).bind(serde_json::to_value(vec![rule])?).execute(&pool).await?;
        for side in ["downstream", "upstream"] {
            sqlx::query("INSERT INTO finance_read_sources(target_key,source_namespace,evidence_side) VALUES('m2-fixture','m2-no-observations',$1)")
                .bind(side).execute(&pool).await?;
        }
        // 两个方向共用同一来源；只登记授权栅栏，不产生账单或观测证据。
        sqlx::query("INSERT INTO finance_ledger_source_fences(source_namespace,instance_id,binding_generation,authorized) VALUES('m2-no-observations','m2-ledger',1,true)")
            .execute(&pool).await?;
        sqlx::query("INSERT INTO traffic_history_targets(target_key,instance_id,ledger_instance_id,channel_id,group_code,requested_model,upstream_model,binding_generation,source_ref,registration_revision,bucket_level,bucket_seconds,max_age_seconds,enabled) VALUES('m2-fixture',$1,'m2-ledger',7,'no-downstream','simulation/pass','simulation/pass',1,'m2-no-observations',1,'5m',300,600,true)")
            .bind(instance).execute(&pool).await?;
        let catalog = Catalog::new(pool.clone());
        let site = catalog
            .create_site(CreateSite {
                name: "隔离验收站".into(),
                entry_url: "https://m2-fixture.example.test".into(),
            })
            .await
            .map_err(|_| "站点失败")?;
        catalog
            .fixture_authorize(&site.id)
            .await
            .map_err(|_| "授权失败")?;
        // 首页只读取当前管理员收藏的合成站点，沿用正式集成夹具的精确归属。
        sqlx::query("INSERT INTO catalog_favorites(actor_id,site_id) VALUES($1,$2)")
            .bind(actor)
            .bind(&site.id)
            .execute(&pool)
            .await?;
        catalog
            .create_tag(CreateTag {
                key: "m2_fixture".into(),
                name: "隔离标签".into(),
                category_key: "codex".into(),
                description: String::new(),
                match_prompt: String::new(),
                exclude_prompt: String::new(),
            })
            .await
            .map_err(|_| "标签失败")?;
        let group = catalog
            .insert_group(&site.id, "same-group", "同一上游分组", "模拟", true)
            .await
            .map_err(|_| "分组失败")?;
        catalog
            .classify(
                &group,
                1,
                Classification {
                    category_key: Some("codex".into()),
                    tag_keys: vec!["m2_fixture".into()],
                },
            )
            .await
            .map_err(|_| "分类失败")?;
        for (key, name, nominal) in [
            ("simulation/pass", "首模型通过", "2"),
            ("simulation/expensive", "超价排除", "4"),
            ("simulation/fail", "尾模型失败", "2"),
        ] {
            let line = catalog
                .insert_line(&group, key, name, true)
                .await
                .map_err(|_| "模型失败")?;
            let quote = QuoteInput {
                nominal_multiplier: Some(nominal.parse()?),
                paid_cny: Some("1".parse()?),
                credited_usd: Some("10".parse()?),
                already_effective: false,
                currency: Some("CNY".into()),
                billing_unit: Some("token_reference".into()),
                checked_at: Some(chrono::Utc::now()),
                valid_until: Some(chrono::Utc::now() + chrono::Duration::hours(1)),
            };
            catalog
                .add_quote(&line, 1, quote)
                .await
                .map_err(|_| "报价失败")?;
        }
        let token = access
            .login(
                "m2_admin",
                Secret::new(std::env::var("M2_FIXTURE_PASSWORD")?),
            )
            .await
            .map_err(|_| "种子会话失败")?;
        let intake = Intake::authorized(
            pool.clone(),
            api_manger_access::authorization::RequestIdentity::from_cookie(token.as_str())
                .map_err(|_| "身份失败")?,
        );
        let spec = serde_json::from_value(
            serde_json::json!({"name":"隔离验收规则","tag_keys":["m2_fixture"],"match_mode":"any","max_multiplier":"0.25","plan":{"key":"m2_ci","version":1,"executor":"deterministic_simulation","rounds":3,"checks":["availability","text_authenticity"]},"target":{"instance_id":"m2-fixture","group_id":"no-downstream"}}),
        )?;
        let mut rule = intake.create(spec).await.map_err(|_| "规则失败")?;
        rule.spec.enabled = true;
        intake
            .update(
                &rule.id,
                UpdateRule {
                    expected_version: 1,
                    rule: rule.spec,
                },
            )
            .await
            .map_err(|_| "启用失败")?;
        access
            .logout(token.as_str())
            .await
            .map_err(|_| "种子退出失败")?;
    } else {
        return Err("未知种子操作".into());
    }
    pool.close().await;
    Ok(())
}
