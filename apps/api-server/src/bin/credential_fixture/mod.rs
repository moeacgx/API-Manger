//! 两个隔离二进制私有的门禁与合成身份；正式装配不引用此模块。
use api_manger_access::Secret;
use sqlx::{
    ConnectOptions, PgConnection, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use std::{str::FromStr, time::Duration};

pub const FAILURE: &str = "隔离凭据夹具操作失败";
pub const MAIN_INSTANCE: &str = "隔离凭据实例";
pub const BYPASS_INSTANCE: &str = "隔离凭据旁路实例";
pub type Result<T> = std::result::Result<T, &'static str>;

pub struct Gate {
    pub database: Secret,
}
impl Gate {
    pub fn from_env() -> Result<Self> {
        Self::read(|key| std::env::var(key).ok())
    }

    fn read(mut read: impl FnMut(&str) -> Option<String>) -> Result<Self> {
        // 先拒绝缺省或不精确的作业标记，再读取数据库配置。
        if read("GITHUB_ACTIONS").as_deref() != Some("true")
            || read("M2_ISOLATED_FIXTURE").as_deref() != Some("1")
        {
            return Err(FAILURE);
        }
        // SQLx 会继承 PGOPTIONS（包括角色）、TLS 与其他隐式配置，隔离作业一律拒绝。
        for key in [
            "PGHOSTADDR",
            "PGHOST",
            "PGPORT",
            "PGUSER",
            "PGPASSWORD",
            "PGDATABASE",
            "PGOPTIONS",
            "PGSSLMODE",
            "PGSSLROOTCERT",
            "PGSSLCERT",
            "PGSSLKEY",
            "PGAPPNAME",
            "PGPASSFILE",
            "PGSERVICE",
            "PGSERVICEFILE",
        ] {
            if read(key).is_some() {
                return Err(FAILURE);
            }
        }
        let database = Secret::new(read("DATABASE_URL").ok_or(FAILURE)?);
        validate_database(&database)?;
        Ok(Self { database })
    }

    pub fn pool(&self) -> Result<PgPool> {
        // 合成回环库固定明文 TCP；不协商 TLS，也没有失败后降级或其他角色回退。
        let options = PgConnectOptions::from_str(&self.database)
            .map_err(|_| FAILURE)?
            .ssl_mode(PgSslMode::Disable)
            .disable_statement_logging();
        Ok(PgPoolOptions::new()
            .max_connections(5)
            .min_connections(0)
            .acquire_timeout(Duration::from_secs(2))
            .connect_lazy_with(options))
    }
}

fn validate_database(raw: &str) -> Result<()> {
    let url = url::Url::parse(raw).map_err(|_| FAILURE)?;
    if raw
        .bytes()
        .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        || !matches!(url.scheme(), "postgres" | "postgresql")
        || url.username() != "m2_fixture"
        || url.password().is_none_or(str::is_empty)
        || url.host_str() != Some("127.0.0.1")
        || url.port() != Some(5432)
        || url.path() != "/m2_fixture"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(FAILURE);
    }
    api_manger_runtime::DatabaseConfig::parse(raw).map_err(|_| FAILURE)?;
    Ok(())
}

#[derive(Clone, Copy)]
pub struct Fixture {
    pub instance_id: i64,
    pub target_id: i64,
}

pub async fn transaction(
    pool: &PgPool,
    read_only: bool,
) -> Result<sqlx::Transaction<'_, sqlx::Postgres>> {
    let mut tx = pool.begin().await.map_err(|_| FAILURE)?;
    if read_only {
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(|_| FAILURE)?;
    }
    sqlx::query("SET LOCAL lock_timeout='3s'")
        .execute(&mut *tx)
        .await
        .map_err(|_| FAILURE)?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *tx)
        .await
        .map_err(|_| FAILURE)?;
    Ok(tx)
}

