//! 可信授权与实例端口只能在服务端组合根实现；所有请求 DTO 都不能实现该端口。
use crate::{Error, Registration};
use api_manger_traffic::{
    Id,
    newapi::{ReadResponse, StabilityRequest},
};
use sqlx::PgConnection;
use std::{future::Future, io::Read};

pub trait TrustedPorts: Send + Sync {
    /// 正式认证产生的不可伪造会话，不得使用请求 DTO、管理员布尔值或共享 Bearer 代替。
    type Subject: Sync;
    type Body: Read + Send;
    fn now(&self) -> u64;
    /// 在传入的事务连接内锁定当前许可、实例、目标及登记版本，直到事务结束。
    /// 撤权/解绑/换实例必须竞争同一把数据库锁并推进 revision，禁止缓存替代锁定回读。
    fn resolve(
        &self,
        tx: &mut PgConnection,
        subject: &Self::Subject,
        target: &Id,
    ) -> impl Future<Output = Result<Registration, Error>> + Send;
    /// 仅访问登记对应实例的固定 GET。禁止重定向；整次请求限10秒、解码正文限64KiB。
    /// 禁止按 URL 或浏览器参数选择实例/凭据，禁止 probe、legacy 或其他来源请求。
    fn fetch(
        &self,
        registration: &Registration,
        request: &StabilityRequest,
    ) -> impl Future<Output = Result<ReadResponse<Self::Body>, Error>> + Send;
}
