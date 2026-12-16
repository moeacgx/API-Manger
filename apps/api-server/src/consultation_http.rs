//! 同源人类运营咨询：没有命令、会话活动或对话持久化副作用。
use crate::{
    auth::AuthConfig,
    knowledge_http::identity,
    knowledge_quality::{CatalogQuality, consultation_targets},
};
use api_manger_access::authorization::RequestIdentity;
use api_manger_ops_assistant::{
    Error, Id,
    evidence::{self, Assessment, Flag, Policy, Source, Summary},
    preview::Action,
    store::{
        KnowledgeStore, OperationHistory, OperationHistoryStatus, OperationWindow, VerifiedSnapshot,
    },
};
use axum::{
    Extension, Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant},
};
type ConsultationRead = (VerifiedSnapshot, OperationHistory, u64);
type ResultFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;
trait Reader: Send + Sync {
    fn targets<'a>(
        &'a self,
        identity: &'a RequestIdentity,
        after: Option<&'a str>,
        limit: u16,
    ) -> ResultFuture<'a, Vec<(String, u64)>>;
    fn read<'a>(
        &'a self,
        identity: &'a RequestIdentity,
        selector: &'a Id,
        window: Option<OperationWindow>,
    ) -> ResultFuture<'a, ConsultationRead>;
}
struct Registered(PgPool);
impl Reader for Registered {
    fn targets<'a>(
        &'a self,
        identity: &'a RequestIdentity,
        after: Option<&'a str>,
        limit: u16,
    ) -> ResultFuture<'a, Vec<(String, u64)>> {
        Box::pin(consultation_targets(&self.0, identity, after, limit))
    }
    fn read<'a>(
        &'a self,
        identity: &'a RequestIdentity,
        selector: &'a Id,
        window: Option<OperationWindow>,
    ) -> ResultFuture<'a, ConsultationRead> {
        Box::pin(async move {
            KnowledgeStore::with_trusted_evidence(self.0.clone(), CatalogQuality)
                .consultation_with_operations(identity, &CatalogQuality, selector, window)
                .await
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Intent {
    Overview,
    Quality,
    Traffic,
    Cost,
    History,
    Routing,
    Intake,
    Cleanup,
}
/// 仅传固定意图和已许可的结构化事实，绝不传用户问题或其他会话文本。
#[derive(Clone, Debug, Serialize)]
pub struct ProviderInput {
    pub intent: Intent,
    pub business_version: u64,
    pub assessment: Assessment,
    pub max_output_bytes: usize,
}
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFailure {
    Disabled,
    Deadline,
    InvalidOutput,
    BudgetExceeded,
    Failed,
}
/// 受信进程内扩展点：无工具句柄、Cookie、网络/Shell或任意回调契约。
pub trait Provider: Send + Sync {
    fn respond(
        &self,
        input: ProviderInput,
    ) -> impl Future<Output = Result<Vec<u8>, ProviderFailure>> + Send;
}
trait Responder: Send + Sync {
    fn respond(
        &self,
        input: ProviderInput,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, ProviderFailure>> + Send + '_>>;
}
struct Adapter<P>(P);
impl<P: Provider> Responder for Adapter<P> {
    fn respond(
        &self,
        input: ProviderInput,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, ProviderFailure>> + Send + '_>> {
        Box::pin(self.0.respond(input))
    }
}
pub struct LocalResponder;
impl Provider for LocalResponder {
    async fn respond(&self, input: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
        serde_json::to_vec(&serde_json::json!({"intent":input.intent,"proposal":null}))
            .map_err(|_| ProviderFailure::Failed)
    }
}
#[derive(Clone)]
pub struct TrustedConsultation {
    reader: Arc<dyn Reader>,
    responder: Arc<dyn Responder>,
}
impl TrustedConsultation {
    pub fn registered_quality(pool: PgPool) -> Self {
        Self::with_provider(pool, LocalResponder)
    }
    /// 只由可信组合根选择实现；没有浏览器配置、Agent 或 Provider 注册接口。
    pub fn with_provider<P: Provider + 'static>(pool: PgPool, provider: P) -> Self {
        Self {
            reader: Arc::new(Registered(pool)),
            responder: Arc::new(Adapter(provider)),
        }
    }
    pub fn install(self, router: Router) -> Router {
        router.layer(Extension(self))
    }
}
pub(crate) fn router(auth: AuthConfig) -> Router {
    Router::new()
        .route("/api/v1/ops/targets", get(targets))
        .route("/api/v1/ops/consultation", post(turn))
        .with_state(auth)
}
fn response(status: StatusCode, value: impl Serialize) -> Response {
    match serde_json::to_vec(&value) {
        Ok(bytes) if bytes.len() <= 65536 => (
            status,
            [
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "no-store"),
                (header::VARY, "Cookie, Origin, Sec-Fetch-Site"),
            ],
            bytes,
        )
            .into_response(),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({"error":{"code":"unavailable"}})),
        )
            .into_response(),
    }
}
fn fail(e: Error) -> Response {
    let (status, code) = match e {
        Error::Unauthenticated => (StatusCode::UNAUTHORIZED, "unauthenticated"),
        Error::Forbidden | Error::NotFound => (StatusCode::FORBIDDEN, "forbidden"),
        Error::Invalid => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_input"),
        Error::Conflict => (StatusCode::CONFLICT, "context_changed"),
        Error::Expired => (StatusCode::CONFLICT, "expired"),
        Error::EvidenceInsufficient => (StatusCode::CONFLICT, "evidence_insufficient"),
        Error::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "consultation_unavailable"),
    };
    response(
        status,
        serde_json::json!({"error":{"code":code,"message":"咨询未完成，请刷新会话、可见目标及来源权限"}}),
    )
}
fn page(raw: Option<&str>) -> Result<(Option<String>, u16), Error> {
    let raw = raw.unwrap_or("");
    if raw.len() > 128 {
        return Err(Error::Invalid);
    }
    let (mut after, mut limit) = (None, None);
    for (k, v) in url::form_urlencoded::parse(raw.as_bytes()) {
        match k.as_ref() {
            "after" if after.is_none() && v.len() == 36 => {
                Id::new(&v)?;
                after = Some(v.into_owned());
            }
            "limit" if limit.is_none() => {
                let n: u16 = v.parse().map_err(|_| Error::Invalid)?;
                if !(1..=10).contains(&n) || n.to_string() != v {
                    return Err(Error::Invalid);
                }
                limit = Some(n);
            }
            _ => return Err(Error::Invalid),
        }
    }
    Ok((after, limit.unwrap_or(10)))
}
async fn targets(
    State(auth): State<AuthConfig>,
    assembly: Option<Extension<TrustedConsultation>>,
    request: Request,
) -> Response {
    let result=async {
        let who=identity(&auth,request.headers(),false)?;
        let Extension(service)=assembly.ok_or_else(||fail(Error::Unavailable))?;
        let(after,limit)=page(request.uri().query()).map_err(fail)?;
        if !to_bytes(request.into_body(),1).await.map_err(|_|fail(Error::Invalid))?.is_empty(){return Err(fail(Error::Invalid));}
        let mut items=service.reader.targets(&who,after.as_deref(),limit).await.map_err(fail)?;
        let more=items.len()>usize::from(limit);items.truncate(usize::from(limit));
        let next=if more {items.last().map(|v|v.0.clone())} else {None};
        Ok(response(StatusCode::OK,serde_json::json!({"targets":items.into_iter().map(|(selector,business_version)|serde_json::json!({"selector":selector,"business_version":business_version,"scope":"catalog_trial","label":"目录试测登记"})).collect::<Vec<_>>(),"next":next})))
    }.await;
    result.unwrap_or_else(|e| e)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    selector: Id,
    question: String,
    business_version: u64,
}
fn input(bytes: &[u8]) -> Result<Turn, Error> {
    let value: Turn = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
    if value.question.trim().is_empty()
        || value.question.chars().count() > 256
        || value.question.len() > 1024
        || value.question.chars().any(char::is_control)
        || value.business_version == 0
        || value.business_version > i64::MAX as u64
    {
        return Err(Error::Invalid);
    }
    Ok(value)
}
fn intent(question: &str) -> Intent {
    let q = question.to_lowercase();
    if q.contains("清理") || q.contains("cleanup") {
        Intent::Cleanup
    } else if q.contains("入库") || q.contains("intake") {
        Intent::Intake
    } else if q.contains("路由") || q.contains("routing") {
        Intent::Routing
    } else if q.contains("成本") || q.contains("利润") || q.contains("cost") {
        Intent::Cost
    } else if q.contains("流量") || q.contains("traffic") {
        Intent::Traffic
    } else if q.contains("历史") || q.contains("history") {
        Intent::History
    } else if q.contains("质量") || q.contains("试测") || q.contains("quality") {
        Intent::Quality
    } else {
        Intent::Overview
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposed {
    intent: Intent,
    proposal: Option<Action>,
}
fn proposed(bytes: &[u8], expected: Intent) -> Result<Option<Action>, ProviderFailure> {
    if bytes.len() > 2048 {
        return Err(ProviderFailure::BudgetExceeded);
    }
    let value: Proposed =
        serde_json::from_slice(bytes).map_err(|_| ProviderFailure::InvalidOutput)?;
    if value.intent != expected {
        return Err(ProviderFailure::InvalidOutput);
    }
    if let Some(action) = value.proposal
        && !matches!(
            (expected, action),
            (Intent::Routing, Action::ReviewRouting)
                | (Intent::Intake, Action::ReviewIntake)
                | (Intent::Cleanup, Action::ReviewCleanup)
        )
    {
        return Err(ProviderFailure::InvalidOutput);
    }
    Ok(value.proposal)
}
#[derive(Serialize)]
struct OperationHistoryView {
    scope: &'static str,
    downstream_status: &'static str,
    #[serde(flatten)]
    history: OperationHistory,
}
#[derive(Serialize)]
struct Answer {
    selector: Id,
    business_version: u64,
    evidence_version: u64,
    intent: Intent,
    status: &'static str,
    explanation: &'static str,
    assessment: Assessment,
    unavailable_sources: [&'static str; 3],
    preview: Option<()>,
    preview_reason: &'static str,
    provider_failure: Option<ProviderFailure>,
    model_explanation: Option<String>,
    operation_history: OperationHistoryView,
}
fn explanation(assessment: &Assessment, wanted: Intent) -> &'static str {
    if matches!(wanted, Intent::Cost | Intent::Traffic | Intent::History) {
        return "该来源尚未建立可核实的精确关联，不能从目录试测推断线上流量、利润或操作历史。";
    }
    if assessment.flags.contains(&Flag::Missing) {
        "当前没有可用证据，请人工核对来源登记。"
    } else if assessment.flags.contains(&Flag::Contradictory) {
        "同一口径的证据互相矛盾，需要人工复核。"
    } else if assessment.flags.contains(&Flag::Stale) {
        "证据已过时，仅供了解历史观察，不能批准操作。"
    } else if assessment.flags.contains(&Flag::LowCoverage) {
        "样本覆盖不足，暂不能形成充分支持的结论。"
    } else if assessment.flags.contains(&Flag::Simulated) {
        "包含模拟证据，不能作为真实业务判断依据。"
    } else if assessment.flags.iter().any(|f| {
        matches!(
            f,
            Flag::Unknown | Flag::TimeUnknown | Flag::UnverifiedSource
        )
    }) {
        "来源、结论或时效尚不明确，需要人工复核。"
    } else if assessment
        .evidence
        .iter()
        .any(|e| e.summary == Summary::Unavailable)
    {
        "已核实的目录试测中观察到不可用结果；请按各自时间窗与来源复核，不能推断线上渠道表现。"
    } else if assessment
        .evidence
        .iter()
        .any(|e| e.summary == Summary::Available)
    {
        "已核实的目录试测观察到可用结果，当前覆盖达到知识判据；这不证明线上流量、利润或下游渠道资格。"
    } else {
        "证据仅供结构化核对，尚不能作真实业务结论。"
    }
}
fn history_explanation(history: &OperationHistory) -> &'static str {
    match history.status {
        OperationHistoryStatus::Available => {
            "已核实本登记单作业在所示时间窗内的排队命令及可能的取消记录；重复排队审计合并，作业记录可能被阻断，不代表人为发起、实际出站、运行、完成或实测通过。下游路由、清理历史仍未接线。"
        }
        OperationHistoryStatus::Partial => {
            "目录试测命令审计在所示时间窗内仅部分覆盖：达到读取上限或缺少可靠排队审计；旧定时作业可能没有排队审计，不能推断完整作业创建历史、实际出站或实测结果。"
        }
        OperationHistoryStatus::NoMatchingEvents => {
            "已获准核对该登记作业在所示时间窗内的排队与取消审计，窗口内没有核实记录；不表示作业从未发生，旧定时作业可能没有可靠排队审计。"
        }
        OperationHistoryStatus::NotAuthorized => {
            "本次没有目录试测操作历史的独立披露许可，未读取审计，不能解释为空历史；下游操作历史仍未接线。"
        }
        OperationHistoryStatus::Unavailable => {
            "目录试测操作历史接点暂不可用，下游操作历史也尚未建立精确来源关系。"
        }
    }
}
#[cfg(test)]
async fn consult(
    service: &TrustedConsultation,
    who: &RequestIdentity,
    turn: Turn,
) -> Result<Answer, Error> {
    consult_with_model(service, who, turn, None).await
}
async fn consult_with_model(
    service: &TrustedConsultation,
    who: &RequestIdentity,
    turn: Turn,
    model: Option<&crate::agent_model_connection::TrustedModelConnection>,
) -> Result<Answer, Error> {
    let wanted = intent(&turn.question);
    // 问题只在本次分类中使用，不持久化，不传给响应者或回显。
    let selector = turn.selector;
    let fence = turn.business_version;
    drop(turn.question);
    let (first, first_history, now) = service.reader.read(who, &selector, None).await?;
    if first.snapshot.business_version != fence {
        return Err(Error::Conflict);
    }
    let assessment = evidence::assess(&first.snapshot, now, Policy::default())?;
    let model_result = match model {
        Some(model) => model.explain(who, wanted, &assessment).await,
        None => Ok((0, None)),
    };
    let proposed = match tokio::time::timeout(
        Duration::from_secs(1),
        service.responder.respond(ProviderInput {
            intent: wanted,
            business_version: fence,
            assessment,
            max_output_bytes: 2048,
        }),
    )
    .await
    {
        Ok(Ok(bytes)) => proposed(&bytes, wanted),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(ProviderFailure::Deadline),
    };
    // 响应者期间没有数据库事务；重新核验会话、当前授权、完整快照和版本。
    let checked = Instant::now();
    let (last, last_history, now) = service
        .reader
        .read(who, &selector, first_history.window)
        .await?;
    if first != last || first_history != last_history {
        return Err(Error::Conflict);
    }
    if let (Some(model), Ok((revision, _))) = (model, &model_result)
        && !model.unchanged(who, *revision).await
    {
        return Err(Error::Conflict);
    }
    let elapsed = checked
        .elapsed()
        .as_secs()
        .saturating_add(u64::from(checked.elapsed().subsec_nanos() > 0));
    if last_history
        .valid_until_us
        .is_some_and(|until| now.saturating_add(elapsed).saturating_mul(1_000_000) >= until as u64)
    {
        return Err(Error::Forbidden);
    }
    let assessment = evidence::assess(
        &last.snapshot,
        now.saturating_add(elapsed),
        Policy::default(),
    )?;
    // 当前正式登记只有目录作用域，且现有 grants 无独立预览动作许可。两者均不得凭空补齐。
    let reason = if last
        .snapshot
        .evidence
        .iter()
        .any(|e| e.source == Source::CatalogTrial)
    {
        "catalog_scope_not_downstream"
    } else {
        "independent_action_permission_unconfigured"
    };
    Ok(Answer {
        selector,
        business_version: fence,
        evidence_version: last.evidence_version,
        intent: wanted,
        status: if proposed.is_err() || model_result.is_err() {
            "manual_review"
        } else {
            "explained"
        },
        explanation: if wanted == Intent::History {
            history_explanation(&last_history)
        } else {
            explanation(&assessment, wanted)
        },
        assessment,
        unavailable_sources: [
            "production_traffic",
            "reconciled_finance",
            "operation_history",
        ],
        preview: None,
        preview_reason: reason,
        provider_failure: model_result
            .as_ref()
            .err()
            .copied()
            .or_else(|| proposed.err()),
        model_explanation: model_result.ok().and_then(|(_, text)| text),
        operation_history: OperationHistoryView {
            scope: "catalog_trial",
            downstream_status: "unavailable",
            history: last_history,
        },
    })
}
async fn turn(
    State(auth): State<AuthConfig>,
    assembly: Option<Extension<TrustedConsultation>>,
    model: Option<Extension<crate::agent_model_connection::TrustedModelConnection>>,
    request: Request,
) -> Response {
    let result = async {
        let who = identity(&auth, request.headers(), true)?;
        let Extension(service) = assembly.ok_or_else(|| fail(Error::Unavailable))?;
        if request.uri().query().is_some()
            || request
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.split(';').next())
                != Some("application/json")
        {
            return Err(fail(Error::Invalid));
        }
        let bytes = to_bytes(request.into_body(), 2048)
            .await
            .map_err(|_| fail(Error::Invalid))?;
        let turn = input(&bytes).map_err(fail)?;
        let answer = consult_with_model(
            &service,
            &who,
            turn,
            model.as_ref().map(|Extension(service)| service),
        )
        .await
        .map_err(fail)?;
        Ok(response(StatusCode::OK, answer))
    }
    .await;
    result.unwrap_or_else(|e| e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_manger_ops_assistant::{
        Target,
        evidence::{Evidence, EvidenceRef, Snapshot, Window},
    };
    use axum::{body::Body, http::Request};
    use std::sync::Mutex;
    use tower::ServiceExt;
    fn facts() -> VerifiedSnapshot {
        let target = Target {
            instance: Id::new("1").unwrap(),
            channel: Id::new("catalog-trial:test").unwrap(),
            group: Id::new("catalog-group:test").unwrap(),
            model: Id::new("catalog-model:test").unwrap(),
        };
        VerifiedSnapshot {
            evidence_version: 7,
            snapshot: Snapshot {
                target: target.clone(),
                business_version: 4,
                evidence: vec![Evidence {
                    reference: EvidenceRef {
                        id: Id::new("quality-round:7").unwrap(),
                        version: 4,
                    },
                    source: Source::CatalogTrial,
                    resource: target.channel.clone(),
                    scope: target,
                    window: Some(Window {
                        start: 900,
                        end: 1000,
                    }),
                    observed_at: Some(1000),
                    coverage: Some(20),
                    summary: Summary::Available,
                }],
            },
        }
    }
    struct Sequenced(Mutex<std::collections::VecDeque<Result<ConsultationRead, Error>>>);
    impl Reader for Sequenced {
        fn targets<'a>(
            &'a self,
            _: &'a RequestIdentity,
            _: Option<&'a str>,
            _: u16,
        ) -> ResultFuture<'a, Vec<(String, u64)>> {
            Box::pin(async { Ok(vec![]) })
        }
        fn read<'a>(
            &'a self,
            _: &'a RequestIdentity,
            _: &'a Id,
            _: Option<OperationWindow>,
        ) -> ResultFuture<'a, ConsultationRead> {
            Box::pin(async {
                self.0
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("每轮必须重读且不缓存授权")
            })
        }
    }
    struct ProposedBytes(&'static [u8]);
    impl Provider for ProposedBytes {
        async fn respond(&self, input: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
            let serialized = serde_json::to_string(&input).unwrap();
            assert!(!serialized.contains("private-question"));
            assert!(!serialized.contains("cookie"));
            Ok(self.0.to_vec())
        }
    }
    fn service(
        reads: Vec<Result<(VerifiedSnapshot, u64), Error>>,
        provider: impl Provider + 'static,
    ) -> TrustedConsultation {
        TrustedConsultation {
            reader: Arc::new(Sequenced(Mutex::new(
                reads
                    .into_iter()
                    .map(|r| r.map(|(s, n)| (s, OperationHistory::unavailable(), n)))
                    .collect(),
            ))),
            responder: Arc::new(Adapter(provider)),
        }
    }
    fn question() -> Turn {
        Turn {
            selector: Id::new("11111111-1111-4111-8111-111111111111").unwrap(),
            business_version: 4,
            question: "private-question 质量".into(),
        }
    }
    fn who() -> RequestIdentity {
        RequestIdentity::from_cookie(&"a".repeat(64)).unwrap()
    }
    fn operation_history() -> OperationHistory {
        OperationHistory {
            status: OperationHistoryStatus::Available,
            window: Some(OperationWindow {
                start_us: 1,
                end_us: 999_000_000,
            }),
            events: vec![api_manger_ops_assistant::store::OperationEvent {
                reference: Id::new("quality-operation:opaque").unwrap(),
                action: api_manger_ops_assistant::store::QualityOperation::Enqueue,
                occurred_at_us: 900_000_000,
            }],
            checked_rows: vec![],
            valid_until_us: Some(2_000_000_000),
        }
    }
    struct PrivateHistory;
    impl Provider for PrivateHistory {
        async fn respond(&self, input: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
            let serialized = serde_json::to_string(&input).unwrap();
            assert!(!serialized.contains("quality-operation"));
            assert!(!serialized.contains("operation_history"));
            LocalResponder.respond(input).await
        }
    }
    fn history_service(
        first: OperationHistory,
        last: OperationHistory,
        now: u64,
    ) -> TrustedConsultation {
        TrustedConsultation {
            reader: Arc::new(Sequenced(Mutex::new(
                vec![Ok((facts(), first, 1000)), Ok((facts(), last, now))].into(),
            ))),
            responder: Arc::new(Adapter(PrivateHistory)),
        }
    }
    #[tokio::test]
    async fn history_is_separate_bounded_and_never_provider_or_approval_input() {
        let s = history_service(operation_history(), operation_history(), 1000);
        let mut q = question();
        q.question = "操作历史".into();
        let a = consult(&s, &who(), q).await.unwrap();
        assert!(a.explanation.contains("重复"));
        assert!(a.preview.is_none());
        assert_eq!(a.assessment.evidence.len(), 1);
        let value = serde_json::to_value(a).unwrap();
        assert_eq!(
            value["operation_history"]["events"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(value["operation_history"].get("checked_rows").is_none());
        assert!(value["operation_history"].get("valid_until_us").is_none());
    }
    #[tokio::test]
    async fn withdrawal_changed_window_and_expiry_cannot_return_old_history() {
        let mut withdrawn = OperationHistory::unavailable();
        withdrawn.status = OperationHistoryStatus::NotAuthorized;
        let mut changed = operation_history();
        changed.window.as_mut().unwrap().end_us += 1;
        let mut replay = operation_history();
        replay.checked_rows.push((124, replay.events[0].clone()));
        for last in [withdrawn, changed, replay] {
            let s = history_service(operation_history(), last, 1000);
            assert!(matches!(
                consult(&s, &who(), question()).await,
                Err(Error::Conflict)
            ));
        }
        let s = history_service(operation_history(), operation_history(), 2000);
        assert!(matches!(
            consult(&s, &who(), question()).await,
            Err(Error::Forbidden)
        ));
    }
    #[test]
    fn unavailable_history_is_not_a_verified_empty_window() {
        let mut h = OperationHistory::unavailable();
        assert!(history_explanation(&h).contains("暂不可用"));
        h.status = OperationHistoryStatus::NotAuthorized;
        assert!(history_explanation(&h).contains("未读取"));
        assert!(h.window.is_none() && h.events.is_empty());
        h.status = OperationHistoryStatus::NoMatchingEvents;
        assert!(history_explanation(&h).contains("不表示"));
        assert!(history_explanation(&h).contains("窗口内没有核实记录"));
        assert!(!history_explanation(&h).contains("尚无此审计来源"));
        h.status = OperationHistoryStatus::Available;
        assert!(history_explanation(&h).contains("作业记录可能被阻断"));
        assert!(history_explanation(&h).contains("不代表人为发起、实际出站、运行、完成或实测通过"));
    }
    #[tokio::test]
    async fn checked_quality_explains_without_action_or_question_echo() {
        let service = service(
            vec![Ok((facts(), 1000)), Ok((facts(), 1000))],
            LocalResponder,
        );
        let answer = consult(&service, &who(), question()).await.unwrap();
        assert_eq!(answer.status, "explained");
        assert!(answer.preview.is_none());
        assert_eq!(answer.preview_reason, "catalog_scope_not_downstream");
        let json = serde_json::to_string(&answer).unwrap();
        assert!(!json.contains("private-question"));
        assert_eq!(answer.unavailable_sources.len(), 3);
    }
    #[tokio::test]
    async fn waiting_never_carries_authority_versions_or_freshness() {
        for err in [Error::Unauthenticated, Error::Forbidden, Error::Expired] {
            let s = service(vec![Ok((facts(), 1000)), Err(err)], LocalResponder);
            assert!(matches!(consult(&s,&who(),question()).await,Err(e) if e==err));
        }
        let mut changed = facts();
        changed.evidence_version += 1;
        let s = service(
            vec![Ok((facts(), 1000)), Ok((changed, 1000))],
            LocalResponder,
        );
        assert!(matches!(
            consult(&s, &who(), question()).await,
            Err(Error::Conflict)
        ));
        let s = service(
            vec![Ok((facts(), 1000)), Ok((facts(), 4601))],
            LocalResponder,
        );
        let answer = consult(&s, &who(), question()).await.unwrap();
        assert!(answer.assessment.flags.contains(&Flag::Stale));
        assert!(answer.preview.is_none());
    }
    #[tokio::test]
    async fn malformed_or_unapproved_provider_output_cannot_authorize_actions() {
        for bytes in [
            br#"{"intent":"quality","proposal":"delete_channel"}"#.as_slice(),
            br#"{"intent":"quality","proposal":null,"evidence":"forged"}"#,
            br#"{"intent":"routing","proposal":"review_routing"}"#,
        ] {
            let s = service(
                vec![Ok((facts(), 1000)), Ok((facts(), 1000))],
                ProposedBytes(bytes),
            );
            let a = consult(&s, &who(), question()).await.unwrap();
            assert_eq!(a.status, "manual_review");
            assert!(a.preview.is_none());
        }
        let s = service(
            vec![Ok((facts(), 1000)), Ok((facts(), 1000))],
            ProposedBytes(br#"{"intent":"routing","proposal":"review_routing"}"#),
        );
        let mut q = question();
        q.question = "路由".into();
        let a = consult(&s, &who(), q).await.unwrap();
        assert!(a.preview.is_none());
    }
    struct Disabled;
    impl Provider for Disabled {
        async fn respond(&self, _: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
            Err(ProviderFailure::Disabled)
        }
    }
    struct Slow;
    impl Provider for Slow {
        async fn respond(&self, _: ProviderInput) -> Result<Vec<u8>, ProviderFailure> {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Ok(vec![])
        }
    }
    #[tokio::test]
    async fn disabled_and_deadline_return_fixed_manual_review() {
        let s = service(vec![Ok((facts(), 1000)), Ok((facts(), 1000))], Disabled);
        assert!(matches!(
            consult(&s, &who(), question())
                .await
                .unwrap()
                .provider_failure,
            Some(ProviderFailure::Disabled)
        ));
        let s = service(vec![Ok((facts(), 1000)), Ok((facts(), 1000))], Slow);
        assert!(matches!(
            consult(&s, &who(), question())
                .await
                .unwrap()
                .provider_failure,
            Some(ProviderFailure::Deadline)
        ));
    }
    #[test]
    fn bounded_input_and_provider_allowlist_reject_authority_or_tools() {
        for extra in ["actor", "evidence", "credentials", "tool", "permission"] {
            let mut v =
                serde_json::json!({"selector":"target","question":"质量","business_version":4});
            v[extra] = serde_json::json!("injected");
            assert!(input(&serde_json::to_vec(&v).unwrap()).is_err());
        }
        assert!(page(Some("after=hidden&limit=100")).is_err());
        assert!(page(Some("limit=01")).is_err());
        assert!(page(Some("owner=1")).is_err());
        assert!(matches!(
            proposed(&vec![0; 2049], Intent::Quality),
            Err(ProviderFailure::BudgetExceeded)
        ));
        let mut f = facts();
        f.snapshot.evidence.clear();
        assert!(
            explanation(
                &evidence::assess(&f.snapshot, 1000, Policy::default()).unwrap(),
                Intent::Quality
            )
            .contains("没有")
        );
        f = facts();
        f.snapshot.evidence[0].coverage = Some(1);
        assert!(
            explanation(
                &evidence::assess(&f.snapshot, 1000, Policy::default()).unwrap(),
                Intent::Quality
            )
            .contains("不足")
        );
        let mut opposite = f.snapshot.evidence[0].clone();
        opposite.reference.id = Id::new("other").unwrap();
        opposite.summary = Summary::Unavailable;
        f.snapshot.evidence.push(opposite);
        assert!(
            explanation(
                &evidence::assess(&f.snapshot, 1000, Policy::default()).unwrap(),
                Intent::Quality
            )
            .contains("矛盾")
        );
    }
    #[tokio::test]
    async fn cookie_origin_default_off_and_fixed_http_errors() {
        let config = AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap();
        for (cookie, origin, installed, error, status) in [
            (
                None,
                Some("https://localhost"),
                false,
                Error::Forbidden,
                StatusCode::UNAUTHORIZED,
            ),
            (
                Some("bad"),
                Some("https://localhost"),
                false,
                Error::Forbidden,
                StatusCode::UNAUTHORIZED,
            ),
            (
                Some("valid"),
                None,
                false,
                Error::Forbidden,
                StatusCode::FORBIDDEN,
            ),
            (
                Some("valid"),
                Some("https://localhost"),
                false,
                Error::Forbidden,
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                Some("valid"),
                Some("https://localhost"),
                true,
                Error::Unauthenticated,
                StatusCode::UNAUTHORIZED,
            ),
            (
                Some("valid"),
                Some("https://localhost"),
                true,
                Error::Forbidden,
                StatusCode::FORBIDDEN,
            ),
        ] {
            let mut app = router(config.clone());
            if installed {
                app = service(vec![Err(error)], LocalResponder).install(app);
            }
            let mut req = Request::builder()
                .method("POST")
                .uri("/api/v1/ops/consultation")
                .header("content-type", "application/json");
            if let Some(c) = cookie {
                req = req.header(
                    "cookie",
                    format!(
                        "__Host-api_manger_session={}",
                        if c == "valid" {
                            "a".repeat(64)
                        } else {
                            c.into()
                        }
                    ),
                );
            }
            if let Some(o) = origin {
                req = req.header("origin", o);
            }
            let res = app
                .oneshot(
                    req.body(Body::from(
                        r#"{"selector":"target","question":"质量","business_version":4}"#,
                    ))
                    .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), status);
            assert_eq!(res.headers()["cache-control"], "no-store");
        }
    }
}

#[cfg(test)]
mod pagination_tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    struct Visible;
    impl Reader for Visible {
        fn targets<'a>(
            &'a self,
            _: &'a RequestIdentity,
            after: Option<&'a str>,
            _: u16,
        ) -> ResultFuture<'a, Vec<(String, u64)>> {
            Box::pin(async move {
                match after {
                    None => Ok(vec![
                        ("11111111-1111-4111-8111-111111111111".into(), 1),
                        ("33333333-3333-4333-8333-333333333333".into(), 1),
                    ]),
                    Some("11111111-1111-4111-8111-111111111111") => {
                        Ok(vec![("33333333-3333-4333-8333-333333333333".into(), 1)])
                    }
                    _ => Err(Error::Forbidden),
                }
            })
        }
        fn read<'a>(
            &'a self,
            _: &'a RequestIdentity,
            _: &'a Id,
            _: Option<OperationWindow>,
        ) -> ResultFuture<'a, ConsultationRead> {
            Box::pin(async { Err(Error::Forbidden) })
        }
    }
    #[tokio::test]
    async fn pagination_anchor_is_the_last_visible_item_and_withdrawal_is_fixed() {
        let auth = AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap();
        let app = TrustedConsultation {
            reader: Arc::new(Visible),
            responder: Arc::new(Adapter(LocalResponder)),
        }
        .install(router(auth));
        for (query, status, next) in [
            (
                "limit=1",
                StatusCode::OK,
                Some("11111111-1111-4111-8111-111111111111"),
            ),
            (
                "limit=1&after=11111111-1111-4111-8111-111111111111",
                StatusCode::OK,
                None,
            ),
            (
                "after=22222222-2222-4222-8222-222222222222",
                StatusCode::FORBIDDEN,
                None,
            ),
        ] {
            let res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/ops/targets?{query}"))
                        .header("origin", "https://localhost")
                        .header(
                            "cookie",
                            format!("__Host-api_manger_session={}", "a".repeat(64)),
                        )
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), status);
            let bytes = to_bytes(res.into_body(), 65536).await.unwrap();
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value["next"].as_str(), next);
            assert!(
                !String::from_utf8(bytes.to_vec())
                    .unwrap()
                    .contains("22222222")
            );
        }
    }
}
