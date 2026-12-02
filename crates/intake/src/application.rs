//! 应用用例和端口。数据库事务、领取租约及模拟执行器分别由适配器实现。
use crate::{Error, domain::*};
use api_manger_catalog::domain::IntakeCandidate;
use chrono::Utc;
use std::{future::Future, time::Duration};

pub trait TestExecutor {
    fn execute(&self, model: &str, plan: &Plan, round: u16) -> Vec<Evidence>;
}

pub fn advance(
    job: &mut Job,
    candidate: &IntakeCandidate,
    rules: &[Rule],
    executor: &impl TestExecutor,
) -> Result<(), Error> {
    let (reasons, conflicts) = revalidate(job, candidate, rules, Utc::now())?;
    job.reasons = reasons;
    job.conflicts = conflicts;
    if !job.reasons.is_empty() {
        job.status = Status::Blocked;
        return Ok(());
    }
    let round = job.completed_rounds + 1;
    let evidence = executor.execute(&candidate.model_key, &job.plan, round);
    let applicable = evidence.iter().any(|e| e.status != Status::NotApplicable);
    let failed = evidence.iter().any(|e| e.status == Status::Failed);
    job.reasons = evidence
        .iter()
        .filter(|e| matches!(e.status, Status::Failed | Status::NotApplicable))
        .map(|e| e.reason.clone())
        .collect();
    job.evidence.extend(evidence);
    job.completed_rounds = round;
    job.status = if !applicable {
        Status::NotApplicable
    } else if failed {
        Status::Failed
    } else if round == job.plan.rounds {
        Status::PassedPendingConfirmation
    } else {
        Status::Running
    };
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimKind {
    Job,
    Execution,
}

#[derive(Clone, Debug)]
pub struct Claim {
    pub kind: ClaimKind,
    pub job_id: String,
    pub token: String,
}

pub trait Queue: Sync {
    fn claim(&self) -> impl Future<Output = Result<Option<Claim>, Error>> + Send;
    fn step(&self, claim: &Claim) -> impl Future<Output = Result<bool, Error>> + Send;
    fn release(&self, claim: &Claim) -> impl Future<Output = Result<(), Error>> + Send;
}

/// 关闭中断任何数据库等待；若领取提交后响应丢失，租约超时仍可恢复。
pub async fn run_worker(queue: &impl Queue, shutdown: impl Future<Output = ()>) {
    tokio::pin!(shutdown);
    let mut current: Option<Claim> = None;
    loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => break,
            result = async {
                if let Some(claim) = &current {
                    queue.step(claim).await.map(|done| if done { None } else { Some(claim.clone()) })
                } else { queue.claim().await }
            } => match result {
                Ok(next) => current = next,
                Err(_) => {
                    eprintln!("模拟试测任务暂不可处理；保留租约等待恢复");
                    current = None;
                }
            }
        }
        // 无任务或依赖失败时有界退避，不积压 tick，也不高速重试。
        if current.is_none() {
            tokio::select! { biased; _ = &mut shutdown => break, _ = tokio::time::sleep(Duration::from_secs(1)) => {} }
        }
    }
    if let Some(claim) = current {
        let _ = tokio::time::timeout(Duration::from_secs(2), queue.release(&claim)).await;
    }
}
