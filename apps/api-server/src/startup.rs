use std::{
    future::Future,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{MatchedPath, Request, State},
    http::{Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use serde_json::json;
use tokio::task::JoinHandle;

const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone, Default)]
struct Gate(Arc<AtomicBool>);

pub(super) struct Prepared {
    pub app: Router,
    pub activation: Activation,
}

pub(super) struct Activation {
    gate: Gate,
    task: Option<JoinHandle<()>>,
}

impl Activation {
    pub fn abort_handle(&self) -> tokio::task::AbortHandle {
        self.task
            .as_ref()
            .expect("新建激活任务尚未停止")
            .abort_handle()
    }

    pub async fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            // 等待取消完成，确保后续不会再重试，也不会在关闭连接池后提交激活。
            if let Err(error) = task.await
                && !error.is_cancelled()
            {
                eprintln!("启动授权激活任务异常结束");
            }
        }
        self.gate.0.store(false, Ordering::Release);
    }
}

impl Drop for Activation {
    fn drop(&mut self) {
        // 提前退出也取消任务；正常服务退出始终先调用 stop 等待，再关闭连接池。
        if let Some(task) = &self.task {
            task.abort();
        }
        self.gate.0.store(false, Ordering::Release);
    }
}

pub(super) async fn prepare<F, A>(
    app: Router,
    root: Option<&Path>,
    activate: F,
) -> Result<Prepared, &'static str>
where
    F: FnMut() -> A + Send + 'static,
    A: Future<Output = Result<(), ()>> + Send,
{
    prepare_with_timing(app, root, activate, ATTEMPT_TIMEOUT, RETRY_DELAY)
}

fn prepare_with_timing<F, A>(
    app: Router,
    root: Option<&Path>,
    mut activate: F,
    attempt_timeout: Duration,
    retry_delay: Duration,
) -> Result<Prepared, &'static str>
where
    F: FnMut() -> A + Send + 'static,
    A: Future<Output = Result<(), ()>> + Send,
{
    let gate = Gate::default();
    // 只覆盖已匹配路由，未知 API 仍走原 fallback；静态 fallback 在门禁之外。
    let mut app = app.route_layer(middleware::from_fn_with_state(gate.clone(), restrict));
    if let Some(root) = root {
        app = api_server::static_assets::mount(app, root)?;
    }
    let activation_gate = gate.clone();
    let task = tokio::spawn(async move {
        let mut attempts = 0_u64;
        loop {
            attempts = attempts.saturating_add(1);
            // 不跳过空来源；同一个完整事务串行重试，只有 commit 后返回成功才开门。
            match tokio::time::timeout(attempt_timeout, activate()).await {
                Ok(Ok(())) => {
                    activation_gate.0.store(true, Ordering::Release);
                    break;
                }
                Ok(Err(())) if attempts == 1 || attempts.is_multiple_of(30) => {
                    eprintln!("API 启动检查仍未通过：来源激活失败")
                }
                Err(_) if attempts == 1 || attempts.is_multiple_of(30) => {
                    eprintln!("API 启动检查仍未通过：来源激活超时")
                }
                _ => {}
            }
            tokio::time::sleep(retry_delay).await;
        }
    });
    Ok(Prepared {
        app,
        activation: Activation {
            gate,
            task: Some(task),
        },
    })
}

async fn restrict(State(gate): State<Gate>, request: Request, next: Next) -> Response {
    let path = request
        .extensions()
        .get::<MatchedPath>()
        .map(MatchedPath::as_str)
        .unwrap_or("");
    if path == "/api/v1/health/live" || gate.0.load(Ordering::Acquire) {
        return next.run(request).await;
    }
    unavailable(path, request.method())
}

fn unavailable(path: &str, method: &Method) -> Response {
    // 复用现有路由族的固定错误 DTO，不读取正文、会话或数据库，不回显激活错误。
    let body = if path == "/api/v1/health/ready" {
        json!({"status":"not_ready"})
    } else if path == "/api/v1/access/credentials" && method == Method::POST {
        json!({"status":"unavailable","operation_id":null})
    } else if path.starts_with("/api/v1/intake/") {
        json!({"error":{"code":"unavailable","message":"入库服务暂不可用"}})
    } else if path.starts_with("/api/v1/quality/") {
        json!({"error":{"code":"unavailable","message":"质量操作未完成，请按原因码核对会话、范围或版本"}})
    } else if path.starts_with("/api/v1/finance/") {
        json!({"error":{"code":"finance_unavailable","message":"财务数据暂不可用"}})
    } else if path.starts_with("/api/v1/traffic/") {
        json!({"error":{"code":"traffic_history_unavailable"}})
    } else if path == "/api/v1/catalog/sites" {
        json!({"error":{"code":"site_startup_pending","message":"站点目录启动检查尚未完成"}})
    } else if path.starts_with("/api/v1/catalog/sites/")
        && (path.ends_with("/api-connection") || path.ends_with("/api-connection/test"))
    {
        json!({"error":{"code":"connection_unavailable","message":"站点 API 连接暂不可用"}})
    } else if path.starts_with("/api/v1/ops/knowledge/") {
        json!({"error":{"code":"knowledge_unavailable","message":"知识操作未完成，请核对会话、权限、登记或版本"}})
    } else if path.starts_with("/api/v1/ops/agent/model-connection") {
        json!({"error":{"code":"agent_model_connection_unavailable"}})
    } else if path.starts_with("/api/v1/ops/agent/") {
        json!({"error":{"code":"agent_unavailable","message":"运营助手暂不可用"}})
    } else if path == "/api/v1/ops/targets" || path == "/api/v1/ops/consultation" {
        json!({"error":{"code":"consultation_unavailable","message":"咨询未完成，请刷新会话、可见目标及来源权限"}})
    } else {
        // 目录/分类/发现/运营及访问接口沿用其现有身份门禁的不可用响应。
        json!({"status":"unavailable"})
    };
    let mut response = (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    if path.starts_with("/api/v1/ops/") || path.starts_with("/api/v1/traffic/") {
        response.headers_mut().insert(
            header::VARY,
            header::HeaderValue::from_static("Cookie, Origin, Sec-Fetch-Site"),
        );
    }
    response
}

#[cfg(test)]
mod tests;