pub async fn fixtures(db: &mut PgConnection) -> Result<[Fixture; 2]> {
    let mut output = Vec::new();
    for name in [MAIN_INSTANCE, BYPASS_INSTANCE] {
        let instances: Vec<(i64, bool)> = sqlx::query_as(
            "SELECT id,enabled FROM access_instances WHERE display_name=$1 ORDER BY id LIMIT 3",
        )
        .bind(name)
        .fetch_all(&mut *db)
        .await
        .map_err(|_| FAILURE)?;
        let [(instance_id, true)] = instances.as_slice() else {
            return Err(FAILURE);
        };
        let targets: Vec<(i64, bool)> = sqlx::query_as("SELECT id,enabled FROM access_credential_targets WHERE instance_id=$1 ORDER BY id LIMIT 3")
            .bind(instance_id).fetch_all(&mut *db).await.map_err(|_| FAILURE)?;
        let [(target_id, true)] = targets.as_slice() else {
            return Err(FAILURE);
        };
        output.push(Fixture {
            instance_id: *instance_id,
            target_id: *target_id,
        });
    }
    output.try_into().map_err(|_| FAILURE)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DB: &str = "postgres://m2_fixture:fixture_only@127.0.0.1:5432/m2_fixture";

    #[test]
    fn missing_or_inexact_gates_fail_before_database_read() {
        for (actions, isolated) in [
            (None, None),
            (Some("false"), Some("1")),
            (Some("TRUE"), Some("1")),
            (Some("true"), None),
            (Some("true"), Some("true")),
        ] {
            let result = Gate::read(|key| match key {
                "GITHUB_ACTIONS" => actions.map(str::to_owned),
                "M2_ISOLATED_FIXTURE" => isolated.map(str::to_owned),
                _ => panic!("门禁顺序错误"),
            });
            assert!(result.is_err(), "应拒绝无效门禁");
        }
    }

    #[test]
    fn strict_database_identity_and_protocol() {
        assert!(validate_database(DB).is_ok(), "合成配置应有效");
        assert!(
            validate_database(&DB.replacen("postgres:", "postgresql:", 1)).is_ok(),
            "合成协议应有效"
        );
        for raw in [
            "".to_owned(),
            DB.replace("postgres:", "mysql:"),
            DB.replace("m2_fixture:fixture_only", "postgres:fixture_only"),
            DB.replace("m2_fixture:fixture_only", "%6d2_fixture:fixture_only"),
            DB.replace(":fixture_only", ""),
            DB.replace("fixture_only@", "@"),
            DB.replace("127.0.0.1", "localhost"),
            DB.replace("127.0.0.1", "192.0.2.1"),
            DB.replace(":5432", ":5433"),
            DB.replace(":5432", ""),
            DB.replace("/m2_fixture", "/other"),
            format!("{DB}?host=192.0.2.1"),
            format!("{DB}#fragment"),
            format!(" {DB}"),
        ] {
            assert!(validate_database(&raw).is_err(), "应拒绝无效数据库配置");
        }
    }

    #[test]
    fn valid_gate_requires_database_and_redacts_errors() {
        for database in [None, Some("invalid"), Some(DB)] {
            let result = Gate::read(|key| match key {
                "GITHUB_ACTIONS" => Some("true".to_owned()),
                "M2_ISOLATED_FIXTURE" => Some("1".to_owned()),
                "DATABASE_URL" => database.map(str::to_owned),
                _ => None,
            });
            assert!(result.is_ok() == (database == Some(DB)), "门禁结论不匹配");
            if let Err(error) = result {
                assert!(error == FAILURE, "错误必须固定脱敏");
            }
        }
    }

    #[test]
    fn implicit_postgres_overrides_are_rejected() {
        for override_key in [
            "PGOPTIONS",
            "PGHOSTADDR",
            "PGHOST",
            "PGUSER",
            "PGSSLMODE",
            "PGPASSWORD",
            "PGDATABASE",
            "PGPORT",
            "PGSSLROOTCERT",
            "PGSSLCERT",
            "PGSSLKEY",
            "PGAPPNAME",
            "PGPASSFILE",
            "PGSERVICE",
            "PGSERVICEFILE",
        ] {
            let result = Gate::read(|key| match key {
                "GITHUB_ACTIONS" => Some("true".into()),
                "M2_ISOLATED_FIXTURE" => Some("1".into()),
                "DATABASE_URL" => Some(DB.into()),
                key if key == override_key => Some("override".into()),
                _ => None,
            });
            assert!(result.is_err(), "不得继承隐式数据库配置");
        }
    }
}
