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
    fn claim(&self, prefer: ClaimKind)
    -> impl Future<Output = Result<Option<Claim>, Error>> + Send;
    fn step(&self, claim: &Claim) -> impl Future<Output = Result<bool, Error>> + Send;
    fn release(&self, claim: &Claim) -> impl Future<Output = Result<(), Error>> + Send;
}

/// 关闭中断任何数据库等待；若领取提交后响应丢失，租约超时仍可恢复。
pub async fn run_worker(queue: &impl Queue, shutdown: impl Future<Output = ()>) {
    tokio::pin!(shutdown);
    let mut current: Option<Claim> = None;
    let mut prefer = ClaimKind::Execution;
    loop {
        let mut backoff = false;
        tokio::select! {
            biased;
            _ = &mut shutdown => break,
            result = async {
                if let Some(claim) = &current {
                    queue.step(claim).await.map(|done| {
                        if done { (None, None) } else { (None, Some(claim.clone())) }
                    })
                } else { queue.claim(prefer).await.map(|claim| (claim, None)) }
            } => match result {
                Ok((next, resume)) => {
                    if let Some(claim) = resume {
                        // 每个有限工作片后释放租约并轮换类型，持续积压时也不会饿死另一队列。
                        tokio::select! {
                            biased;
                            _ = &mut shutdown => break,
                            result = tokio::time::timeout(Duration::from_secs(2), queue.release(&claim)) => {
                                match result {
                                    Ok(Ok(())) => {
                                        prefer = match claim.kind { ClaimKind::Execution => ClaimKind::Job, ClaimKind::Job => ClaimKind::Execution };
                                    }
                                    Ok(Err(error)) => {
                                        eprintln!("模拟试测任务租约释放失败；保留租约等待恢复：{error:?}");
                                        backoff = true;
                                    }
                                    Err(_) => {
                                        eprintln!("模拟试测任务租约释放超时；保留租约等待恢复");
                                        backoff = true;
                                    }
                                }
                                current = None;
                            }
                        }
                    } else {
                        if let Some(claim) = &current {
                            prefer = match claim.kind { ClaimKind::Execution => ClaimKind::Job, ClaimKind::Job => ClaimKind::Execution };
                        }
                        current = next;
                        backoff = current.is_none();
                    }
                }
                Err(_) => {
                    eprintln!("模拟试测任务暂不可处理；保留租约等待恢复");
                    current = None;
                    backoff = true;
                }
            }
        }
        // 仅空队列或真实错误时退避；成功批次立即公平领取下一类任务。
        if backoff {
            tokio::select! { biased; _ = &mut shutdown => break, _ = tokio::time::sleep(Duration::from_secs(1)) => {} }
        }
    }
    if let Some(claim) = current {
        let _ = tokio::time::timeout(Duration::from_secs(2), queue.release(&claim)).await;
    }
}
