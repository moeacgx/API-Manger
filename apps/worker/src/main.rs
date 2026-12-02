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
    println!(
        "Worker 已启动：模拟入库与正式质量队列独立；生产质量验证器未配置，不调用真实上游或下游"
    );
    let (stop, signal) = tokio::sync::watch::channel(false);
    let simulation = Intake::new(pool.clone());
    let quality = api_manger_quality_jobs::QualityJobs::worker(pool.clone());
    let mut simulation_stop = signal.clone();
    let mut quality_stop = signal;
    tokio::join!(
        async {
            shutdown.await;
            let _ = stop.send(true);
        },
        run_worker(&simulation, async move {
            let _ = simulation_stop.changed().await;
        }),
        api_manger_quality_jobs::worker::run(quality, async move {
            let _ = quality_stop.changed().await;
        }),
    );
    close_pool(&pool).await?;
    println!("Worker 已停止");
    Ok(())
}
