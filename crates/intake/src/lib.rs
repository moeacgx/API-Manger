//! 标签入库、逐模型模拟试测的应用与领域边界。
pub mod agent;
pub mod application;
pub mod approvals;
pub mod binding_worker;
pub mod domain;
pub mod postgres;
pub mod simulation;
pub use postgres::Intake;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Unauthenticated,
    Forbidden,
    Invalid,
    NotFound,
    Conflict,
    Unavailable,
}
impl From<api_manger_catalog::Error> for Error {
    fn from(error: api_manger_catalog::Error) -> Self {
        match error {
            api_manger_catalog::Error::Unauthenticated => Self::Unauthenticated,
            api_manger_catalog::Error::Forbidden => Self::Forbidden,
            api_manger_catalog::Error::Invalid => Self::Invalid,
            api_manger_catalog::Error::NotFound => Self::NotFound,
            api_manger_catalog::Error::Conflict => Self::Conflict,
            api_manger_catalog::Error::Unavailable => Self::Unavailable,
        }
    }
}
impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        api_manger_catalog::Error::from(error).into()
    }
}

pub mod executions;

impl From<api_manger_access::Error> for Error {
    fn from(error: api_manger_access::Error) -> Self {
        match error {
            api_manger_access::Error::Unauthenticated => Self::Unauthenticated,
            api_manger_access::Error::Forbidden => Self::Forbidden,
            _ => Self::Unavailable,
        }
    }
}

pub mod home_read;
