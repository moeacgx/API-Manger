//! 模型级下游绑定核心。此 crate 只定义端口和模拟适配器，不代表真实下游兼容。
pub mod application;
pub mod domain;
pub mod postgres;
pub mod simulation;

pub use application::{BindingAdapter, BindingStore, bind};
pub use domain::{BindingError, BindingRequest, BindingResult, BindingState};
