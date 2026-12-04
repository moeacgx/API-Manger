//! 只由隔离工作流编译；没有 HTTP 入口，密码仅从本次作业环境读取。
use api_manger_access::{Access, Secret, postgres::PostgresStore};
use api_manger_catalog::{Catalog, Classification, CreateSite, CreateTag, domain::QuoteInput};
use api_manger_intake::{Intake, postgres::UpdateRule};
mod credential_fixture;
#[path = "credential_fixture/seed.rs"]
mod credential_modes;
mod catalog_rank_fixture {
    //! 一次性目录报价合成夹具；只在原隔离 seed 完整存在时追加，不产生稳定样本。
    use crate::credential_fixture::Gate;
    use api_manger_catalog::domain::QuoteInput;
    use chrono::{DateTime, Duration, Utc};
    use rust_decimal::Decimal;
    use sqlx::{PgConnection, PgPool, Row};
    use std::{ffi::OsString, time::Duration as Timeout};

    const MODE: &str = "catalog-rank-fixture";
    pub const FAILURE: &str = "M2_CATALOG_RANK_REJECTED";
    pub const SUCCESS: &str = "M2_CATALOG_RANK_CREATED";
    const MODEL: &str = "simulation/pass";
    const SITE_URL: &str = "https://m2-fixture.example.test";
    const NOTE: &str = "隔离报价测试；不代表稳定样本";
    type Result<T> = std::result::Result<T, &'static str>;

    struct Entry {
        key: &'static str,
        name: &'static str,
        model: &'static str,
        quote: QuoteInput,
    }

    pub fn handles(mode: &std::ffi::OsStr) -> bool {
        // 非 Unicode 模式同样固定拒绝，不能落入旧 args() 的带参数 panic 输出。
        mode.to_str()
            .is_none_or(|mode| mode.starts_with("catalog-"))
    }

    fn invocation(args: &[OsString]) -> Result<()> {
        if args.len() == 1 && args[0] == MODE {
            Ok(())
        } else {
            Err(FAILURE)
        }
    }

    fn entries(now: DateTime<Utc>) -> [Entry; 2] {
        let quote = |nominal, checked_at, valid_until| QuoteInput {
            nominal_multiplier: Some(nominal),
            paid_cny: Some(Decimal::ONE),
            credited_usd: Some(Decimal::TEN),
            already_effective: false,
            currency: Some("CNY".into()),
            billing_unit: Some("token_reference".into()),
            checked_at: Some(checked_at),
            valid_until: Some(valid_until),
        };
        [
            Entry {
                key: "m2-catalog-rank-cheap",
                name: "隔离低倍率组",
                model: MODEL,
                quote: quote(Decimal::ONE, now, now + Duration::hours(1)),
            },
            Entry {
                key: "m2-catalog-rank-stale",
                name: "隔离过期倍率组",
                model: MODEL,
                quote: quote(
                    Decimal::new(5, 1),
                    now - Duration::hours(2),
                    now - Duration::hours(1),
                ),
            },
        ]
    }

    pub async fn run(args: Vec<OsString>) -> Result<()> {
        // 参数在门禁和数据库配置之前校验；任何错误只向入口返回固定脱敏码。
        invocation(&args)?;
        let gate = Gate::from_env().map_err(|_| FAILURE)?;
        let pool = gate.pool().map_err(|_| FAILURE)?;
        let work = tokio::time::timeout(Timeout::from_secs(20), seed(&pool))
            .await
            .map_err(|_| FAILURE)
            .and_then(std::convert::identity);
        let close = tokio::time::timeout(Timeout::from_secs(5), pool.close())
            .await
            .map_err(|_| FAILURE);
        work.and(close)
    }

    async fn seed(pool: &PgPool) -> Result<()> {
        let mut tx = pool.begin().await.map_err(|_| FAILURE)?;
        // 全部前置核对、两组和报价在同一可串行化事务中；失败不提交任何一组。
        sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
            .execute(&mut *tx)
            .await
            .map_err(|_| FAILURE)?;
        sqlx::query("SET LOCAL lock_timeout='3s'")
            .execute(&mut *tx)
            .await
            .map_err(|_| FAILURE)?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await
            .map_err(|_| FAILURE)?;
        let result = seed_on(&mut tx).await;
        if result.is_err() {
            tx.rollback().await.map_err(|_| FAILURE)?;
            return result;
        }
        tx.commit().await.map_err(|_| FAILURE)
    }

