//! 知识 HTTP 边界：默认关闭，显式安装受信登记和证据端口后才可处理人类命令。
use crate::auth::AuthConfig;
use api_manger_access::authorization::RequestIdentity;
use api_manger_ops_assistant::{
    Error, Id,
    evidence::{Assessment, EvidenceRef},
    knowledge::{Change, Lesson, Reason, RevisionChange, Status},
    store::*,
};
use axum::{
    Extension, Json, Router,
    body::to_bytes,
    extract::{Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::{future::Future, pin::Pin, sync::Arc};

type ResultFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;
trait Service: Send + Sync {
    fn entries<'a>(
        &'a self,
        identity: &'a RequestIdentity,
        selector: &'a Id,
        range: EntryRange,
    ) -> ResultFuture<'a, EntryPage>;
    fn read<'a>(
        &'a self,
        identity: &'a RequestIdentity,
        selector: &'a Id,
        id: &'a Id,
        range: HistoryRange,
    ) -> ResultFuture<'a, Page>;
    fn command<'a>(
        &'a self,
        identity: &'a RequestIdentity,
        selector: &'a Id,
        command: HumanCommand,
    ) -> ResultFuture<'a, WriteReceipt>;
}
struct Enrolled<E, N> {
    store: KnowledgeStore<E>,
    enrollment: N,
}
impl<E: VerifiedEvidence, N: KnowledgeEnrollment> Service for Enrolled<E, N> {
    fn entries<'a>(
        &'a self,
        identity: &'a RequestIdentity,
        selector: &'a Id,
        range: EntryRange,
    ) -> ResultFuture<'a, EntryPage> {
        Box::pin(
            self.store
                .entries_enrolled(identity, &self.enrollment, selector, range),
        )
    }
    fn read<'a>(
        &'a self,
        identity: &'a RequestIdentity,
        selector: &'a Id,
        id: &'a Id,
        range: HistoryRange,
    ) -> ResultFuture<'a, Page> {
        Box::pin(
            self.store
                .history_enrolled(identity, &self.enrollment, selector, id, range),
        )
    }
    fn command<'a>(
        &'a self,
        identity: &'a RequestIdentity,
        selector: &'a Id,
        command: HumanCommand,
    ) -> ResultFuture<'a, WriteReceipt> {
        Box::pin(
            self.store
                .command_enrolled(identity, &self.enrollment, selector, command),
        )
    }
}
/// 只能由进程组合根安装；不存在 HTTP grant、配置或 Agent Cookie 入口。
#[derive(Clone)]
pub struct TrustedKnowledge {
    service: Arc<dyn Service>,
    human_commands: bool,
}
impl TrustedKnowledge {
    pub fn new<E: VerifiedEvidence + 'static, N: KnowledgeEnrollment + 'static>(
        pool: sqlx::PgPool,
        evidence: E,
        enrollment: N,
    ) -> Self {
        Self {
            service: Arc::new(Enrolled {
                store: KnowledgeStore::with_trusted_evidence(pool, evidence),
                enrollment,
            }),
            human_commands: true,
        }
    }
    /// 安装方只能收紧为只读；不改变登记、来源许可或会话。
    pub fn read_only(mut self) -> Self {
        self.human_commands = false;
        self
    }
    /// 加到现有完整候选路由上，不替换已有业务路由或中间件。
    pub fn install(self, router: Router) -> Router {
        router.layer(Extension(self))
    }
}
pub(crate) fn router(auth: AuthConfig) -> Router {
    Router::new()
        .route("/api/v1/ops/knowledge/{selector}/entries", get(entries))
        .route(
            "/api/v1/ops/knowledge/{selector}/{entry}/history",
            get(history),
        )
        .route(
            "/api/v1/ops/knowledge/{selector}/{entry}/revisions",
            post(append),
        )
        .route(
            "/api/v1/ops/knowledge/{selector}/{entry}/rollback",
            post(rollback),
        )
        .method_not_allowed_fallback(|| async {
            fail(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed")
        })
        .with_state(auth)
}
fn fail(status: StatusCode, code: &'static str) -> Response {
    finish(
        (
            status,
            Json(serde_json::json!({"error":{"code":code,"message":"知识操作未完成，请核对会话、权限、登记或版本"}})),
        )
            .into_response(),
    )
}
fn error(e: Error) -> Response {
    let (status, code) = match e {
        Error::Unauthenticated => (StatusCode::UNAUTHORIZED, "unauthenticated"),
        Error::Invalid => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_input"),
        Error::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
        Error::NotFound => (StatusCode::NOT_FOUND, "not_found"),
        Error::Conflict => (StatusCode::CONFLICT, "version_conflict"),
        Error::Expired => (StatusCode::CONFLICT, "expired"),
        Error::EvidenceInsufficient => (StatusCode::CONFLICT, "evidence_insufficient"),
        Error::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "knowledge_unavailable"),
    };
    fail(status, code)
}
fn finish(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::VARY,
        HeaderValue::from_static("Cookie, Origin, Sec-Fetch-Site"),
    );
    response
}
fn json(value: impl Serialize) -> Response {
    match serde_json::to_vec(&value) {
        Ok(bytes) if bytes.len() <= 262144 => {
            finish(([(header::CONTENT_TYPE, "application/json")], bytes).into_response())
        }
        _ => error(Error::Unavailable),
    }
}
pub(crate) fn identity(
    auth: &AuthConfig,
    headers: &HeaderMap,
    write: bool,
) -> Result<RequestIdentity, Response> {
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(fail(StatusCode::UNAUTHORIZED, "unauthenticated"));
    }
    if write {
        auth.check_read_origin(headers)
            .and_then(|()| auth.check_origin(headers))
    } else {
        auth.check_read_origin(headers)
    }
    .map_err(|_| fail(StatusCode::FORBIDDEN, "forbidden"))?;
    let token = auth
        .session(headers)
        .map_err(|_| fail(StatusCode::UNAUTHORIZED, "unauthenticated"))?;
    RequestIdentity::from_cookie(&token)
        .map_err(|_| fail(StatusCode::UNAUTHORIZED, "unauthenticated"))
}
fn range(raw: Option<&str>) -> Result<HistoryRange, Error> {
    let raw = raw.unwrap_or("");
    if raw.len() > 256 {
        return Err(Error::Invalid);
    }
    let (mut after, mut through, mut limit) = (None, None, None);
    for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        let n = value.parse::<u64>().map_err(|_| Error::Invalid)?;
        if n > i64::MAX as u64 || n.to_string() != value {
            return Err(Error::Invalid);
        }
        match key.as_ref() {
            "after" if after.is_none() => after = Some(n),
            "through" if through.is_none() => through = Some(n),
            "limit" if limit.is_none() && (1..=10).contains(&n) => limit = Some(n as u16),
            _ => return Err(Error::Invalid),
        }
    }
    let after = after.unwrap_or(0);
    // 后续页必须携带首次返回的固定 through，避免游标跨快照漂移。
    if after > 0 && through.is_none() {
        return Err(Error::Invalid);
    }
    Ok(HistoryRange {
        after,
        through,
        limit: limit.unwrap_or(10),
    })
}
fn entry_range(raw: Option<&str>) -> Result<EntryRange, Error> {
    let raw = raw.unwrap_or("");
    // 96 字节 Id 的全百分号编码加两个固定参数仍在此界限内。
    if raw.len() > 320 {
        return Err(Error::Invalid);
    }
    let (mut after, mut limit) = (None, None);
    if !raw.is_empty() {
        for pair in raw.split('&') {
            let (key, value) = pair.split_once('=').ok_or(Error::Invalid)?;
            match key {
                "limit" if limit.is_none() => {
                    let n = value.parse::<u16>().map_err(|_| Error::Invalid)?;
                    if !(1..=10).contains(&n) || n.to_string() != value {
                        return Err(Error::Invalid);
                    }
                    limit = Some(n);
                }
                "after" if after.is_none() => {
                    // 表单解码默认宽容，先拒绝截断、非法十六进制和加号替换。
                    let mut bytes = value.bytes();
                    while let Some(byte) = bytes.next() {
                        if byte == b'+'
                            || (byte == b'%'
                                && !(bytes.next().is_some_and(|b| b.is_ascii_hexdigit())
                                    && bytes.next().is_some_and(|b| b.is_ascii_hexdigit())))
                        {
                            return Err(Error::Invalid);
                        }
                    }
                    let (_, decoded) = url::form_urlencoded::parse(pair.as_bytes())
                        .next()
                        .ok_or(Error::Invalid)?;
                    // Id 只允许有界 ASCII，非法 UTF-8 替换字符与二次编码均被拒绝。
                    after = Some(Id::new(&decoded)?);
                }
                _ => return Err(Error::Invalid),
            }
        }
    }
    Ok(EntryRange {
        after,
        limit: limit.unwrap_or(10),
    })
}

