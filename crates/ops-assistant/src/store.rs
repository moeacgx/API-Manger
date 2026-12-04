use crate::{
    Access, Actor, AssistantRole, CommandAuthorizer, Error, Id, Permission, Target,
    evidence::{self, EvidenceRead, EvidenceRef, Policy, Snapshot},
    knowledge::{Change, Knowledge, Revision, Status},
};
use api_manger_access::{Permission as AccessPermission, Role, authorization::RequestIdentity};
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};
use std::future::Future;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Principal {
    Human(Id),
    RegisteredAgent(Id),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidencePurpose {
    UseKnowledge(OperationKind),
    DiscloseHistory,
    Consultation,
    KnowledgeHypothesisSourceUse,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationKind {
    Hypothesis,
    Edit,
    Confirm,
    Check,
    Invalidate,
    Rollback,
}
/// 只由服务完成身份核验后构造；不能由请求、模型或浏览器自行创建。
pub struct EvidenceAccess {
    principal: Principal,
    purpose: EvidencePurpose,
}
impl EvidenceAccess {
    pub fn principal(&self) -> &Principal {
        &self.principal
    }
    pub fn purpose(&self) -> EvidencePurpose {
        self.purpose
    }
}

/// 仅服务端组合根可以安装时钟；默认取数据库可信时间，不接受请求时间。
pub trait StoreClock: Send + Sync {
    fn now(&self, conn: &mut PgConnection) -> impl Future<Output = Result<u64, Error>> + Send;
}
pub struct DatabaseClock;
impl StoreClock for DatabaseClock {
    async fn now(&self, conn: &mut PgConnection) -> Result<u64, Error> {
        clock(conn).await
    }
}

/// 仅由服务端组合层安装；在当前短事务锁定真实资源关系及权威版本。
/// 不允许网络请求；#17/#18/#19/操作历史适配器须分别验证来源、权限与不可变引用。
/// 未接线时使用 Unconfigured，禁止把浏览器 JSON 或模型输出作为此端口实现。
pub trait VerifiedEvidence: Send + Sync {
    /// 独立披露的附属材料，不参与实测评估。窗口只能由服务上一次读取提供。
    fn lock_consultation_operations(
        &self,
        _conn: &mut PgConnection,
        _target: &Target,
        _access: &EvidenceAccess,
        _window: Option<OperationWindow>,
    ) -> impl Future<Output = Result<OperationHistory, Error>> + Send {
        async { Ok(OperationHistory::unavailable()) }
    }
    /// 当前咨询只披露已获许可的事实，不借用编辑/确认权限，不写活动时间。
    fn lock_consultation(
        &self,
        _conn: &mut PgConnection,
        _target: &Target,
        _access: &EvidenceAccess,
    ) -> impl Future<Output = Result<VerifiedSnapshot, Error>> + Send {
        async { Err(Error::Unavailable) }
    }
    /// 基础咨询快照、可选附属读取、评估及最终身份/登记/Read 后的提交前来源证明。
    /// 只验证本次已读基础材料仍可披露，不得改读或替换快照；默认拒绝。
    fn recheck_consultation(
        &self,
        _conn: &mut PgConnection,
        _target: &Target,
        _access: &EvidenceAccess,
    ) -> impl Future<Output = Result<bool, Error>> + Send {
        async { Ok(false) }
    }

    fn lock_snapshot(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        access: &EvidenceAccess,
    ) -> impl Future<Output = Result<VerifiedSnapshot, Error>> + Send;
    /// 校验全部历史引用的当前披露权并保持权限锁至提交；不得查询最新事实替换历史。
    /// 默认不披露；false 时服务隐藏整个材料及其派生字段，仍返回知识版本元数据。
    fn lock_disclosure(
        &self,
        _conn: &mut PgConnection,
        _target: &Target,
        _access: &EvidenceAccess,
        _refs: &[EvidenceRef],
    ) -> impl Future<Output = Result<bool, Error>> + Send {
        async { Ok(false) }
    }
    /// 全页来源读取及最终身份/登记/Read 复核后，在原事务内最后核对披露许可。
    /// 只证明同一 target、principal 下已有候选详情的当前许可；不可补读新证据，
    /// 也不可替代逐修订旧引用验证。复用已持锁，不延长许可，默认无证明则隐藏。
    fn recheck_history_disclosure(
        &self,
        _conn: &mut PgConnection,
        _target: &Target,
        _access: &EvidenceAccess,
    ) -> impl Future<Output = Result<bool, Error>> + Send {
        async { Ok(false) }
    }
    /// 人类写入完成所有可能等待的读写后，在同一事务重核来源使用许可。
    /// use 对应已比对的快照；回退还须核对已验证旧引用的 rollback 许可。
    /// 只复用已持锁，不重读证据或延长许可；缺少最终证明默认拒绝。
    fn recheck_human_use(
        &self,
        _conn: &mut PgConnection,
        _target: &Target,
        _access: &EvidenceAccess,
    ) -> impl Future<Output = Result<bool, Error>> + Send {
        async { Ok(false) }
    }
    /// 回退写入只能引用明确选中的旧版本；不以本次快照中的新引用替代。
    fn lock_historical_use(
        &self,
        _conn: &mut PgConnection,
        _target: &Target,
        _access: &EvidenceAccess,
        _refs: &[EvidenceRef],
    ) -> impl Future<Output = Result<bool, Error>> + Send {
        async { Ok(false) }
    }
}
/// 服务端目标登记端口。先核对当前 Read 实例资格，再锁精确登记与目录关系。
/// 选择键不是归属证明；禁止按名称或 home 聚合行猜测目录行、组、模型关系。
/// 实现只允许有界数据库读取，不进行网络请求；未接线默认拒绝。
pub trait KnowledgeEnrollment: Send + Sync {
    fn lock_target(
        &self,
        conn: &mut PgConnection,
        identity: &RequestIdentity,
        selector: &Id,
    ) -> impl Future<Output = Result<Target, Error>> + Send;
}
impl KnowledgeEnrollment for Unconfigured {
    async fn lock_target(
        &self,
        _: &mut PgConnection,
        _: &RequestIdentity,
        _: &Id,
    ) -> Result<Target, Error> {
        Err(Error::Unavailable)
    }
}
/// 浏览器只可提交知识 CAS 和固定命令；证据与业务版本均在本次事务获取。
pub struct HumanCommand {
    pub id: Id,
    pub expected_head: u64,
    pub operation: Operation,
}
#[derive(Clone, Copy)]
pub struct HistoryRange {
    pub after: u64,
    pub through: Option<u64>,
    pub limit: u16,
}
/// 条目键仅用于定位；每一页都必须重新通过当前登记与许可核验。
#[derive(Clone, Debug)]
pub struct EntryRange {
    pub after: Option<Id>,
    pub limit: u16,
}
#[derive(Debug, serde::Serialize)]
pub struct EntryHead {
    pub entry: Id,
    pub head: u64,
}
#[derive(Debug, serde::Serialize)]
pub struct EntryPage {
    pub items: Vec<EntryHead>,
    pub next: Option<Id>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedSnapshot {
    pub snapshot: Snapshot,
    pub evidence_version: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct OperationWindow {
    pub start_us: i64,
    pub end_us: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationHistoryStatus {
    Unavailable,
    NotAuthorized,
    NoMatchingEvents,
    Available,
    Partial,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityOperation {
    Enqueue,
    Cancel,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct OperationEvent {
    pub reference: Id,
    pub action: QualityOperation,
    pub occurred_at_us: i64,
}
/// 仅目录试测命令审计；内部栅栏不序列化，不能进入 Assessment 或提供方输入。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct OperationHistory {
    pub status: OperationHistoryStatus,
    pub window: Option<OperationWindow>,
    pub events: Vec<OperationEvent>,
    #[serde(skip)]
    pub checked_rows: Vec<(i64, OperationEvent)>,
    #[serde(skip)]
    pub valid_until_us: Option<i64>,
}
impl OperationHistory {
    pub fn unavailable() -> Self {
        Self {
            status: OperationHistoryStatus::Unavailable,
            window: None,
            events: Vec::new(),
            checked_rows: Vec::new(),
            valid_until_us: None,
        }
    }
}
/// 注册 Agent 的身份验证不接受 Cookie；实现必须先锁登记主体、用途和实例授权。
/// 每次只能授予指定四段范围的 Hypothesis；认证材料应由适配器私有持有。
pub trait RegisteredAgent: Send + Sync {
    fn lock_proposer(
        &self,
        conn: &mut PgConnection,
        target: &Target,
        entry: &Id,
    ) -> impl Future<Output = Result<Id, Error>> + Send;
}
pub struct Unconfigured;
impl VerifiedEvidence for Unconfigured {
    async fn lock_snapshot(
        &self,
        _: &mut PgConnection,
        _: &Target,
        _: &EvidenceAccess,
    ) -> Result<VerifiedSnapshot, Error> {
        Err(Error::Unavailable)
    }
}
impl RegisteredAgent for Unconfigured {
    async fn lock_proposer(&self, _: &mut PgConnection, _: &Target, _: &Id) -> Result<Id, Error> {
        Err(Error::Forbidden)
    }
}
#[derive(Clone, Copy)]
pub enum Operation {
    Append(Change),
    Rollback { source: u64 },
}
pub struct Write {
    pub id: Id,
    pub target: Target,
    pub expected_head: u64,
    pub expected_business_version: u64,
    pub expected_evidence_version: u64,
    pub operation: Operation,
}
#[derive(Debug)]
pub struct Page {
    pub head: u64,
    pub through: u64,
    pub revisions: Vec<RevisionView>,
}
async fn finalize_history_disclosure(
    mut page: Page,
    proof: impl Future<Output = Result<bool, Error>>,
) -> Result<Page, Error> {
    // 无候选材料不再读来源；仅能删去详情，不能复活早先隐藏的修订。
    if page
        .revisions
        .iter()
        .any(|revision| revision.details.is_some())
        && !proof.await?
    {
        for revision in &mut page.revisions {
            revision.details = None;
        }
    }
    Ok(page)
}
/// 命令回执只确认提交版本，不包含证据、来源版本或派生结论。
#[derive(Debug, serde::Serialize)]
pub struct WriteReceipt {
    pub number: u64,
    pub business_version: u64,
}
/// 只有全部原始引用仍获披露许可时才返回 details；部分许可不泄露引用数量或结论。
#[derive(Debug, serde::Serialize)]
pub struct RevisionView {
    pub number: u64,
    pub business_version: u64,
    pub created_at: u64,
    pub details: Option<StoredRevision>,
}
#[derive(Debug, serde::Serialize)]
pub struct StoredRevision {
    pub revision: Revision,
    pub business_version: u64,
    pub evidence_version: u64,
    pub qualified_refs: Vec<EvidenceRef>,
}
pub struct KnowledgeStore<E = Unconfigured, C = DatabaseClock> {
    pool: PgPool,
    evidence: E,
    clock: C,
}
impl KnowledgeStore<Unconfigured> {
    pub fn unconfigured(pool: PgPool) -> Self {
        Self {
            pool,
            evidence: Unconfigured,
            clock: DatabaseClock,
        }
    }
}
impl<E: VerifiedEvidence> KnowledgeStore<E> {
    pub fn with_trusted_evidence(pool: PgPool, evidence: E) -> Self {
        Self {
            pool,
            evidence,
            clock: DatabaseClock,
        }
    }
}
impl<E: VerifiedEvidence, C: StoreClock> KnowledgeStore<E, C> {
    pub fn with_trusted_ports(pool: PgPool, evidence: E, clock: C) -> Self {
        Self {
            pool,
            evidence,
            clock,
        }
    }

    /// 单次受权读取。调用方须在响应者等待之后另开事务重读，不能沿用本次授权。
    pub async fn consultation(
        &self,
        identity: &RequestIdentity,
        enrollment: &impl KnowledgeEnrollment,
        selector: &Id,
    ) -> Result<(VerifiedSnapshot, u64), Error> {
        let (snapshot, _, now) = self
            .consultation_read(identity, enrollment, selector, false, None)
            .await?;
        Ok((snapshot, now))
    }
    /// 咨询附属历史共享现有事务。等待响应者后须以原窗口重读，不能沿用授权。
    pub async fn consultation_with_operations(
        &self,
        identity: &RequestIdentity,
        enrollment: &impl KnowledgeEnrollment,
        selector: &Id,
        window: Option<OperationWindow>,
    ) -> Result<(VerifiedSnapshot, OperationHistory, u64), Error> {
        self.consultation_read(identity, enrollment, selector, true, window)
            .await
    }
    async fn consultation_read(
        &self,
        identity: &RequestIdentity,
        enrollment: &impl KnowledgeEnrollment,
        selector: &Id,
        operations: bool,
        window: Option<OperationWindow>,
    ) -> Result<(VerifiedSnapshot, OperationHistory, u64), Error> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        configure(&mut tx).await?;
        if identity.lock(&mut tx).await.map_err(auth_error)?.role == Role::Agent {
            return Err(Error::Forbidden);
        }
        let target = enrollment.lock_target(&mut tx, identity, selector).await?;
        let principal = authorize(identity, &mut tx, &target, "read").await?;
        let access = EvidenceAccess {
            principal: Principal::Human(principal),
            purpose: EvidencePurpose::Consultation,
        };
        let mut verified = self
            .evidence
            .lock_consultation(&mut tx, &target, &access)
            .await?;
        if verified.snapshot.target != target || verified.evidence_version == 0 {
            return Err(Error::Forbidden);
        }
        verified
            .snapshot
            .evidence
            .sort_by(|a, b| a.reference.cmp(&b.reference));
        let history = if operations {
            let first = self
                .evidence
                .lock_consultation_operations(&mut tx, &target, &access, window)
                .await?;
            // 附属读取之后重核完整来源，再核新许可的真实时限；不沿用较早资格。
            let mut current = self
                .evidence
                .lock_consultation(&mut tx, &target, &access)
                .await?;
            current
                .snapshot
                .evidence
                .sort_by(|a, b| a.reference.cmp(&b.reference));
            if current != verified {
                return Err(Error::Conflict);
            }
            let last = self
                .evidence
                .lock_consultation_operations(&mut tx, &target, &access, first.window)
                .await?;
            if first != last {
                return Err(Error::Conflict);
            }
            last
        } else {
            OperationHistory::unavailable()
        };
        let now = self.clock.now(&mut tx).await?;
        evidence::assess(&verified.snapshot, now, Policy::default())?;
        if identity.lock(&mut tx).await.map_err(auth_error)?.role == Role::Agent {
            return Err(Error::Forbidden);
        }
        if enrollment.lock_target(&mut tx, identity, selector).await? != target {
            return Err(Error::Forbidden);
        }
        let current_principal = authorize(identity, &mut tx, &target, "read").await?;
        if access.principal != Principal::Human(current_principal) {
            return Err(Error::Forbidden);
        }
        require_consultation_disclosure(
            self.evidence
                .recheck_consultation(&mut tx, &target, &access),
        )
        .await?;
        // 基础最终证明也可能等待；附属截止必须在它之后按数据库时间判定。
        if let Some(until) = history.valid_until_us {
            let current: i64 = sqlx::query_scalar(
                "SELECT floor(extract(epoch FROM clock_timestamp())*1000000)::bigint",
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
            if current >= until {
                return Err(Error::Forbidden);
            }
        }
        tx.commit().await.map_err(db)?;
        Ok((verified, history, now))
    }
    /// 正式人类入口。目标登记、权限、证据、CAS 和审计共用同一短事务。
    pub async fn command_enrolled(
        &self,
        identity: &RequestIdentity,
        enrollment: &impl KnowledgeEnrollment,
        selector: &Id,
        command: HumanCommand,
    ) -> Result<WriteReceipt, Error> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        configure(&mut tx).await?;
        if identity.lock(&mut tx).await.map_err(auth_error)?.role == Role::Agent {
            return Err(Error::Forbidden);
        }
        let target = enrollment.lock_target(&mut tx, identity, selector).await?;
        self.write_locked(
            Some(identity),
            &Unconfigured,
            Write {
                id: command.id,
                target,
                expected_head: command.expected_head,
                expected_business_version: 0,
                expected_evidence_version: 0,
                operation: command.operation,
            },
            tx,
            Some((enrollment, selector)),
        )
        .await
    }
    pub async fn history_enrolled(
        &self,
        identity: &RequestIdentity,
        enrollment: &impl KnowledgeEnrollment,
        selector: &Id,
        id: &Id,
        range: HistoryRange,
    ) -> Result<Page, Error> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        configure(&mut tx).await?;
        if identity.lock(&mut tx).await.map_err(auth_error)?.role == Role::Agent {
            return Err(Error::Forbidden);
        }
        let target = enrollment.lock_target(&mut tx, identity, selector).await?;
        let (page, access) = self
            .history_locked(identity, id, &target, range, &mut tx)
            .await?;
        // 行锁不冻结有效期；沿初始锁序复核身份、原选择键登记及精确 Read。
        if identity.lock(&mut tx).await.map_err(auth_error)?.role == Role::Agent {
            return Err(Error::Forbidden);
        }
        if enrollment.lock_target(&mut tx, identity, selector).await? != target {
            return Err(Error::Forbidden);
        }
        let principal = authorize(identity, &mut tx, &target, "read").await?;
        if access.principal != Principal::Human(principal) {
            return Err(Error::Forbidden);
        }
        let page = finalize_history_disclosure(
            page,
            self.evidence
                .recheck_history_disclosure(&mut tx, &target, &access),
        )
        .await?;
        tx.commit().await.map_err(db)?;
        Ok(page)
    }
    /// 只披露精确授权范围的定位键和版本头；不读取来源、详情或刷新活动。
    pub async fn entries_enrolled(
        &self,
        identity: &RequestIdentity,
        enrollment: &impl KnowledgeEnrollment,
        selector: &Id,
        range: EntryRange,
    ) -> Result<EntryPage, Error> {
        if !(1..=10).contains(&range.limit) {
            return Err(Error::Invalid);
        }
        let mut tx = self.pool.begin().await.map_err(db)?;
        configure(&mut tx).await?;
        if identity.lock(&mut tx).await.map_err(auth_error)?.role == Role::Agent {
            return Err(Error::Forbidden);
        }
        let target = enrollment.lock_target(&mut tx, identity, selector).await?;
        validate_target(&target)?;
        authorize(identity, &mut tx, &target, "read").await?;
        // 游标存在性在授权之后核验，异范围与不存在一律返回相同错误。
        if let Some(after) = &range.after {
            let cursor: Option<String> = sqlx::query_scalar(
                "SELECT id FROM ops_knowledge_entries WHERE instance_id=$1 AND channel_id=$2 AND group_id=$3 AND model_id=$4 AND head>0 AND id COLLATE \"C\"=$5 FOR SHARE",
            )
            .bind(instance(&target)?)
            .bind(target.channel.as_str())
            .bind(target.group.as_str())
            .bind(target.model.as_str())
            .bind(after.as_str())
            .fetch_optional(&mut *tx).await.map_err(db)?;
            if cursor.is_none() {
                return Err(Error::Invalid);
            }
        }
        // 空字符串小于所有合法 Id；避免可空 OR 条件使 keyset 退化为范围扫描。
        let rows = sqlx::query(
            "SELECT id,head FROM ops_knowledge_entries WHERE instance_id=$1 AND channel_id=$2 AND group_id=$3 AND model_id=$4 AND head>0 AND id COLLATE \"C\">$5 ORDER BY id COLLATE \"C\" LIMIT $6 FOR SHARE",
        )
        .bind(instance(&target)?)
        .bind(target.channel.as_str())
        .bind(target.group.as_str())
        .bind(target.model.as_str())
        .bind(range.after.as_ref().map_or("", Id::as_str))
        .bind(i64::from(range.limit) + 1)
        .fetch_all(&mut *tx).await.map_err(db)?;
        let has_more = rows.len() > usize::from(range.limit);
        let items = rows
            .into_iter()
            .take(usize::from(range.limit))
            .map(|row| {
                let head: i64 = row.try_get("head").map_err(db)?;
                if head <= 0 {
                    return Err(Error::Unavailable);
                }
                Ok(EntryHead {
                    entry: Id::new(row.try_get::<&str, _>("id").map_err(db)?)?,
                    head: head as u64,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let next = if has_more {
            items.last().map(|item| item.entry.clone())
        } else {
            None
        };
        // 权限锁保持到提交；登记激活也可能到期，按原顺序重核全部当前资格。
        if identity.lock(&mut tx).await.map_err(auth_error)?.role == Role::Agent {
            return Err(Error::Forbidden);
        }
        if enrollment.lock_target(&mut tx, identity, selector).await? != target {
            return Err(Error::Forbidden);
        }
        authorize(identity, &mut tx, &target, "read").await?;
        tx.commit().await.map_err(db)?;
        Ok(EntryPage { items, next })
    }
    pub async fn write_human(
        &self,
        identity: &RequestIdentity,
        write: Write,
    ) -> Result<WriteReceipt, Error> {
        self.write(Some(identity), &Unconfigured, write).await
    }
    pub async fn propose_agent(
        &self,
        identity: &impl RegisteredAgent,
        write: Write,
    ) -> Result<WriteReceipt, Error> {
        if !agent_operation_allowed(write.operation) {
            return Err(Error::Forbidden);
        }
        self.write(None, identity, write).await
    }
    async fn write(
        &self,
        human: Option<&RequestIdentity>,
        agent: &impl RegisteredAgent,
        write: Write,
    ) -> Result<WriteReceipt, Error> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        configure(&mut tx).await?;
        self.write_locked(human, agent, write, tx, None::<(&Unconfigured, &Id)>)
            .await
    }
    async fn write_locked(
        &self,
        human: Option<&RequestIdentity>,
        agent: &impl RegisteredAgent,
        write: Write,
        mut tx: Transaction<'_, Postgres>,
        enrollment: Option<(&impl KnowledgeEnrollment, &Id)>,
    ) -> Result<WriteReceipt, Error> {
        Id::new(write.id.as_str())?;
        validate_target(&write.target)?;
        let expected = number(write.expected_head)?;
        if write.expected_head == 0 && matches!(write.operation, Operation::Rollback { .. }) {
            return Err(Error::Conflict);
        }
        let (_, operation) = operation_names(write.operation);
        let (actor, principal, kind) = if let Some(identity) = human {
            let principal =
                authorize_operation(identity, &mut tx, &write.target, write.operation).await?;
            (Actor::User(principal.clone()), principal, "human")
        } else {
            let principal = agent
                .lock_proposer(&mut tx, &write.target, &write.id)
                .await?;
            (
                Actor::Agent(AssistantRole::Operations),
                principal,
                "registered_agent",
            )
        };
        let source_access = EvidenceAccess {
            principal: if human.is_some() {
                Principal::Human(principal.clone())
            } else {
                Principal::RegisteredAgent(principal.clone())
            },
            purpose: if human.is_some() {
                EvidencePurpose::UseKnowledge(operation_kind(write.operation))
            } else {
                EvidencePurpose::KnowledgeHypothesisSourceUse
            },
        };
        let verified = self
            .evidence
            .lock_snapshot(&mut tx, &write.target, &source_access)
            .await?;
        if verified.snapshot.target != write.target {
            return Err(Error::Forbidden);
        }
        if enrollment.is_none()
            && (verified.snapshot.business_version != write.expected_business_version
                || verified.evidence_version != write.expected_evidence_version)
        {
            return Err(Error::Conflict);
        }
        number(verified.snapshot.business_version)?;
        if verified.evidence_version == 0 {
            return Err(Error::Invalid);
        }
        let evidence_version = number(verified.evidence_version)?;
        let now = self.clock.now(&mut tx).await?;
        evidence::assess(&verified.snapshot, now, Policy::default())?;
        sqlx::query("INSERT INTO ops_knowledge_entries(id,instance_id,channel_id,group_id,model_id) VALUES($1,$2,$3,$4,$5) ON CONFLICT(id) DO NOTHING")
            .bind(write.id.as_str()).bind(instance(&write.target)?).bind(write.target.channel.as_str()).bind(write.target.group.as_str()).bind(write.target.model.as_str()).execute(&mut *tx).await.map_err(db)?;
        let head = lock_head(&mut tx, &write.id, &write.target, true).await?;
        if head != write.expected_head {
            return Err(Error::Conflict);
        }
        let mut loaded = Vec::new();
        if head > 0 {
            loaded.push(load_revision(&mut tx, &write.id, head).await?.revision);
        }
        if let Operation::Rollback { source } = write.operation {
            if source == 0 || source > head {
                return Err(Error::Conflict);
            }
            if source != head {
                loaded.insert(0, load_revision(&mut tx, &write.id, source).await?.revision);
            }
            let refs = load_disclosure_refs(&mut tx, &write.id, source)
                .await?
                .ok_or(Error::Forbidden)?;
            if !self
                .evidence
                .lock_historical_use(&mut tx, &write.target, &source_access, &refs)
                .await?
            {
                return Err(Error::Forbidden);
            }
        }
        if let Some(identity) = human {
            authorize_operation(identity, &mut tx, &write.target, write.operation).await?;
        } else if agent
            .lock_proposer(&mut tx, &write.target, &write.id)
            .await?
            != principal
        {
            return Err(Error::Forbidden);
        }
        let final_snapshot = self
            .evidence
            .lock_snapshot(&mut tx, &write.target, &source_access)
            .await?;
        if final_snapshot.evidence_version != verified.evidence_version
            || final_snapshot.snapshot != verified.snapshot
        {
            return Err(Error::Conflict);
        }
        let final_now = self.clock.now(&mut tx).await?;
        if final_now < now {
            return Err(Error::Invalid);
        }
        let mut domain = Knowledge::restore(write.id.clone(), write.target.clone(), loaded, head);
        let reader = Frozen(verified.snapshot);
        let permits = TransactionGrant {
            actor: actor.clone(),
            target: write.target.clone(),
            permissions: domain_permissions(write.operation),
        };
        let access = Access {
            reader: &reader,
            authorizer: &permits,
            actor: &actor,
            now: final_now,
            policy: Policy::default(),
        };
        let revision = match write.operation {
            Operation::Append(change) => domain.append(write.expected_head, change, &access)?,
            Operation::Rollback { source } => {
                domain.rollback(write.expected_head, source, &access)?
            }
        }
        .clone();
        let qualified_refs: Vec<_> = if matches!(
            revision.change.status,
            Status::ObservedSupport | Status::Reviewed
        ) {
            revision
                .evidence
                .evidence
                .iter()
                .filter(|e| {
                    evidence::qualifies_for_lesson(
                        e,
                        &revision.evidence.evidence,
                        revision.change.lesson,
                        final_now,
                        Policy::default(),
                    )
                })
                .map(|e| e.reference.clone())
                .collect()
        } else {
            vec![]
        };
        let json = serde_json::to_value(&revision).map_err(|_| Error::Invalid)?;
        if serde_json::to_vec(&json).map_err(|_| Error::Invalid)?.len() > 60_000 {
            return Err(Error::Invalid);
        }
        sqlx::query("INSERT INTO ops_knowledge_revisions(entry_id,version,business_version,evidence_version,revision,qualified_refs,rollback_of) VALUES($1,$2,$3,$4,$5,$6,$7)")
            .bind(write.id.as_str()).bind(number(revision.number)?).bind(number(reader.0.business_version)?).bind(evidence_version).bind(json).bind(serde_json::to_value(&qualified_refs).map_err(|_| Error::Invalid)?).bind(revision.rollback_of.map(number).transpose()?).execute(&mut *tx).await.map_err(db)?;
        sqlx::query("INSERT INTO ops_knowledge_audit(entry_id,version,principal_kind,principal_ref,operation) VALUES($1,$2,$3,$4,$5)")
            .bind(write.id.as_str()).bind(number(revision.number)?).bind(kind).bind(principal.as_str()).bind(operation).execute(&mut *tx).await.map_err(db)?;
        let updated =
            sqlx::query("UPDATE ops_knowledge_entries SET head=head+1 WHERE id=$1 AND head=$2")
                .bind(write.id.as_str())
                .bind(expected)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        if updated.rows_affected() != 1 {
            return Err(Error::Conflict);
        }
        if human.is_none()
            && agent
                .lock_proposer(&mut tx, &write.target, &write.id)
                .await?
                != principal
        {
            return Err(Error::Forbidden);
        }
        if let Some(identity) = human {
            // 修订、审计、头的写入可能等待；最终门禁失败使这些写入及新条目全部回滚。
            let current = identity.lock(&mut tx).await.map_err(auth_error)?;
            if current.role == Role::Agent || Id::new(&current.id.to_string())? != principal {
                return Err(Error::Forbidden);
            }
            if let Some((enrollment, selector)) = enrollment
                && enrollment.lock_target(&mut tx, identity, selector).await? != write.target
            {
                return Err(Error::Forbidden);
            }
            if authorize_operation(identity, &mut tx, &write.target, write.operation).await?
                != principal
            {
                return Err(Error::Forbidden);
            }
            require_human_use(self.evidence.recheck_human_use(
                &mut tx,
                &write.target,
                &source_access,
            ))
            .await?;
            // 自然会话失效仍为 401；来源最终证明不能刷新或替代会话核验。
            let current = identity.lock(&mut tx).await.map_err(auth_error)?;
            if current.role == Role::Agent || Id::new(&current.id.to_string())? != principal {
                return Err(Error::Forbidden);
            }
            // 显式成功命令才计入活动；与知识修订、审计一起提交或回滚。
            // 会话从入口即持更新锁；活动更新不获取新资源锁，也不能代替上述资格核对。
            identity.activity(&mut tx).await.map_err(auth_error)?;
        }
        tx.commit().await.map_err(db)?;
        Ok(WriteReceipt {
            number: revision.number,
            business_version: reader.0.business_version,
        })
    }
    /// 读取锁定头后限量取历史；through 固定首个页面的边界，游标是修订号。
    pub async fn history(
        &self,
        identity: &RequestIdentity,
        id: &Id,
        target: &Target,
        after: u64,
        through: Option<u64>,
        limit: u16,
    ) -> Result<Page, Error> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        configure(&mut tx).await?;
        let (page, access) = self
            .history_locked(
                identity,
                id,
                target,
                HistoryRange {
                    after,
                    through,
                    limit,
                },
                &mut tx,
            )
            .await?;
        let principal = authorize(identity, &mut tx, target, "read").await?;
        if access.principal != Principal::Human(principal) {
            return Err(Error::Forbidden);
        }
        let page = finalize_history_disclosure(
            page,
            self.evidence
                .recheck_history_disclosure(&mut tx, target, &access),
        )
        .await?;
        tx.commit().await.map_err(db)?;
        Ok(page)
    }
    async fn history_locked(
        &self,
        identity: &RequestIdentity,
        id: &Id,
        target: &Target,
        range: HistoryRange,
        tx: &mut PgConnection,
    ) -> Result<(Page, EvidenceAccess), Error> {
        let HistoryRange {
            after,
            through,
            limit,
        } = range;
        if !(1..=100).contains(&limit) {
            return Err(Error::Invalid);
        }
        validate_target(target)?;
        let principal = authorize(identity, tx, target, "read").await?;
        let head = lock_head(tx, id, target, false).await?;
        let through = through.unwrap_or(head);
        if through > head || after > through {
            return Err(Error::Conflict);
        }
        let rows=sqlx::query("SELECT revision,business_version,evidence_version,qualified_refs FROM ops_knowledge_revisions WHERE entry_id=$1 AND version>$2 AND version<=$3 ORDER BY version LIMIT $4")
            .bind(id.as_str()).bind(number(after)?).bind(number(through)?).bind(i64::from(limit)).fetch_all(&mut *tx).await.map_err(db)?;
        let stored = rows
            .into_iter()
            .map(decode)
            .collect::<Result<Vec<_>, _>>()?;
        let access = EvidenceAccess {
            principal: Principal::Human(principal),
            purpose: EvidencePurpose::DiscloseHistory,
        };
        let mut revisions = Vec::with_capacity(stored.len());
        for archive in stored {
            let refs = load_disclosure_refs(tx, id, archive.revision.number).await?;
            let visible = match refs {
                Some(refs) => {
                    self.evidence
                        .lock_disclosure(tx, target, &access, &refs)
                        .await?
                }
                None => false,
            };
            revisions.push(RevisionView {
                number: archive.revision.number,
                business_version: archive.business_version,
                created_at: archive.revision.created_at,
                details: visible.then_some(archive),
            });
        }
        Ok((
            Page {
                head,
                through,
                revisions,
            },
            access,
        ))
    }
}
fn operation_kind(operation: Operation) -> OperationKind {
    match operation {
        Operation::Rollback { .. } => OperationKind::Rollback,
        Operation::Append(c) => match c.status {
            Status::Hypothesis => OperationKind::Hypothesis,
            Status::ObservedSupport => OperationKind::Edit,
            Status::Reviewed => OperationKind::Confirm,
            Status::NeedsCheck => OperationKind::Check,
            Status::Invalidated => OperationKind::Invalidate,
        },
    }
}
async fn require_human_use(proof: impl Future<Output = Result<bool, Error>>) -> Result<(), Error> {
    if proof.await? {
        Ok(())
    } else {
        Err(Error::Forbidden)
    }
}
fn domain_permissions(operation: Operation) -> Vec<Permission> {
    let mut permissions = vec![Permission::ExplainOperations];
    permissions.extend(match operation {
        Operation::Rollback { .. } => {
            vec![Permission::RollbackKnowledge, Permission::EditKnowledge]
        }
        Operation::Append(change) => vec![match change.status {
            Status::Hypothesis => Permission::SuggestKnowledge,
            Status::ObservedSupport => Permission::EditKnowledge,
            Status::Reviewed => Permission::ConfirmKnowledge,
            Status::Invalidated => Permission::InvalidateKnowledge,
            Status::NeedsCheck => Permission::ConfirmKnowledge,
        }],
    });
    permissions
}
fn operation_names(operation: Operation) -> (&'static str, &'static str) {
    match operation {
        Operation::Rollback { .. } => ("rollback", "rollback"),
        Operation::Append(c) => match c.status {
            Status::Hypothesis => ("denied", "hypothesis"),
            Status::ObservedSupport => ("edit", "edit"),
            Status::Reviewed => ("confirm", "confirm"),
            Status::Invalidated => ("invalidate", "invalidate"),
            Status::NeedsCheck => ("confirm", "check"),
        },
    }
}

fn agent_operation_allowed(operation: Operation) -> bool {
    matches!(
        operation,
        Operation::Append(Change {
            status: Status::Hypothesis,
            reason: crate::knowledge::Reason::AgentSuggestion,
            ..
        })
    )
}

#[cfg(test)]
mod agent_authority_tests {
    use super::*;

    #[test]
    fn agent_authority_is_limited_to_hypothesis_and_its_source_purpose_is_distinct() {
        assert!(agent_operation_allowed(Operation::Append(Change {
            lesson: crate::knowledge::Lesson::ReviewQuality,
            status: Status::Hypothesis,
            reason: crate::knowledge::Reason::AgentSuggestion,
        })));
        for operation in [
            Operation::Append(Change {
                lesson: crate::knowledge::Lesson::ReviewQuality,
                status: Status::ObservedSupport,
                reason: crate::knowledge::Reason::EvidenceUpdate,
            }),
            Operation::Append(Change {
                lesson: crate::knowledge::Lesson::ReviewQuality,
                status: Status::Reviewed,
                reason: crate::knowledge::Reason::UserConfirmation,
            }),
            Operation::Append(Change {
                lesson: crate::knowledge::Lesson::ReviewQuality,
                status: Status::Invalidated,
                reason: crate::knowledge::Reason::EvidenceExpired,
            }),
            Operation::Append(Change {
                lesson: crate::knowledge::Lesson::ReviewQuality,
                status: Status::Hypothesis,
                reason: crate::knowledge::Reason::EvidenceUpdate,
            }),
            Operation::Rollback { source: 1 },
        ] {
            assert!(!agent_operation_allowed(operation));
        }
        assert_eq!(
            EvidencePurpose::KnowledgeHypothesisSourceUse,
            EvidencePurpose::KnowledgeHypothesisSourceUse
        );
        assert_ne!(
            EvidencePurpose::KnowledgeHypothesisSourceUse,
            EvidencePurpose::DiscloseHistory
        );
        assert_ne!(
            EvidencePurpose::KnowledgeHypothesisSourceUse,
            EvidencePurpose::Consultation
        );
    }
}
async fn authorize(
    identity: &RequestIdentity,
    conn: &mut PgConnection,
    target: &Target,
    action: &str,
) -> Result<Id, Error> {
    let actor = identity.lock(conn).await.map_err(auth_error)?;
    if actor.role == Role::Agent {
        return Err(Error::Forbidden);
    }
    identity
        .instance(conn, instance(target)?, AccessPermission::Read)
        .await
        .map_err(auth_error)?;
    let granted: Option<bool>=sqlx::query_scalar("SELECT enabled AND expires_at>clock_timestamp() FROM ops_knowledge_grants WHERE actor_id=$1 AND instance_id=$2 AND channel_id=$3 AND group_id=$4 AND model_id=$5 AND action=$6 FOR SHARE")
        .bind(actor.id).bind(instance(target)?).bind(target.channel.as_str()).bind(target.group.as_str()).bind(target.model.as_str()).bind(action).fetch_optional(conn).await.map_err(db)?;
    if granted != Some(true) {
        return Err(Error::Forbidden);
    }
    Id::new(&actor.id.to_string())
}
/// Rollback uses both domain capabilities, acquired and rechecked in the same fixed order.
async fn authorize_operation(
    identity: &RequestIdentity,
    conn: &mut PgConnection,
    target: &Target,
    operation: Operation,
) -> Result<Id, Error> {
    match operation {
        Operation::Rollback { .. } => {
            let principal = authorize(identity, conn, target, "rollback").await?;
            let edit = authorize(identity, conn, target, "edit").await?;
            if principal != edit {
                return Err(Error::Forbidden);
            }
            Ok(principal)
        }
        _ => {
            let (grant, _) = operation_names(operation);
            authorize(identity, conn, target, grant).await
        }
    }
}
fn auth_error(error: api_manger_access::Error) -> Error {
    match error {
        api_manger_access::Error::Unauthenticated => Error::Unauthenticated,
        api_manger_access::Error::Unavailable => Error::Unavailable,
        _ => Error::Forbidden,
    }
}
async fn require_consultation_disclosure(
    proof: impl Future<Output = Result<bool, Error>>,
) -> Result<(), Error> {
    if proof.await? {
        Ok(())
    } else {
        Err(Error::Forbidden)
    }
}
fn db(_: sqlx::Error) -> Error {
    Error::Unavailable
}
fn number(n: u64) -> Result<i64, Error> {
    i64::try_from(n).map_err(|_| Error::Invalid)
}
fn instance(target: &Target) -> Result<i64, Error> {
    let n: i64 = target
        .instance
        .as_str()
        .parse()
        .map_err(|_| Error::Invalid)?;
    if n <= 0 || n.to_string() != target.instance.as_str() {
        return Err(Error::Invalid);
    }
    Ok(n)
}
fn validate_target(target: &Target) -> Result<(), Error> {
    instance(target)?;
    for id in [
        &target.instance,
        &target.channel,
        &target.group,
        &target.model,
    ] {
        Id::new(id.as_str())?;
    }
    Ok(())
}
async fn configure(conn: &mut PgConnection) -> Result<(), Error> {
    sqlx::query("SET LOCAL lock_timeout='3s'")
        .execute(&mut *conn)
        .await
        .map_err(db)?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(conn)
        .await
        .map_err(db)?;
    Ok(())
}
async fn clock(conn: &mut PgConnection) -> Result<u64, Error> {
    let n: i64 = sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
        .fetch_one(conn)
        .await
        .map_err(db)?;
    u64::try_from(n).map_err(|_| Error::Invalid)
}
async fn lock_head(
    conn: &mut PgConnection,
    id: &Id,
    target: &Target,
    write: bool,
) -> Result<u64, Error> {
    let query = if write {
        "SELECT instance_id,channel_id,group_id,model_id,head FROM ops_knowledge_entries WHERE id=$1 FOR UPDATE"
    } else {
        "SELECT instance_id,channel_id,group_id,model_id,head FROM ops_knowledge_entries WHERE id=$1 FOR SHARE"
    };
    let row = sqlx::query(query)
        .bind(id.as_str())
        .fetch_optional(conn)
        .await
        .map_err(db)?
        .ok_or(Error::NotFound)?;
    if row.try_get::<i64, _>("instance_id").map_err(db)? != instance(target)?
        || row.try_get::<String, _>("channel_id").map_err(db)? != target.channel.as_str()
        || row.try_get::<String, _>("group_id").map_err(db)? != target.group.as_str()
        || row.try_get::<String, _>("model_id").map_err(db)? != target.model.as_str()
    {
        return Err(Error::Forbidden);
    }
    u64::try_from(row.try_get::<i64, _>("head").map_err(db)?).map_err(|_| Error::Invalid)
}
async fn load_revision(
    conn: &mut PgConnection,
    id: &Id,
    version: u64,
) -> Result<StoredRevision, Error> {
    let row=sqlx::query("SELECT revision,business_version,evidence_version,qualified_refs FROM ops_knowledge_revisions WHERE entry_id=$1 AND version=$2")
        .bind(id.as_str()).bind(number(version)?).fetch_optional(conn).await.map_err(db)?.ok_or(Error::NotFound)?;
    decode(row)
}
/// Fixed bound and exact revision lookup preserve provenance; impossible or deep lineage is denied.
async fn load_disclosure_refs(
    conn: &mut PgConnection,
    id: &Id,
    version: u64,
) -> Result<Option<Vec<EvidenceRef>>, Error> {
    let mut cursor = Some(version);
    let mut visited = Vec::new();
    let mut refs = Vec::new();
    while let Some(version) = cursor {
        if visited.len() == 32 || visited.contains(&version) {
            return Ok(None);
        }
        visited.push(version);
        let revision = match load_revision(conn, id, version).await {
            Ok(archive) => archive.revision,
            Err(Error::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        refs.extend(
            revision
                .evidence
                .evidence
                .iter()
                .map(|item| item.reference.clone()),
        );
        cursor = revision.rollback_of;
    }
    refs.sort();
    refs.dedup();
    if refs.len() > 32 {
        return Ok(None);
    }
    Ok(Some(refs))
}
fn decode(row: sqlx::postgres::PgRow) -> Result<StoredRevision, Error> {
    Ok(StoredRevision {
        revision: serde_json::from_value(row.try_get("revision").map_err(db)?)
            .map_err(|_| Error::Unavailable)?,
        qualified_refs: serde_json::from_value(row.try_get("qualified_refs").map_err(db)?)
            .map_err(|_| Error::Unavailable)?,
        business_version: u64::try_from(row.try_get::<i64, _>("business_version").map_err(db)?)
            .map_err(|_| Error::Unavailable)?,
        evidence_version: u64::try_from(row.try_get::<i64, _>("evidence_version").map_err(db)?)
            .map_err(|_| Error::Unavailable)?,
    })
}
struct Frozen(Snapshot);
impl EvidenceRead for Frozen {
    fn read(&self, target: &Target) -> Result<Snapshot, Error> {
        if self.0.target != *target {
            return Err(Error::Forbidden);
        }
        Ok(self.0.clone())
    }
}
struct TransactionGrant {
    actor: Actor,
    target: Target,
    permissions: Vec<Permission>,
}
impl CommandAuthorizer for TransactionGrant {
    fn allows(&self, actor: &Actor, permission: Permission, target: &Target) -> bool {
        actor == &self.actor && target == &self.target && self.permissions.contains(&permission)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn consultation_final_proof_defaults_to_denial_and_preserves_storage_errors() {
        assert_eq!(
            require_consultation_disclosure(async { Ok(true) }).await,
            Ok(())
        );
        assert_eq!(
            require_consultation_disclosure(async { Ok(false) }).await,
            Err(Error::Forbidden)
        );
        assert_eq!(
            require_consultation_disclosure(async { Err(Error::Unavailable) }).await,
            Err(Error::Unavailable)
        );
        assert_eq!(
            require_consultation_disclosure(async { Err(Error::Unauthenticated) }).await,
            Err(Error::Unauthenticated)
        );
    }

    #[tokio::test]
    async fn human_use_final_denial_and_unavailability_never_allow_commit() {
        assert_eq!(require_human_use(async { Ok(true) }).await, Ok(()));
        assert_eq!(
            require_human_use(async { Ok(false) }).await,
            Err(Error::Forbidden)
        );
        assert_eq!(
            require_human_use(async { Err(Error::Unavailable) }).await,
            Err(Error::Unavailable)
        );
        assert_eq!(
            require_human_use(async { Err(Error::Unauthenticated) }).await,
            Err(Error::Unauthenticated)
        );
    }

    #[test]
    fn session_failure_is_not_an_authorization_denial() {
        assert_eq!(
            auth_error(api_manger_access::Error::Unauthenticated),
            Error::Unauthenticated
        );
        assert_eq!(
            auth_error(api_manger_access::Error::Forbidden),
            Error::Forbidden
        );
        assert_eq!(
            auth_error(api_manger_access::Error::Unavailable),
            Error::Unavailable
        );
    }
}

#[cfg(test)]
mod history_page_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn candidates() -> Page {
        Page {
            head: 4,
            through: 3,
            revisions: (1..=3)
                .map(|number| RevisionView {
                    number,
                    business_version: 7,
                    created_at: 100 + number,
                    details: (number < 3).then(|| StoredRevision {
                        revision: Revision {
                            number,
                            change: crate::knowledge::RevisionChange {
                                lesson: crate::knowledge::Lesson::ReviewQuality,
                                status: Status::Reviewed,
                                reason: crate::knowledge::Reason::UserConfirmation,
                            },
                            actor: Actor::User(Id::new("reader").unwrap()),
                            evidence: evidence::Assessment {
                                evidence: vec![],
                                flags: vec![evidence::Flag::Stale],
                            },
                            created_at: 100 + number,
                            rollback_of: None,
                        },
                        business_version: 7,
                        evidence_version: 8,
                        qualified_refs: vec![EvidenceRef {
                            id: Id::new("frozen-ref").unwrap(),
                            version: 9,
                        }],
                    }),
                })
                .collect(),
        }
    }

    #[tokio::test]
    async fn late_expiry_hides_even_the_earliest_visible_revision() {
        let now = AtomicU64::new(5);
        let until = 10;
        assert!(now.load(Ordering::SeqCst) < until);
        let page = candidates();
        assert!(page.revisions[0].details.is_some());
        // 模拟其它来源读取或最后授权阶段推进时间，早期候选不能沿用 true。
        now.store(until, Ordering::SeqCst);
        let page =
            finalize_history_disclosure(page, async { Ok(now.load(Ordering::SeqCst) < until) })
                .await
                .unwrap();
        assert_eq!((page.head, page.through), (4, 3));
        for (index, revision) in page.revisions.iter().enumerate() {
            assert_eq!(revision.number, index as u64 + 1);
            assert_eq!(revision.business_version, 7);
            assert_eq!(revision.created_at, 101 + index as u64);
            let value = serde_json::to_value(revision).unwrap();
            assert!(value["details"].is_null());
            assert_eq!(value.as_object().unwrap().len(), 4);
        }
    }

    #[tokio::test]
    async fn valid_final_proof_preserves_candidates_but_never_reveals_hidden_details() {
        let page = candidates();
        let before = serde_json::to_value(&page.revisions).unwrap();
        let page = finalize_history_disclosure(page, async { Ok(9 < 10) })
            .await
            .unwrap();
        assert_eq!((page.head, page.through), (4, 3));
        assert_eq!(serde_json::to_value(&page.revisions).unwrap(), before);
        assert!(page.revisions[2].details.is_none());
    }

    #[tokio::test]
    async fn empty_and_initially_hidden_pages_never_poll_source_proof() {
        for empty in [false, true] {
            let mut page = candidates();
            for revision in &mut page.revisions {
                revision.details = None;
            }
            if empty {
                page.revisions.clear();
            }
            let before = serde_json::to_value(&page.revisions).unwrap();
            let page = finalize_history_disclosure(page, async {
                panic!("无候选材料不得读取来源")
            })
            .await
            .unwrap();
            assert_eq!((page.head, page.through), (4, 3));
            assert_eq!(serde_json::to_value(&page.revisions).unwrap(), before);
        }
    }

    #[tokio::test]
    async fn unavailable_final_proof_is_an_error_not_an_authorized_page() {
        let result =
            finalize_history_disclosure(candidates(), async { Err(Error::Unavailable) }).await;
        assert_eq!(result.unwrap_err(), Error::Unavailable);
    }
}
