use std::process::ExitCode;

use api_manger_intake::{Intake, application::run_worker};
use api_manger_runtime::{DatabaseConfig, Shutdown, close_pool};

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
    println!("Worker 已启动：仅执行确定性模拟试测；绝不调用真实模型或下游");
    run_worker(&Intake::new(pool.clone()), shutdown).await;
    close_pool(&pool).await?;
    println!("Worker 已停止");
    Ok(())
}
