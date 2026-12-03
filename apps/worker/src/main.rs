use std::process::ExitCode;

use api_manger_intake::{
    Intake,
    application::run_worker,
    binding_worker::{BindingQueue, run_binding_worker},
};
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
    let shutdown = Shutdown::install()?;
    let pool = config.pool();
    println!(
        "Worker 已启动：模拟试测、模拟绑定及质量队列；生产质量验证器未配置，不调用真实模型或下游"
    );
    let mut shutdowns = shutdown.fanout(3).into_iter();
    let test_shutdown = shutdowns.next().expect("试测退出信号");
    let binding_shutdown = shutdowns.next().expect("绑定退出信号");
    let intake = Intake::new(pool.clone());
    let binding_queue = BindingQueue::new(pool.clone());
    let test_worker = run_worker(&intake, test_shutdown);
    let binding_worker = run_binding_worker(&binding_queue, binding_shutdown);
    let quality_shutdown = shutdowns.next().expect("质量退出信号");
    let quality = api_manger_quality_jobs::QualityJobs::worker(pool.clone());
    tokio::join!(
        test_worker,
        binding_worker,
        api_manger_quality_jobs::worker::run(quality, quality_shutdown)
    );
    close_pool(&pool).await?;
    println!("Worker 已停止");
    Ok(())
}
