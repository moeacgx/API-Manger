//! 纯内存财务核对核心；调用方负责授权与来源验真，不执行网络、持久化或调度动作。
mod engine;
pub mod home;
pub mod ledger;
mod model;
pub mod quote;

pub use engine::*;
pub use model::*;

pub mod closure;
