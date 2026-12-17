use std::{
    io::{IsTerminal, Write},
    process::ExitCode,
};

use api_manger_runtime::{DatabaseConfig, Shutdown, close_pool, http_addr};

mod agent_model_installation;
mod consultation_installation;
mod knowledge_installation;
mod site_connection_installation;
mod startup;
mod upstream_pat_installation;

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mode = match args.as_slice() {
        [] => "serve",
        [arg] if arg == "--migrate" => "migrate",
        [arg] if arg == "--init-admin" => "initialize",
        [arg] if arg == "--install-site-connections" => "site-connections",
        _ => {
            return Err(
                "用法：api-server [--migrate | --init-admin | --install-site-connections]；密码不得放入参数",
            );
        }
    };
    if mode == "initialize" {
        return initialize().await;
    }
    let config = DatabaseConfig::from_env()?;
    if mode == "site-connections" {
        let pool = config.pool();
        let result = site_connection_installation::install(&pool).await;
        close_pool(&pool).await?;
        result?;
        println!("SITE_CONNECTION_INSTALLATION_OK");
        return Ok(());
    }
    if mode == "migrate" {
        let pool = config.pool();
        let result = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            sqlx::migrate!("../../migrations")
                .run(&pool)
                .await
                .map_err(|_| ())?;
            api_manger_catalog::Catalog::new(pool.clone())
                .backfill_quote_rank_keys()
                .await
                .map_err(|_| ())?;
            Ok::<(), ()>(())
        })
        .await;
        close_pool(&pool).await?;
        return match result {
            Ok(Ok(())) => {
                println!("数据库迁移完成");
                Ok(())
            }
            _ => Err("数据库迁移失败或超时，请检查专用数据库配置与迁移状态"),
        };
    }
    let addr = http_addr()?;
    let auth = api_server::auth::AuthConfig::from_env(addr)?;
    // 只在 serve 分支读取安装配置；无效值必须在绑定监听端口之前拒绝。
    let consultation = consultation_installation::Installation::from_env()?;
    let model = agent_model_installation::Installation::from_env()?;
    let upstream_pat = upstream_pat_installation::Installation::from_env()?;
    let knowledge = knowledge_installation::Installation::from_env()?;
    #[cfg(feature = "isolated-loss-fixture")]
    let isolated_finance = api_server::isolated_finance::from_env().await?;
    let shutdown = Shutdown::install()?;
    #[cfg(feature = "isolated-loss-fixture")]
    let pool = isolated_finance
        .as_ref()
        .map(|capability| capability.pool().clone())
        .unwrap_or_else(|| config.pool());
    #[cfg(not(feature = "isolated-loss-fixture"))]
    let pool = config.pool();
    #[cfg(feature = "isolated-loss-fixture")]
    let assembled = match isolated_finance {
        Some(capability) => api_server::isolated_finance::router(capability),
        None => upstream_pat.router(pool.clone(), auth),
    };
    #[cfg(not(feature = "isolated-loss-fixture"))]
    let assembled = upstream_pat.router(pool.clone(), auth);
    let router = match assembled {
        Ok(router) => router,
        Err(message) => {
            close_pool(&pool).await?;
            return Err(message);
        }
    };
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(_) => {
            close_pool(&pool).await?;
            return Err("HTTP 监听失败，请检查地址和端口");
        }
    };
    let activation_pool = pool.clone();
    let root = std::env::var_os("ADMIN_WEB_ROOT");
    let prepared = startup::prepare(
        knowledge.install(
            model.install(consultation.install(router, pool.clone()), pool.clone()),
            pool.clone(),
        ),
        root.as_deref().map(std::path::Path::new),
        move || {
            let pool = activation_pool.clone();
            async move {
                api_server::activate_discovery_fetch_config(&pool)
                    .await
                    .map_err(|_| ())
            }
        },
    )
    .await;
    let startup::Prepared {
        app,
        mut activation,
    } = match prepared {
        Ok(prepared) => prepared,
        Err(message) => {
            close_pool(&pool).await?;
            return Err(message);
        }
    };
    println!("管理 API 已监听 {addr}");
    let activation_abort = activation.abort_handle();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        shutdown.wait().await;
        activation_abort.abort();
    });
    // 消费者与持有连接密钥的服务共用生命周期，中断的任务由租约回收。
    let result = tokio::select! {
        result = std::future::IntoFuture::into_future(server) => result,
        () = api_server::site_api_connection::run_account_sync(&pool) => {
            Err(std::io::Error::other("账号同步消费者异常退出"))
        }
    };
    // 正常信号和 HTTP 异常结束都必须等待激活任务退出，再关闭数据库池。
    activation.stop().await;
    close_pool(&pool).await?;
    result.map_err(|_| "HTTP 服务异常退出")
}

