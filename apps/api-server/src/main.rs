use std::process::ExitCode;

use api_manger_runtime::{DatabaseConfig, Shutdown, close_pool, http_addr};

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
    let migrate = match args.as_slice() {
        [] => false,
        [arg] if arg == "--migrate" => true,
        _ => return Err("用法：api-server [--migrate]"),
    };
    let config = DatabaseConfig::from_env()?;
    if migrate {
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
    let shutdown = Shutdown::install()?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|_| "HTTP 监听失败，请检查地址和端口")?;
    let pool = config.pool();
    println!("管理 API 已监听 {addr}");
    let result = axum::serve(listener, api_server::router(pool.clone()))
        .with_graceful_shutdown(shutdown.wait())
        .await;
    close_pool(&pool).await?;
    result.map_err(|_| "HTTP 服务异常退出")
}
