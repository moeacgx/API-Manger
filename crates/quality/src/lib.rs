//! 独立的逐模型实测执行器；不连接数据库、管理端或 M1 模拟队列。
mod artifacts;
mod contract;
mod egress;
mod executor;
mod fingerprint;
mod output_stream;
mod upstream;

pub use artifacts::*;
pub use contract::*;
pub use executor::*;
pub use fingerprint::*;
pub use upstream::*;

#[cfg(test)]
mod tests;

pub(crate) fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}
