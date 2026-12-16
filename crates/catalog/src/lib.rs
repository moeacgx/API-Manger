//! 渠道目录公开应用入口；HTTP 只做鉴权、解析和状态码映射。
mod accounts;
mod apw_read;
pub mod domain;
pub use accounts::*;
mod group_catalog;
mod group_raw_multipliers;
mod manual_create;
mod metadata;
pub use group_catalog::*;
mod vendor_attribution;
pub use manual_create::*;
pub use vendor_attribution::*;
#[cfg(feature = "isolated-migration")]
pub mod migration;
mod postgres;
pub use metadata::*;

pub use postgres::*;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Unauthenticated,
    Forbidden,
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

impl From<api_manger_access::Error> for Error {
    fn from(error: api_manger_access::Error) -> Self {
        match error {
            api_manger_access::Error::Unauthenticated => Self::Unauthenticated,
            api_manger_access::Error::Forbidden => Self::Forbidden,
            _ => Self::Unavailable,
        }
    }
}

mod favorites;
pub mod taxonomy;
mod taxonomy_postgres;

pub mod home_read;

pub mod publication;
