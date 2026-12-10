//! 正式逐模型计划、持久预算和证据；不持有下游同步权。
pub mod artifacts;
pub mod comparison;
pub mod credentials;
pub mod domain;
mod output_performance;
pub mod postgres;
mod presentation;
pub mod worker;

pub use postgres::QualityJobs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unauthenticated,
    Forbidden,
    NotFound,
    Conflict,
    Unavailable,
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}
impl From<api_manger_access::Error> for Error {
    fn from(e: api_manger_access::Error) -> Self {
        match e {
            api_manger_access::Error::Unauthenticated => Self::Unauthenticated,
            api_manger_access::Error::Forbidden => Self::Forbidden,
            _ => Self::Unavailable,
        }
    }
}
pub mod knowledge_read;
