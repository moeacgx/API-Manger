use std::{process::ExitCode, time::Duration};

use api_manger_runtime::{DatabaseConfig, Shutdown, close_pool, database_ready};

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
    if std::env::args().len() != 1 {
        return Err("用法：worker");
    }
    let config = DatabaseConfig::from_env()?;
    let shutdown = Shutdown::install()?.wait();
    let pool = config.pool();
    tokio::pin!(shutdown);
    let mut interval = tokio::time::interval(Duration::from_secs(30));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    println!("Worker 已启动：仅检查数据库，尚无业务任务");
    loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => break,
            _ = interval.tick() => {
                tokio::select! {
                    biased;
                    _ = &mut shutdown => break,
                    ready = database_ready(&pool) => {
                        if ready {
                            println!("Worker 数据库可用；尚无业务任务");
                        } else {
                            eprintln!("Worker 数据库不可用；等待下一次检查");
                        }
                    }
                }
            }
        }
    }
    close_pool(&pool).await?;
    println!("Worker 已停止");
    Ok(())
}