async fn entries(
    State(auth): State<AuthConfig>,
    assembly: Option<Extension<TrustedKnowledge>>,
    path: Result<Path<String>, axum::extract::rejection::PathRejection>,
    request: Request,
) -> Response {
    let result = async {
        let identity = identity(&auth, request.headers(), false)?;
        let Extension(assembly) = assembly
            .ok_or_else(|| fail(StatusCode::SERVICE_UNAVAILABLE, "knowledge_not_configured"))?;
        let Path(selector) = path.map_err(|_| error(Error::Invalid))?;
        let selector = Id::new(&selector).map_err(error)?;
        let range = entry_range(request.uri().query()).map_err(error)?;
        if !to_bytes(request.into_body(), 1)
            .await
            .map_err(|_| error(Error::Invalid))?
            .is_empty()
        {
            return Err(error(Error::Invalid));
        }
        let page = assembly
            .service
            .entries(&identity, &selector, range)
            .await
            .map_err(error)?;
        Ok(json(page))
    }
    .await;
    result.unwrap_or_else(|e| e)
}
#[derive(Serialize)]
struct HistoryDto {
    head: u64,
    through: u64,
    revisions: Vec<RevisionDto>,
}
#[derive(Serialize)]
struct RevisionDto {
    number: u64,
    business_version: u64,
    created_at: u64,
    details: Option<DetailsDto>,
}
#[derive(Serialize)]
struct DetailsDto {
    change: RevisionChange,
    rollback_of: Option<u64>,
    evidence_version: u64,
    evidence: Assessment,
    qualified_refs: Vec<EvidenceRef>,
}
impl From<Page> for HistoryDto {
    fn from(page: Page) -> Self {
        Self {
            head: page.head,
            through: page.through,
            revisions: page
                .revisions
                .into_iter()
                .map(|view| RevisionDto {
                    number: view.number,
                    business_version: view.business_version,
                    created_at: view.created_at,
                    details: view.details.map(|archive| DetailsDto {
                        change: archive.revision.change,
                        rollback_of: archive.revision.rollback_of,
                        evidence_version: archive.evidence_version,
                        evidence: archive.revision.evidence,
                        qualified_refs: archive.qualified_refs,
                    }),
                })
                .collect(),
        }
    }
}
async fn history(
    State(auth): State<AuthConfig>,
    assembly: Option<Extension<TrustedKnowledge>>,
    path: Result<Path<(String, String)>, axum::extract::rejection::PathRejection>,
    request: Request,
) -> Response {
    let result = async {
        let identity = identity(&auth, request.headers(), false)?;
        let Extension(assembly) = assembly
            .ok_or_else(|| fail(StatusCode::SERVICE_UNAVAILABLE, "knowledge_not_configured"))?;
        let Path((selector, id)) = path.map_err(|_| error(Error::Invalid))?;
        let selector = Id::new(&selector).map_err(error)?;
        let id = Id::new(&id).map_err(error)?;
        let range = range(request.uri().query()).map_err(error)?;
        if !to_bytes(request.into_body(), 1)
            .await
            .map_err(|_| error(Error::Invalid))?
            .is_empty()
        {
            return Err(error(Error::Invalid));
        }
        let page = assembly
            .service
            .read(&identity, &selector, &id, range)
            .await
            .map_err(error)?;
        Ok(json(HistoryDto::from(page)))
    }
    .await;
    result.unwrap_or_else(|e| e)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Append {
    expected_head: u64,
    lesson: Lesson,
    status: Status,
    reason: Reason,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rollback {
    expected_head: u64,
    source: u64,
}
fn command(bytes: &[u8], id: Id, is_rollback: bool) -> Result<HumanCommand, Error> {
    let (expected_head, operation) = if is_rollback {
        let body: Rollback = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
        if body.source == 0 || body.source > body.expected_head {
            return Err(Error::Invalid);
        }
        (
            body.expected_head,
            Operation::Rollback {
                source: body.source,
            },
        )
    } else {
        let body: Append = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
        if body.status == Status::Hypothesis
            || matches!(body.reason, Reason::AgentSuggestion | Reason::Rollback)
        {
            return Err(Error::Forbidden);
        }
        (
            body.expected_head,
            Operation::Append(Change {
                lesson: body.lesson,
                status: body.status,
                reason: body.reason,
            }),
        )
    };
    if expected_head > i64::MAX as u64 {
        return Err(Error::Invalid);
    }
    Ok(HumanCommand {
        id,
        expected_head,
        operation,
    })
}
async fn mutate(
    auth: AuthConfig,
    assembly: Option<Extension<TrustedKnowledge>>,
    path: Result<Path<(String, String)>, axum::extract::rejection::PathRejection>,
    request: Request,
    is_rollback: bool,
) -> Response {
    let result = async {
        let identity = identity(&auth, request.headers(), true)?;
        let Extension(assembly) = assembly
            .ok_or_else(|| fail(StatusCode::SERVICE_UNAVAILABLE, "knowledge_not_configured"))?;
        // Cookie/Origin 边界之后，命令正文和事务端口之前固定拒绝。
        if !assembly.human_commands {
            return Err(fail(
                StatusCode::SERVICE_UNAVAILABLE,
                "knowledge_not_configured",
            ));
        }
        let Path((selector, id)) = path.map_err(|_| error(Error::Invalid))?;
        let selector = Id::new(&selector).map_err(error)?;
        let id = Id::new(&id).map_err(error)?;
        if request.uri().query().is_some() {
            return Err(error(Error::Invalid));
        }
        let content_type = request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next());
        if content_type != Some("application/json") {
            return Err(fail(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "invalid_content_type",
            ));
        }
        let bytes = to_bytes(request.into_body(), 2048)
            .await
            .map_err(|_| fail(StatusCode::PAYLOAD_TOO_LARGE, "request_too_large"))?;
        let command = command(&bytes, id, is_rollback).map_err(error)?;
        let receipt = assembly
            .service
            .command(&identity, &selector, command)
            .await
            .map_err(error)?;
        Ok(json(receipt))
    }
    .await;
    result.unwrap_or_else(|e| e)
}
async fn append(
    State(auth): State<AuthConfig>,
    assembly: Option<Extension<TrustedKnowledge>>,
    path: Result<Path<(String, String)>, axum::extract::rejection::PathRejection>,
    request: Request,
) -> Response {
    mutate(auth, assembly, path, request, false).await
}
async fn rollback(
    State(auth): State<AuthConfig>,
    assembly: Option<Extension<TrustedKnowledge>>,
    path: Result<Path<(String, String)>, axum::extract::rejection::PathRejection>,
    request: Request,
) -> Response {
    mutate(auth, assembly, path, request, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct ReadOnlyProbe {
        entries: std::sync::atomic::AtomicUsize,
        history: std::sync::atomic::AtomicUsize,
    }
    impl Service for ReadOnlyProbe {
        fn entries<'a>(
            &'a self,
            _: &'a RequestIdentity,
            _: &'a Id,
            _: EntryRange,
        ) -> ResultFuture<'a, EntryPage> {
            self.entries
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async {
                Ok(EntryPage {
                    items: vec![],
                    next: None,
                })
            })
        }
        fn read<'a>(
            &'a self,
            _: &'a RequestIdentity,
            _: &'a Id,
            _: &'a Id,
            _: HistoryRange,
        ) -> ResultFuture<'a, Page> {
            self.history
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async {
                Ok(Page {
                    head: 0,
                    through: 0,
                    revisions: vec![],
                })
            })
        }
        fn command<'a>(
            &'a self,
            _: &'a RequestIdentity,
            _: &'a Id,
            _: HumanCommand,
        ) -> ResultFuture<'a, WriteReceipt> {
            panic!("只读装配不得触达命令端口或会话刷新事务")
        }
    }

    #[tokio::test]
    async fn read_only_routes_call_reads_but_never_poll_command_body_or_port() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;
        let auth = AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap();
        let probe = Arc::new(ReadOnlyProbe::default());
        let app = TrustedKnowledge {
            service: probe.clone(),
            human_commands: true,
        }
        .read_only()
        .install(router(auth));
        for (method, path) in [
            ("GET", "entries"),
            ("GET", "entry/history"),
            ("POST", "entry/revisions"),
            ("POST", "entry/rollback"),
        ] {
            for (cookie, origin, expected) in [
                (
                    false,
                    Some("https://elsewhere.invalid"),
                    StatusCode::FORBIDDEN,
                ),
                (false, Some("https://localhost"), StatusCode::UNAUTHORIZED),
                (
                    true,
                    Some("https://elsewhere.invalid"),
                    StatusCode::FORBIDDEN,
                ),
                (true, None, StatusCode::FORBIDDEN),
                (
                    true,
                    Some("https://localhost"),
                    if method == "GET" {
                        StatusCode::OK
                    } else {
                        StatusCode::SERVICE_UNAVAILABLE
                    },
                ),
            ] {
                let mut request = Request::builder()
                    .method(method)
                    .uri(format!("/api/v1/ops/knowledge/target/{path}"));
                if cookie {
                    request = request.header(
                        "cookie",
                        format!("__Host-api_manger_session={}", "a".repeat(64)),
                    );
                }
                if let Some(origin) = origin {
                    request = request.header("origin", origin);
                }
                let body = if method == "GET" {
                    Body::empty()
                } else {
                    Body::from_stream(futures_util::stream::once(std::future::poll_fn(
                        |_| -> std::task::Poll<Result<&'static str, std::io::Error>> {
                            panic!("命令正文不得被读取")
                        },
                    )))
                };
                let response = app
                    .clone()
                    .oneshot(request.body(body).unwrap())
                    .await
                    .unwrap();
                assert_eq!(response.status(), expected);
                assert_eq!(response.headers()["cache-control"], "no-store");
                assert_eq!(response.headers()["vary"], "Cookie, Origin, Sec-Fetch-Site");
                assert!(response.headers().get("set-cookie").is_none());
            }
        }
        assert_eq!(probe.entries.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(probe.history.load(std::sync::atomic::Ordering::SeqCst), 1);
        for action in ["revisions", "rollback"] {
            for body in [
                r#"{"expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"}"#,
                r#"{"expected_head":1,"source":1}"#,
                "{",
                "",
                &"x".repeat(4096),
            ] {
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method("POST")
                            .uri(format!("/api/v1/ops/knowledge/target/entry/{action}"))
                            .header("origin", "https://localhost")
                            .header(
                                "cookie",
                                format!("__Host-api_manger_session={}", "a".repeat(64)),
                            )
                            .header("content-type", "application/json")
                            .body(Body::from(body.to_owned()))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
                let body: serde_json::Value =
                    serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap())
                        .unwrap();
                assert_eq!(body["error"]["code"], "knowledge_not_configured");
            }
        }
    }

    #[test]
    fn entry_query_is_bounded_canonical_and_uses_knowledge_ids() {
        assert_eq!(entry_range(None).unwrap().limit, 10);
        assert!(entry_range(Some("")).unwrap().after.is_none());
        for limit in 1..=10 {
            assert_eq!(
                entry_range(Some(&format!("limit={limit}"))).unwrap().limit,
                limit
            );
        }
        let range = entry_range(Some("after=A%3Az_9-&limit=1")).unwrap();
        assert_eq!(range.after.unwrap().as_str(), "A:z_9-");
        assert_eq!(range.limit, 1);
        assert!(entry_range(Some(&format!("after={}", "%61".repeat(96)))).is_ok());
        for query in [
            "limit=0",
            "limit=11",
            "limit=01",
            "limit=+1",
            "limit=-1",
            "limit=1.0",
            "limit=%31",
            "limit=65536",
            "limit=1&limit=2",
            "limit=",
            "limit",
            "after=",
            "after=a&after=b",
            "after=a&%61fter=b",
            "after=%",
            "after=%2",
            "after=%GG",
            "after=%FF",
            "after=%C0%AF",
            "after=%00",
            "after=a+b",
            "after=%252F",
            "after=%2F",
            "after=a=b",
            "after=中文",
            "limit=1&",
            "&limit=1",
            "through=1",
            "instance=1",
            "target=a",
            "evidence=true",
        ] {
            assert!(
                matches!(entry_range(Some(query)), Err(Error::Invalid)),
                "{query}"
            );
        }
        for query in [format!("after={}", "a".repeat(97)), "x".repeat(321)] {
            assert!(matches!(entry_range(Some(&query)), Err(Error::Invalid)));
        }
    }

    struct IndexFixture;
    impl Service for IndexFixture {
        fn entries<'a>(
            &'a self,
            _: &'a RequestIdentity,
            selector: &'a Id,
            range: EntryRange,
        ) -> ResultFuture<'a, EntryPage> {
            Box::pin(async move {
                assert_eq!(range.limit, 10);
                assert!(range.after.is_none());
                Ok(if selector.as_str() == "empty" {
                    EntryPage {
                        items: vec![],
                        next: None,
                    }
                } else {
                    EntryPage {
                        items: vec![EntryHead {
                            entry: Id::new("A:1").unwrap(),
                            head: 2,
                        }],
                        next: Some(Id::new("A:1").unwrap()),
                    }
                })
            })
        }
        fn read<'a>(
            &'a self,
            _: &'a RequestIdentity,
            _: &'a Id,
            _: &'a Id,
            _: HistoryRange,
        ) -> ResultFuture<'a, Page> {
            Box::pin(async { panic!("列表不得进入历史端口") })
        }
        fn command<'a>(
            &'a self,
            _: &'a RequestIdentity,
            _: &'a Id,
            _: HumanCommand,
        ) -> ResultFuture<'a, WriteReceipt> {
            Box::pin(async { panic!("列表不得进入命令端口") })
        }
    }

    #[tokio::test]
    async fn entry_response_is_exact_and_empty_is_a_success() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;
        let auth = AuthConfig::parse(
            "https://localhost",
            false,
            "127.0.0.1:8080".parse().unwrap(),
        )
        .unwrap();
        let app = router(auth).layer(Extension(TrustedKnowledge {
            service: Arc::new(IndexFixture),
            human_commands: true,
        }));
        for (selector, expected) in [
            ("empty", serde_json::json!({"items":[],"next":null})),
            (
                "target",
                serde_json::json!({"items":[{"entry":"A:1","head":2}],"next":"A:1"}),
            ),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/ops/knowledge/{selector}/entries"))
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
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()["cache-control"], "no-store");
            assert_eq!(response.headers()["vary"], "Cookie, Origin, Sec-Fetch-Site");
            let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn knowledge_authentication_and_authorization_errors_have_distinct_statuses() {
        assert_eq!(
            error(Error::Unauthenticated).status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(error(Error::Forbidden).status(), StatusCode::FORBIDDEN);
        assert_eq!(error(Error::Expired).status(), StatusCode::CONFLICT);
    }

    struct Rejected(Error);
    impl Service for Rejected {
        fn entries<'a>(
            &'a self,
            _: &'a RequestIdentity,
            _: &'a Id,
            _: EntryRange,
        ) -> ResultFuture<'a, EntryPage> {
            Box::pin(async { Err(self.0) })
        }
        fn read<'a>(
            &'a self,
            _: &'a RequestIdentity,
            _: &'a Id,
            _: &'a Id,
            _: HistoryRange,
        ) -> ResultFuture<'a, Page> {
            Box::pin(async { Err(self.0) })
        }
        fn command<'a>(
            &'a self,
            _: &'a RequestIdentity,
            _: &'a Id,
            _: HumanCommand,
        ) -> ResultFuture<'a, WriteReceipt> {
            Box::pin(async { Err(self.0) })
        }
    }

    #[tokio::test]
    async fn configured_handlers_preserve_fixed_auth_and_evidence_errors() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        for (failure, status, code) in [
            (
                Error::Unauthenticated,
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
            ),
            (Error::Forbidden, StatusCode::FORBIDDEN, "forbidden"),
            (Error::Expired, StatusCode::CONFLICT, "expired"),
        ] {
            let auth = AuthConfig::parse(
                "https://localhost",
                false,
                "127.0.0.1:8080".parse().unwrap(),
            )
            .unwrap();
            let app = router(auth).layer(Extension(TrustedKnowledge {
                service: Arc::new(Rejected(failure)),
                human_commands: true,
            }));
            for (method, action, body) in [
                ("GET", "entries", ""),
                ("GET", "history", ""),
                (
                    "POST",
                    "revisions",
                    r#"{"expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"}"#,
                ),
                ("POST", "rollback", r#"{"expected_head":1,"source":1}"#),
            ] {
                let cookie = format!("__Host-api_manger_session={}", "a".repeat(64));
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(method)
                            .uri(if action == "entries" {
                                "/api/v1/ops/knowledge/target/entries".to_owned()
                            } else {
                                format!("/api/v1/ops/knowledge/target/entry/{action}")
                            })
                            .header("origin", "https://localhost")
                            .header("cookie", &cookie)
                            .header("content-type", "application/json")
                            .body(Body::from(body))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), status);
                assert_eq!(response.headers()["cache-control"], "no-store");
                let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
                let response: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(response["error"]["code"], code);
                assert!(!response.to_string().contains(&cookie));
                assert_eq!(
                    response["error"]["message"],
                    "知识操作未完成，请核对会话、权限、登记或版本"
                );
            }
        }
    }
}