    fn actual_database_allowed(
        database: &str,
        session_role: &str,
        current_role: &str,
        server_port: Option<i32>,
        ssl: bool,
    ) -> bool {
        database == "m2_fixture"
            && session_role == "m2_fixture"
            && current_role == "m2_fixture"
            && server_port == Some(5432)
            && !ssl
    }

    async fn seed_on(conn: &mut PgConnection) -> Result<()> {
        // 回环目标由 Gate 自建池的严格 URL 证明；服务容器接收地址不代表宿主连接地址。
        // 与正式财务隔离能力一致，另核对实际库、原角色、当前角色、TCP 端口及无 SSL。
        let (database, session_role, current_role, port, ssl): (String, String, String, Option<i32>, bool) = sqlx::query_as(
            "SELECT current_database()::text,session_user::text,current_user::text,inet_server_port(),EXISTS(SELECT 1 FROM pg_stat_ssl WHERE pid=pg_backend_pid() AND ssl)",
        ).fetch_one(&mut *conn).await.map_err(|_| FAILURE)?;
        if !actual_database_allowed(&database, &session_role, &current_role, port, ssl) {
            return Err(FAILURE);
        }
        // 固定事务锁仅串行化此夹具；不建立共享引用，不自动重试不确定提交。
        sqlx::query("SELECT pg_advisory_xact_lock(20016)")
            .execute(&mut *conn)
            .await
            .map_err(|_| FAILURE)?;
        let residue: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM catalog_groups WHERE id LIKE 'm2-catalog-rank-%' OR upstream_key LIKE 'm2-catalog-rank-%' OR name IN ('隔离低倍率组','隔离过期倍率组') OR description=$1 UNION ALL SELECT 1 FROM catalog_lines WHERE id LIKE 'm2-catalog-rank-%' OR group_id LIKE 'm2-catalog-rank-%' UNION ALL SELECT 1 FROM catalog_quotes WHERE id LIKE 'm2-catalog-rank-%' OR line_id LIKE 'm2-catalog-rank-%' UNION ALL SELECT 1 FROM catalog_publication_events WHERE group_id LIKE 'm2-catalog-rank-%')",
        ).bind(NOTE).fetch_one(&mut *conn).await.map_err(|_| FAILURE)?;
        if residue {
            return Err(FAILURE);
        }
        let now: DateTime<Utc> = sqlx::query_scalar("SELECT transaction_timestamp()")
            .fetch_one(&mut *conn)
            .await
            .map_err(|_| FAILURE)?;
        let site = validate_seed(conn, now).await?;
        for entry in entries(now) {
            insert_entry(conn, &site, entry, now).await?;
        }
        Ok(())
    }

    async fn validate_seed(conn: &mut PgConnection, now: DateTime<Utc>) -> Result<String> {
        let users: Vec<(i64, String, String, bool)> = sqlx::query_as(
            "SELECT id,login,role,enabled FROM access_users WHERE login IN ('m2_admin','m2_reader') ORDER BY login FOR SHARE",
        ).fetch_all(&mut *conn).await.map_err(|_| FAILURE)?;
        let [
            (admin, admin_name, admin_role, true),
            (reader, reader_name, reader_role, true),
        ] = users.as_slice()
        else {
            return Err(FAILURE);
        };
        if admin_name != "m2_admin"
            || admin_role != "administrator"
            || reader_name != "m2_reader"
            || reader_role != "reader"
        {
            return Err(FAILURE);
        }
        let sites: Vec<(String, String, String, bool, bool, String)> = sqlx::query_as(
            "SELECT id,name,entry_url,collected,review_required,authorization_state FROM catalog_sites WHERE entry_url=$1 OR name='隔离验收站' FOR SHARE",
        ).bind(SITE_URL).fetch_all(&mut *conn).await.map_err(|_| FAILURE)?;
        let [(site, name, url, true, false, auth)] = sites.as_slice() else {
            return Err(FAILURE);
        };
        if name != "隔离验收站" || url != SITE_URL || auth != "authorized" {
            return Err(FAILURE);
        }
        let identity: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM catalog_identities WHERE entry_url=$1 AND site_id=$2 AND confirmed_by='entry')",
        ).bind(SITE_URL).bind(site).fetch_one(&mut *conn).await.map_err(|_| FAILURE)?;
        let favorites: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM catalog_favorites WHERE actor_id=$1 AND site_id=$2) AND NOT EXISTS(SELECT 1 FROM catalog_favorites WHERE actor_id=$3)",
        ).bind(admin).bind(site).bind(reader).fetch_one(&mut *conn).await.map_err(|_| FAILURE)?;
        if !identity || !favorites {
            return Err(FAILURE);
        }
        let groups: Vec<(String, String, String, bool, Option<String>)> = sqlx::query_as(
            "SELECT id,upstream_key,name,listed,category_key FROM catalog_groups WHERE site_id=$1 FOR SHARE",
        ).bind(site).fetch_all(&mut *conn).await.map_err(|_| FAILURE)?;
        let [(group, key, name, true, Some(category))] = groups.as_slice() else {
            return Err(FAILURE);
        };
        if key != "same-group" || name != "同一上游分组" || category != "codex" {
            return Err(FAILURE);
        }
        let taxonomy: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM catalog_group_tags gt JOIN catalog_tags t ON t.key=gt.tag_key JOIN catalog_categories c ON c.key=t.category_key WHERE gt.group_id=$1 AND t.key='m2_fixture' AND t.name='隔离标签' AND t.category_key='codex' AND t.active AND c.active)",
        ).bind(group).fetch_one(&mut *conn).await.map_err(|_| FAILURE)?;
        if !taxonomy {
            return Err(FAILURE);
        }
        let rows = sqlx::query(
            "SELECT l.listed,l.model_name,q.nominal_multiplier,q.paid_cny,q.credited_usd,q.already_effective,q.currency,q.billing_unit,q.checked_at,q.valid_until,q.rank_ready,q.rank_multiplier FROM catalog_lines l JOIN catalog_quotes q ON q.id=l.current_quote_id AND q.line_id=l.id WHERE l.group_id=$1 AND l.model_key=$2 FOR SHARE OF l,q",
        ).bind(group).bind(MODEL).fetch_all(&mut *conn).await.map_err(|_| FAILURE)?;
        let [row] = rows.as_slice() else {
            return Err(FAILURE);
        };
        let quote = QuoteInput {
            nominal_multiplier: row.try_get("nominal_multiplier").map_err(|_| FAILURE)?,
            paid_cny: row.try_get("paid_cny").map_err(|_| FAILURE)?,
            credited_usd: row.try_get("credited_usd").map_err(|_| FAILURE)?,
            already_effective: row.try_get("already_effective").map_err(|_| FAILURE)?,
            currency: row.try_get("currency").map_err(|_| FAILURE)?,
            billing_unit: row.try_get("billing_unit").map_err(|_| FAILURE)?,
            checked_at: row.try_get("checked_at").map_err(|_| FAILURE)?,
            valid_until: row.try_get("valid_until").map_err(|_| FAILURE)?,
        };
        if !row.try_get::<bool, _>("listed").map_err(|_| FAILURE)?
            || row
                .try_get::<String, _>("model_name")
                .map_err(|_| FAILURE)?
                != "首模型通过"
            || !row.try_get::<bool, _>("rank_ready").map_err(|_| FAILURE)?
            || row
                .try_get::<Option<Decimal>, _>("rank_multiplier")
                .map_err(|_| FAILURE)?
                != Some(Decimal::new(2, 1))
            || quote.nominal_multiplier != Some(Decimal::from(2))
            || quote.paid_cny != Some(Decimal::ONE)
            || quote.credited_usd != Some(Decimal::TEN)
            || quote.already_effective
            || quote.validate(now).is_err()
            || quote.evaluate(now).effective_multiplier.as_deref() != Some("0.2")
        {
            return Err(FAILURE);
        }
        Ok(site.clone())
    }

    async fn insert_entry(
        conn: &mut PgConnection,
        site: &str,
        entry: Entry,
        now: DateTime<Utc>,
    ) -> Result<()> {
        entry.quote.validate(now).map_err(|_| FAILURE)?;
        let rank = entry.quote.evaluate(now).effective_multiplier;
        let line = format!("{}-line", entry.key);
        let quote_id = format!("{}-quote", entry.key);
        // 不调用逐次提交的 Catalog 写接口；确定性主键和普通 INSERT 拒绝重放，不使用 upsert。
        sqlx::query("INSERT INTO catalog_groups(id,site_id,upstream_key,name,description,listed,category_key) VALUES($1,$2,$1,$3,$4,true,'codex')")
            .bind(entry.key).bind(site).bind(entry.name).bind(NOTE)
            .execute(&mut *conn).await.map_err(|_| FAILURE)?;
        sqlx::query("INSERT INTO catalog_lines(id,group_id,model_key,model_name,listed) VALUES($1,$2,$3,$4,true)")
            .bind(&line).bind(entry.key).bind(entry.model).bind(NOTE)
            .execute(&mut *conn).await.map_err(|_| FAILURE)?;
        let q = entry.quote;
        sqlx::query("INSERT INTO catalog_quotes(id,line_id,nominal_multiplier,paid_cny,credited_usd,already_effective,currency,billing_unit,checked_at,valid_until,rank_multiplier,rank_ready) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11::numeric,true)")
            .bind(&quote_id).bind(&line).bind(q.nominal_multiplier).bind(q.paid_cny).bind(q.credited_usd)
            .bind(q.already_effective).bind(q.currency).bind(q.billing_unit).bind(q.checked_at).bind(q.valid_until).bind(rank)
            .execute(&mut *conn).await.map_err(|_| FAILURE)?;
        // 只更新本事务刚插入的线路，遵守 current_quote 外键与 add_quote 的版本语义。
        let updated = sqlx::query("UPDATE catalog_lines SET current_quote_id=$1,version=2 WHERE id=$2 AND group_id=$3 AND version=1 AND current_quote_id IS NULL")
            .bind(quote_id).bind(line).bind(entry.key).execute(conn).await.map_err(|_| FAILURE)?;
        if updated.rows_affected() != 1 {
            return Err(FAILURE);
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use chrono::Duration;

        fn now() -> DateTime<Utc> {
            DateTime::from_timestamp(1_800_000_000, 0).expect("固定时间")
        }

        #[test]
        fn actual_identity_accepts_the_service_container_contract() {
            // 宿主回环由 Gate 的严格 URL 和自建池证明；容器内部 bridge 地址不参与此判断。
            assert!(actual_database_allowed(
                "m2_fixture",
                "m2_fixture",
                "m2_fixture",
                Some(5432),
                false,
            ));
        }

        #[test]
        fn actual_identity_rejects_each_wrong_field_and_missing_tcp_port() {
            for (database, session, current, port, ssl) in [
                ("other", "m2_fixture", "m2_fixture", Some(5432), false),
                ("m2_fixture", "other", "m2_fixture", Some(5432), false),
                ("m2_fixture", "m2_fixture", "other", Some(5432), false),
                ("m2_fixture", "m2_fixture", "m2_fixture", Some(5433), false),
                ("m2_fixture", "m2_fixture", "m2_fixture", None, false),
                ("m2_fixture", "m2_fixture", "m2_fixture", Some(5432), true),
            ] {
                assert!(!actual_database_allowed(
                    database, session, current, port, ssl
                ));
            }
        }

        #[test]
        fn exact_explicit_mode_only() {
            assert_eq!(invocation(&[MODE.into()]), Ok(()));
            for args in [
                vec![],
                vec!["seed".into()],
                vec!["catalog-rank-fixture ".into()],
                vec!["CATALOG-RANK-FIXTURE".into()],
                vec!["catalog-rank-fixture-x".into()],
                vec![MODE.into(), "extra".into()],
            ] {
                assert_eq!(invocation(&args), Err(FAILURE));
            }
        }

        #[test]
        fn dispatch_keeps_existing_modes_and_rejects_catalog_typos() {
            for mode in [MODE, "catalog-unknown", "catalog-rank-fixture "] {
                assert!(handles(mode.as_ref()));
            }
            for mode in [
                "seed",
                "expire",
                "revoke",
                "restore",
                "approval-proof",
                "credential-seed",
                "credential-proof",
                "credential-revoke-grant",
                "finance-loss-seed",
            ] {
                assert!(!handles(mode.as_ref()));
            }
        }

        #[cfg(windows)]
        #[test]
        fn nonunicode_mode_uses_redacted_rejection_path() {
            use std::os::windows::ffi::OsStringExt;
            let mode = OsString::from_wide(&[0x0063, 0x0061, 0xd800]);
            assert!(handles(&mode));
            assert_eq!(invocation(&[mode]), Err(FAILURE));
        }

        #[test]
        fn fixture_identity_and_comparison_units_are_exact() {
            let pair = entries(now());
            assert_eq!(
                (pair[0].key, pair[0].name),
                ("m2-catalog-rank-cheap", "隔离低倍率组")
            );
            assert_eq!(
                (pair[1].key, pair[1].name),
                ("m2-catalog-rank-stale", "隔离过期倍率组")
            );
            for entry in pair {
                assert_eq!(entry.model, "simulation/pass");
                assert_eq!(entry.quote.currency.as_deref(), Some("CNY"));
                assert_eq!(entry.quote.billing_unit.as_deref(), Some("token_reference"));
                assert!(!entry.quote.already_effective);
                assert!(entry.quote.validate(now()).is_ok());
            }
        }

        #[test]
        fn live_quote_uses_real_balance_conversion() {
            let [cheap, _] = entries(now());
            assert_eq!(
                cheap.quote.nominal_multiplier,
                Some(rust_decimal::Decimal::ONE)
            );
            assert_eq!(cheap.quote.paid_cny, Some(rust_decimal::Decimal::ONE));
            assert_eq!(cheap.quote.credited_usd, Some(rust_decimal::Decimal::TEN));
            let result = cheap.quote.evaluate(now());
            assert_eq!(result.state, "comparable");
            assert_eq!(result.effective_multiplier.as_deref(), Some("0.1"));
        }

        #[test]
        fn expired_quote_was_point_zero_five_but_is_not_rankable_now() {
            let [_, stale] = entries(now());
            assert!(stale.quote.validate(now()).is_ok());
            let earlier = stale.quote.evaluate(now() - Duration::hours(2));
            assert_eq!(earlier.effective_multiplier.as_deref(), Some("0.05"));
            let result = stale.quote.evaluate(now());
            assert_eq!(result.state, "stale");
            assert_eq!(result.reason, Some("quote_stale"));
            assert_eq!(result.effective_multiplier, None);
            assert_eq!(
                stale
                    .quote
                    .evaluate(stale.quote.valid_until.expect("截止"))
                    .state,
                "stale"
            );
        }

        #[test]
        fn missing_evidence_never_becomes_zero() {
            let [mut cheap, _] = entries(now());
            cheap.quote.credited_usd = None;
            let result = cheap.quote.evaluate(now());
            assert_eq!(result.state, "unverified");
            assert_eq!(result.effective_multiplier, None);
        }

        #[test]
        fn same_model_comparison_contains_only_point_one_then_original_point_two() {
            let [cheap, stale] = entries(now());
            // 与既有 seed 相同的原报价，不改原数据或以过期报价填零。
            let mut original = cheap.quote.clone();
            original.nominal_multiplier = Some(Decimal::from(2));
            let mut values: Vec<Decimal> = [original.clone(), stale.quote, cheap.quote]
                .into_iter()
                .filter_map(|q| q.evaluate(now()).effective_multiplier)
                .map(|value| value.parse().expect("十进制倍率"))
                .collect();
            values.sort();
            assert_eq!(values, vec![Decimal::new(1, 1), Decimal::new(2, 1)]);
            assert_eq!(
                original.evaluate(now()).effective_multiplier.as_deref(),
                Some("0.2")
            );
        }
    }
}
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
    if std::env::args_os()
        .nth(1)
        .is_some_and(|mode| catalog_rank_fixture::handles(&mode))
    {
        std::panic::set_hook(Box::new(|_| eprintln!("{}", catalog_rank_fixture::FAILURE)));
        return match catalog_rank_fixture::run(std::env::args_os().skip(1).collect()).await {
            Ok(()) => {
                println!("{}", catalog_rank_fixture::SUCCESS);
                std::process::ExitCode::SUCCESS
            }
            Err(_) => {
                eprintln!("{}", catalog_rank_fixture::FAILURE);
                std::process::ExitCode::FAILURE
            }
        };
    }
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
