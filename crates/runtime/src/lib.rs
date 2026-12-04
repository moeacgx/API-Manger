use std::{env, net::SocketAddr, str::FromStr, time::Duration};

use sqlx::{ConnectOptions, PgPool, postgres::PgConnectOptions, postgres::PgPoolOptions};

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
pub const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

// 不派生 Debug，避免配置或驱动错误将数据库凭据写入日志。
pub struct DatabaseConfig(PgConnectOptions);

impl DatabaseConfig {
    pub fn from_env() -> Result<Self, &'static str> {
        let value = env::var("DATABASE_URL").map_err(|_| "必须设置 DATABASE_URL")?;
        Self::parse(&value)
    }

    pub fn parse(value: &str) -> Result<Self, &'static str> {
        let invalid = "DATABASE_URL 必须为包含主机、用户名、密码和数据库名的 PostgreSQL URL";
        let url = url::Url::parse(value).map_err(|_| invalid)?;
        if !matches!(url.scheme(), "postgres" | "postgresql")
            || url.host_str().is_none_or(str::is_empty)
            || url.username().is_empty()
            || url.password().is_none_or(str::is_empty)
            || url.path().trim_matches('/').is_empty()
        {
            return Err(invalid);
        }
        let options = PgConnectOptions::from_str(value)
            .map_err(|_| invalid)?
            .disable_statement_logging();
        Ok(Self(options))
    }

    pub fn pool(self) -> PgPool {
        PgPoolOptions::new()
            .max_connections(5)
            .min_connections(0)
            .acquire_timeout(PROBE_TIMEOUT)
            .connect_lazy_with(self.0)
    }
}

pub fn http_addr() -> Result<SocketAddr, &'static str> {
    let value = match env::var("HTTP_ADDR") {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => "127.0.0.1:8080".to_owned(),
        Err(_) => return Err("HTTP_ADDR 编码无效"),
    };
    parse_http_addr(&value)
}

fn parse_http_addr(value: &str) -> Result<SocketAddr, &'static str> {
    let addr: SocketAddr = value.parse().map_err(|_| "HTTP_ADDR 必须为 IP:端口")?;
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return Err("当前开发服务仅允许绑定回环地址和非零端口");
    }
    Ok(addr)
}

pub async fn database_ready(pool: &PgPool) -> bool {
    // 外层超时覆盖获取连接与查询，不能仅依赖连接池获取超时。
    matches!(
        tokio::time::timeout(
            PROBE_TIMEOUT,
            sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(pool)
        )
        .await,
        Ok(Ok(1))
    )
}

pub async fn close_pool(pool: &PgPool) -> Result<(), &'static str> {
    tokio::time::timeout(SHUTDOWN_TIMEOUT, pool.close())
        .await
        .map_err(|_| "关闭数据库连接池超时")
}

// 先安装信号处理器再启动服务，安装失败时直接报错，不遗留后台角色。
pub struct Shutdown {
    #[cfg(unix)]
    terminate: tokio::signal::unix::Signal,
    #[cfg(unix)]
    interrupt: tokio::signal::unix::Signal,
    #[cfg(windows)]
    interrupt: tokio::signal::windows::CtrlC,
    #[cfg(windows)]
    terminate: tokio::signal::windows::CtrlBreak,
}

impl Shutdown {
    /// 将唯一信号接收器扇出到所有有界后台工作循环。
    pub fn fanout(self, count: usize) -> Vec<impl Future<Output = ()>> {
        let (sender, signal) = tokio::sync::watch::channel(false);
        tokio::spawn(async move {
            self.wait().await;
            let _ = sender.send(true);
        });
        (0..count)
            .map(|_| {
                let mut receiver = signal.clone();
                async move {
                    if !*receiver.borrow() {
                        let _ = receiver.changed().await;
                    }
                }
            })
            .collect()
    }
}

impl Shutdown {
    pub fn install() -> Result<Self, &'static str> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            Ok(Self {
                terminate: signal(SignalKind::terminate()).map_err(|_| "无法安装退出信号")?,
                interrupt: signal(SignalKind::interrupt()).map_err(|_| "无法安装退出信号")?,
            })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                interrupt: tokio::signal::windows::ctrl_c().map_err(|_| "无法安装退出信号")?,
                terminate: tokio::signal::windows::ctrl_break().map_err(|_| "无法安装退出信号")?,
            })
        }
    }

    pub async fn wait(mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {},
            _ = self.terminate.recv() => {},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_database_fields_without_echoing_secrets() {
        for value in [
            "",
            "mysql://user:secret@localhost/db",
            "postgres://localhost/db",
            "postgres://user:secret@localhost/",
            "postgres://user@localhost/db",
            "postgres://user:secret@localhost:invalid/db",
        ] {
            let error = DatabaseConfig::parse(value).err().expect("应拒绝无效配置");
            assert!(!error.contains("secret"));
            assert!(!error.contains(value) || value.is_empty());
        }
    }

    #[test]
    fn accepts_explicit_database_configuration() {
        assert!(DatabaseConfig::parse("postgres://dev:local@127.0.0.1/dev").is_ok());
    }

    #[test]
    fn restricts_http_to_loopback() {
        assert!(parse_http_addr("127.0.0.1:8080").is_ok());
        assert!(parse_http_addr("[::1]:8080").is_ok());
        for value in [
            "0.0.0.0:8080",
            "192.0.2.1:8080",
            "[::]:8080",
            "127.0.0.1:0",
            "bad",
        ] {
            assert!(parse_http_addr(value).is_err());
        }
    }
}

/// Linux 受信路径打开器：无链接逐层打开、验证父链及目标并返回同一句柄。
pub mod protected_file;
