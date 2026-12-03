//! 有界、确定的单模型流量证据与保护建议。所有许可与回读由可信上层提供。
//! 本库没有网络、持久化、凭据或下游写入能力。

mod adapter;
mod decision;
mod evidence;
pub mod newapi;
mod newapi_dto;

pub use adapter::*;
pub use decision::*;
pub use evidence::*;
