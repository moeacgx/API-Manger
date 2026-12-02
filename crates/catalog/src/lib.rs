//! 渠道目录公开应用入口；HTTP 只做鉴权、解析和状态码映射。
pub mod domain;
mod postgres;

pub use postgres::*;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    NotFound,
    Conflict,
    Unavailable,
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        match error {
            sqlx::Error::RowNotFound => Self::NotFound,
            sqlx::Error::Database(ref db) if db.is_unique_violation() => Self::Conflict,
            sqlx::Error::Database(ref db)
                if db.is_foreign_key_violation() || db.is_check_violation() =>
            {
                Self::Invalid
            }
            _ => Self::Unavailable,
        }
    }
}
pub mod taxonomy;
mod taxonomy_postgres;
