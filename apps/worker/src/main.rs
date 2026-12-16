use std::process::ExitCode;

use api_manger_intake::{
    Intake,
    application::run_worker,
    binding_worker::{BindingQueue, run_binding_worker},
};
use api_manger_runtime::{DatabaseConfig, Shutdown, close_pool};

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
mod model_test_installation;
mod trial_review;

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
    let installation = model_test_installation::Installation::from_env()?;
    let config = DatabaseConfig::from_env()?;
    let shutdown = Shutdown::install()?;
    let pool = config.pool();
    let quality = match installation.assemble(pool.clone()) {
        Ok(quality) => quality,
        Err(reason) => {
            close_pool(&pool).await?;
            return Err(reason);
        }
    };
    println!("Worker 已启动：模拟试测、模拟绑定及质量队列；真实试测须通过独立许可与逐样本门禁");
    let mut shutdowns = shutdown.fanout(4).into_iter();
    let test_shutdown = shutdowns.next().expect("试测退出信号");
    let binding_shutdown = shutdowns.next().expect("绑定退出信号");
    let intake = Intake::new(pool.clone());
    let binding_queue = BindingQueue::new(pool.clone());
    let test_worker = run_worker(&intake, test_shutdown);
    let binding_worker = run_binding_worker(&binding_queue, binding_shutdown);
    let quality_shutdown = shutdowns.next().expect("质量退出信号");
    let review_shutdown = shutdowns.next().expect("中转复核退出信号");
    tokio::join!(
        test_worker,
        binding_worker,
        quality.run(quality_shutdown),
        trial_review::run(&pool, review_shutdown)
    );
    close_pool(&pool).await?;
    println!("Worker 已停止");
    Ok(())
}