async fn initialize() -> Result<(), &'static str> {
    use api_manger_access::{Access, Error, Secret, postgres::PostgresStore};
    // 只接受本机交互终端；拒绝管道、参数和远程数据库初始化路径。
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return Err("初始化必须在本机交互终端执行，不能通过管道提供密码");
    }
    let raw = Secret::new(std::env::var("DATABASE_URL").map_err(|_| "必须设置 DATABASE_URL")?);
    let url = url::Url::parse(&raw).map_err(|_| "初始化数据库配置无效")?;
    let local = is_local_database_host(&url);
    // SQLx URL 额外参数可覆盖主机，初始化命令一律不接受查询串。
    if !local || url.query().is_some() {
        return Err("初始化仅允许不含查询参数的本机回环 PostgreSQL URL");
    }
    let config = DatabaseConfig::parse(&raw)?;
    eprint!("管理员登录名（小写字母、数字、点、横线、下划线，1–64 字节）：");
    std::io::stderr().flush().map_err(|_| "终端不可写")?;
    let mut login = String::new();
    std::io::stdin()
        .read_line(&mut login)
        .map_err(|_| "无法读取登录名")?;
    let password = Secret::new(
        rpassword::prompt_password("管理员密码（12–1024 字节，不回显）：")
            .map_err(|_| "无法安全读取密码")?,
    );
    let confirmation = Secret::new(
        rpassword::prompt_password("再次输入密码（不回显）：").map_err(|_| "无法安全读取密码")?,
    );
    if password != confirmation {
        return Err("两次密码不一致");
    }
    let pool = config.pool();
    let access = Access::new(PostgresStore::new(pool.clone()));
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        access.initialize(login.trim(), password),
    )
    .await;
    close_pool(&pool).await?;
    match result {
        Ok(Ok(_)) => {
            println!("首个管理员初始化完成");
            Ok(())
        }
        Ok(Err(Error::AlreadyInitialized)) => Err("安装已初始化，禁止再次创建首个管理员"),
        Ok(Err(Error::InvalidInput)) => Err("登录名或密码不符合规则"),
        _ => Err("初始化失败或超时，请检查显式迁移状态；重试前核对初始化标记"),
    }
}

fn is_local_database_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain("localhost")) => true,
        Some(url::Host::Domain(host)) => host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::is_local_database_host;

    #[test]
    fn postgres_uri_numeric_loopback_is_local_even_when_url_crate_labels_it_domain() {
        let url = url::Url::parse("postgres://user:password@127.0.0.1/database").unwrap();
        assert!(matches!(url.host(), Some(url::Host::Domain("127.0.0.1"))));
        assert!(is_local_database_host(&url));
    }

    #[test]
    fn localhost_ipv6_loopback_and_non_loopback_keep_existing_boundary() {
        for value in [
            "postgres://user:password@localhost/database",
            "postgres://user:password@[::1]/database",
            "postgres://user:password@127.0.0.2/database",
        ] {
            let url = url::Url::parse(value).unwrap();
            assert!(
                is_local_database_host(&url),
                "expected local host for {value}"
            );
        }
        for value in [
            "postgres://user:password@example.com/database",
            "postgres://user:password@192.0.2.10/database",
            "postgres://user:password@127.1/database",
        ] {
            let url = url::Url::parse(value).unwrap();
            assert!(
                !is_local_database_host(&url),
                "expected rejection for {value}"
            );
        }
    }
}
