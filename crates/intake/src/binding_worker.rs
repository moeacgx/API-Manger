//! 有限领取与提交前复核；Worker 只持审批引用，不携带浏览器会话。
use crate::{Error, approvals::*, postgres::decode};
use api_manger_downstream::{
    application::{BindingAdapter, BindingStore},
    bind,
    domain::*,
    postgres::PostgresBindingStore,
    simulation::{DeterministicAdapter, Scenario},
};
use serde_json::json;
use sqlx::{PgConnection, PgPool, Row};
use std::{future::Future, time::Duration};

#[derive(Clone)]
pub struct BindingQueue {
    pool: PgPool,
}
#[derive(Clone, Debug)]
pub struct BindingTaskClaim {
    pub job_id: String,
    pub version: i64,
    pub token: String,
}
impl BindingQueue {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
    pub async fn claim(&self) -> Result<Option<BindingTaskClaim>, Error> {
        sqlx::query("WITH exhausted AS (SELECT job_id,approval_version FROM intake_binding_tasks WHERE attempts>=3 AND status='running' AND claim_until<=clock_timestamp() ORDER BY updated_at LIMIT 10 FOR UPDATE SKIP LOCKED) UPDATE intake_binding_tasks t SET status='review',reason='claim_attempts_exhausted',claim_token=NULL,claim_until=NULL FROM exhausted e WHERE t.job_id=e.job_id AND t.approval_version=e.approval_version")
            .execute(&self.pool).await?;
        let row=sqlx::query("WITH next AS (SELECT job_id,approval_version FROM intake_binding_tasks WHERE attempts<3 AND (status IN ('queued','retryable','readback') OR (status='running' AND claim_until<=clock_timestamp())) AND (status='queued' OR updated_at<clock_timestamp()-interval '1 second') ORDER BY updated_at,job_id,approval_version FOR UPDATE SKIP LOCKED LIMIT 1) UPDATE intake_binding_tasks t SET status='running',attempts=attempts+1,claim_token=gen_random_uuid()::text,claim_until=clock_timestamp()+interval '30 seconds',updated_at=clock_timestamp() FROM next n WHERE t.job_id=n.job_id AND t.approval_version=n.approval_version RETURNING t.job_id,t.approval_version,t.claim_token")
            .fetch_optional(&self.pool).await?;
        row.map(|r| {
            Ok(BindingTaskClaim {
                job_id: r.try_get("job_id")?,
                version: r.try_get("approval_version")?,
                token: r.try_get("claim_token")?,
            })
        })
        .transpose()
    }
    pub async fn process(
        &self,
        claim: &BindingTaskClaim,
        adapter: &impl BindingAdapter,
    ) -> Result<(), Error> {
        if !adapter.is_simulated() {
            return Err(Error::Forbidden);
        }
        let stored:serde_json::Value=sqlx::query_scalar("SELECT v.request_snapshot FROM intake_approval_versions v JOIN intake_binding_tasks t ON t.job_id=v.job_id AND t.approval_version=v.version WHERE v.job_id=$1 AND v.version=$2 AND t.claim_token=$3 AND t.status='running' AND t.claim_until>clock_timestamp()")
            .bind(&claim.job_id).bind(claim.version).bind(&claim.token).fetch_optional(&self.pool).await?.ok_or(Error::Conflict)?;
        let request: BindingRequest = decode(stored)?;
        let key = serde_json::to_value(&request.key)
            .map_err(|_| Error::Invalid)?
            .to_string();
        let intent: Option<String> =
            sqlx::query_scalar("SELECT state FROM downstream_binding_intents WHERE binding_key=$1")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        // 已发送、未知或已确认的意图只允许核心状态机只读恢复，不重查新许可来绕过结果未知。
        let read_only = intent.as_deref().is_some_and(|s| {
            matches!(
                s,
                "submitting" | "outcome_unknown" | "confirmed" | "unchanged"
            )
        });
        if !read_only {
            let mut tx = self.pool.begin().await?;
            limits(&mut tx).await?;
            match current_request(&mut tx, claim).await {
                Ok(current) if current == request => tx.commit().await?,
                Ok(_)
                | Err(
                    Error::Conflict | Error::Forbidden | Error::NotFound | Error::Unauthenticated,
                ) => {
                    tx.rollback().await?;
                    return self
                        .finish(claim, "review", "approval_or_authority_changed", None)
                        .await;
                }
                Err(e) => return Err(e),
            }
        }
        let store = GuardedStore {
            queue: self.clone(),
            task: claim.clone(),
            core: PostgresBindingStore::new(self.pool.clone()),
        };
        let result = match bind(&store, adapter, &request).await {
            Ok(v) => v,
            Err(
                api_manger_downstream::BindingError::Conflict
                | api_manger_downstream::BindingError::InvalidRequest,
            ) => {
                return self
                    .finish(claim, "review", "immutable_binding_conflict", None)
                    .await;
            }
            Err(_) => return Err(Error::Unavailable),
        };
        let status = match result.state {
            BindingState::Confirmed | BindingState::Unchanged => "succeeded",
            BindingState::RetryableNotSubmitted => "retryable",
            BindingState::OutcomeUnknown | BindingState::InProgress => "readback",
            _ => "review",
        };
        self.finish(
            claim,
            status,
            result
                .reason
                .as_deref()
                .unwrap_or("simulated_readback_confirmed"),
            Some(&result),
        )
        .await
    }
    async fn finish(
        &self,
        claim: &BindingTaskClaim,
        status: &str,
        reason: &str,
        result: Option<&BindingResult>,
    ) -> Result<(), Error> {
        let mut tx = self.pool.begin().await?;
        limits(&mut tx).await?;
        lock_task(&mut tx, claim).await?;
        let saved=sqlx::query("UPDATE intake_binding_tasks SET status=CASE WHEN attempts>=3 AND $4 IN ('retryable','readback') THEN 'review' ELSE $4 END,reason=$5,result=$6,claim_token=NULL,claim_until=NULL,updated_at=clock_timestamp() WHERE job_id=$1 AND approval_version=$2 AND claim_token=$3 AND status='running' AND claim_until>clock_timestamp()")
            .bind(&claim.job_id).bind(claim.version).bind(&claim.token).bind(status).bind(reason).bind(result.map(serde_json::to_value).transpose().map_err(|_|Error::Invalid)?).execute(&mut *tx).await?;
        if saved.rows_affected() != 1 {
            return Err(Error::Conflict);
        }
        let instance: i64 = sqlx::query_scalar(
            "SELECT instance_id FROM intake_approval_versions WHERE job_id=$1 AND version=$2",
        )
        .bind(&claim.job_id)
        .bind(claim.version)
        .fetch_one(&mut *tx)
        .await?;
        audit(
            &mut tx,
            &claim.job_id,
            claim.version,
            instance,
            if result.is_some() {
                "binding_result"
            } else {
                "review"
            },
            json!({"reason":reason,"status":status,"result":result,"simulated":true}),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn release(&self, claim: &BindingTaskClaim) -> Result<(), Error> {
        let mut tx = self.pool.begin().await?;
        limits(&mut tx).await?;
        lock_task(&mut tx, claim).await?;
        sqlx::query("UPDATE intake_binding_tasks SET status=CASE WHEN attempts>=3 THEN 'review' ELSE 'readback' END,reason='worker_released',claim_token=NULL,claim_until=NULL,updated_at=clock_timestamp() WHERE job_id=$1 AND approval_version=$2 AND claim_token=$3 AND claim_until>clock_timestamp()")
            .bind(&claim.job_id).bind(claim.version).bind(&claim.token).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}
/// 先锁定精确工作片；后续语句才按数据库当前时钟判断令牌与期限。
/// 无匹配行不在这里报错，由完成和释放各自保留冲突或幂等语义。
async fn lock_task(conn: &mut PgConnection, claim: &BindingTaskClaim) -> Result<(), Error> {
    sqlx::query("SELECT job_id FROM intake_binding_tasks WHERE job_id=$1 AND approval_version=$2 AND claim_token=$3 FOR UPDATE")
        .bind(&claim.job_id).bind(claim.version).bind(&claim.token).fetch_optional(conn).await?;
    Ok(())
}
async fn limits(conn: &mut PgConnection) -> Result<(), Error> {
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *conn)
        .await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(conn)
        .await?;
    Ok(())
}
/// 锁顺序与审批一致：规则、任务、实例/授权、目标与目录、审批。
async fn current_request(
    conn: &mut PgConnection,
    claim: &BindingTaskClaim,
) -> Result<BindingRequest, Error> {
    let v=sqlx::query("SELECT actor_id,actor_version,instance_id,target_version,request_snapshot FROM intake_approval_versions WHERE job_id=$1 AND version=$2 AND decision='approve'").bind(&claim.job_id).bind(claim.version).fetch_optional(&mut *conn).await?.ok_or(Error::Conflict)?;
    let actor: i64 = v.try_get("actor_id")?;
    let actor_version: i64 = v.try_get("actor_version")?;
    let instance: i64 = v.try_get("instance_id")?;
    let allowed:Option<i64>=sqlx::query_scalar("SELECT id FROM access_users WHERE id=$1 AND enabled AND role IN ('administrator','approver') AND session_version=$2 FOR SHARE").bind(actor).bind(actor_version).fetch_optional(&mut *conn).await?;
    if allowed.is_none() {
        return Err(Error::Forbidden);
    }
    crate::postgres::lock_rules(conn, false).await?;
    let job = load_job(conn, &claim.job_id).await?;
    if scope(conn, &job).await? != instance {
        return Err(Error::Forbidden);
    }
    let enabled: Option<i64> =
        sqlx::query_scalar("SELECT id FROM access_instances WHERE id=$1 AND enabled FOR SHARE")
            .bind(instance)
            .fetch_optional(&mut *conn)
            .await?;
    let grant:Option<i64>=sqlx::query_scalar("SELECT actor_id FROM access_grants WHERE actor_id=$1 AND instance_id=$2 AND permission='approve_bind' FOR SHARE").bind(actor).bind(instance).fetch_optional(&mut *conn).await?;
    if enabled.is_none() || grant.is_none() {
        return Err(Error::Forbidden);
    }
    let (mut current, target) = facts(conn, &job, instance).await?;
    current.approval_version = claim.version;
    let head: i64 = sqlx::query_scalar(
        "SELECT current_version FROM intake_approval_heads WHERE job_id=$1 FOR SHARE",
    )
    .bind(&claim.job_id)
    .fetch_one(&mut *conn)
    .await?;
    let stored: BindingRequest = decode(v.try_get("request_snapshot")?)?;
    if head != claim.version
        || target != v.try_get::<i64, _>("target_version")?
        || stored != current
    {
        return Err(Error::Conflict);
    }
    Ok(current)
}
struct GuardedStore {
    queue: BindingQueue,
    task: BindingTaskClaim,
    core: PostgresBindingStore,
}
impl GuardedStore {
    /// 调用方已按原锁序持有审批事实、工作片和意图行锁。
    async fn check_submit(
        &self,
        conn: &mut PgConnection,
        claim: &OperationClaim,
        request: &BindingRequest,
    ) -> Result<(), Error> {
        if claim.mode != ClaimMode::Submit
            || request.approval_ref != self.task.job_id
            || request.approval_version != self.task.version
            || current_request(conn, &self.task).await? != *request
        {
            return Err(Error::Conflict);
        }
        let key = serde_json::to_value(&request.key).map_err(|_| Error::Invalid)?;
        let write = request.write_snapshot().map_err(|_| Error::Invalid)?;
        // 单独语句检查两份租约，不能把期限谓词并入可能等待的加锁语句。
        let valid: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM intake_binding_tasks t JOIN downstream_binding_intents i ON i.approval_ref=t.job_id AND i.approval_version=t.approval_version \
             WHERE t.job_id=$1 AND t.approval_version=$2 AND t.claim_token=$3 AND t.status='running' AND t.claim_until>clock_timestamp() \
             AND i.id=$4 AND i.current_operation_id=$5 AND i.claim_token=$6 AND i.state='submitting' AND i.claim_mode='submit' AND i.claim_until>clock_timestamp() \
             AND i.key_snapshot=$7 AND i.binding_key=$8 AND i.write_snapshot=$9 AND i.rule_version=$10 AND i.plan_version=$11 AND i.quote_id=$12 AND i.request_id=$13)",
        )
        .bind(&self.task.job_id)
        .bind(self.task.version)
        .bind(&self.task.token)
        .bind(&claim.binding_id)
        .bind(&claim.operation_id)
        .bind(&claim.fencing_token)
        .bind(&key)
        .bind(key.to_string())
        .bind(write)
        .bind(request.rule_version)
        .bind(request.plan_version)
        .bind(&request.quote_id)
        .bind(&request.request_id)
        .fetch_one(conn)
        .await?;
        if !valid {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}
impl BindingStore for GuardedStore {
    async fn reserve(
        &self,
        r: &BindingRequest,
    ) -> Result<Reservation, api_manger_downstream::BindingError> {
        self.core.reserve(r).await
    }
    async fn transition(
        &self,
        c: &OperationClaim,
        ch: &StateChange,
    ) -> Result<(), api_manger_downstream::BindingError> {
        self.core.transition(c, ch).await
    }
    async fn authorize_submit(
        &self,
        c: &OperationClaim,
        r: &BindingRequest,
    ) -> Result<(), api_manger_downstream::BindingError> {
        async{let mut tx=self.queue.pool.begin().await?;limits(&mut tx).await?;
            if current_request(&mut tx,&self.task).await?!=*r{return Err(Error::Conflict)}
            let task:Option<String>=sqlx::query_scalar("SELECT job_id FROM intake_binding_tasks WHERE job_id=$1 AND approval_version=$2 FOR SHARE").bind(&self.task.job_id).bind(self.task.version).fetch_optional(&mut *tx).await?;
            let intent:Option<String>=sqlx::query_scalar("SELECT id FROM downstream_binding_intents WHERE id=$1 FOR UPDATE").bind(&c.binding_id).fetch_optional(&mut *tx).await?;
            if task.is_none()||intent.is_none(){return Err(Error::Conflict)}
            self.check_submit(&mut tx,c,r).await?;
            let instance:i64=sqlx::query_scalar("SELECT instance_id FROM intake_approval_versions WHERE job_id=$1 AND version=$2").bind(&self.task.job_id).bind(self.task.version).fetch_one(&mut *tx).await?;
            audit(&mut tx,&self.task.job_id,self.task.version,instance,"submit_permitted",json!({"binding_id":c.binding_id,"operation_id":c.operation_id,"rule_version":r.rule_version,"plan_version":r.plan_version,"quote_id":r.quote_id,"key":r.key,"simulated":true})).await?;
            // 审计也可能等待：提交前仍在同一组行锁下做最后复核，失败由事务回滚。
            self.check_submit(&mut tx,c,r).await?;
            tx.commit().await?;Ok::<(),Error>(())
        }.await.map_err(|_|api_manger_downstream::BindingError::Conflict)
    }
}
pub async fn run_binding_worker(queue: &BindingQueue, shutdown: impl Future<Output = ()>) {
    let adapter = DeterministicAdapter::new(Scenario::SuccessWithId);
    tokio::pin!(shutdown);
    let mut current: Option<BindingTaskClaim> = None;
    loop {
        tokio::select! {biased;_=&mut shutdown=>break,result=async{if let Some(c)=&current{queue.process(c,&adapter).await.map(|()|None)}else{queue.claim().await}}=>match result{Ok(next)=>current=next,Err(_)=>{eprintln!("模拟绑定工作片失败；保留意图并等待租约恢复");current=None}}}
        if current.is_none() {
            tokio::select! {biased;_=&mut shutdown=>break,_=tokio::time::sleep(Duration::from_secs(1))=>{}}
        }
    }
    if let Some(claim) = current {
        let _ = tokio::time::timeout(Duration::from_secs(2), queue.release(&claim)).await;
    }
}
