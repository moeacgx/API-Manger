//! trusted-model-test 显式生产特性的后台 ModelTest 端口；默认不装配。
use super::{CredentialStore, Credentials, Envelope, Purpose, Reason, Reference, Validator};
use crate::Secret;
use sqlx::{PgConnection, Row};
use std::future::Future;

/// 受信业务适配器必须在调用方事务中锁定并复验完整的当前任务、授权、
/// 委托有效期、用途、线路模型、计划版本、轮次、租约和撤回状态。
/// 不能用于 HTTP DTO，也不能用 Actor 快照或会话替代后台委托。
/// 返回后这些锁必须持有到调用方提交；实现不得在此执行网络或解析用户 URL。
pub trait TrustedModelTestJob: Sync {
    fn authorize(
        &self,
        conn: &mut PgConnection,
    ) -> impl Future<Output = Result<(i64, Reference), Reason>> + Send;
}
impl<S: CredentialStore, V: Validator> Credentials<S, V> {
    /// 只接受受信业务任务证明；复用原信封及 AAD，绝不提供任意用途的全局读取器。
    /// 该连接来自业务短事务；调用方提交后才可把短生命周期密钥交给登记适配器。
    pub async fn read_for_delegated_model_test(
        &self,
        conn: &mut PgConnection,
        job: &impl TrustedModelTestJob,
    ) -> Result<Secret, Reason> {
        let (actor, reference) = job.authorize(conn).await?;
        if !reference.valid() || reference.version == 0 || reference.purpose != Purpose::ModelTest {
            return Err(Reason::Forbidden);
        }
        let role: Option<String> =
            sqlx::query_scalar("SELECT role FROM access_users WHERE id=$1 AND enabled FOR SHARE")
                .bind(actor)
                .fetch_optional(&mut *conn)
                .await
                .map_err(|_| Reason::Unavailable)?;
        if role.as_deref() != Some("administrator") {
            return Err(Reason::Forbidden);
        }
        super::postgres::scope_authorized(
            conn,
            &(actor, "administrator".into()),
            reference.scope,
            Some(Purpose::ModelTest),
        )
        .await?;
        let row=sqlx::query("SELECT key_version,nonce,ciphertext FROM access_credentials WHERE id=$1 AND instance_id=$2 AND target_id=$3 AND purpose='model_test' AND version=$4 AND NOT revoked FOR SHARE")
            .bind(reference.id).bind(reference.scope.instance_id).bind(reference.scope.upstream_target_id).bind(reference.version)
            .fetch_optional(&mut *conn).await.map_err(|_|Reason::Unavailable)?.ok_or(Reason::StaleVersion)?;
        let envelope = Envelope {
            key_version: row
                .try_get("key_version")
                .map_err(|_| Reason::Unavailable)?,
            nonce: row.try_get("nonce").map_err(|_| Reason::Unavailable)?,
            ciphertext: row.try_get("ciphertext").map_err(|_| Reason::Unavailable)?,
        };
        // 读取信封期间也可能跨过截止时间；解密前再次核对任务证明且不得换身份。
        if job.authorize(conn).await? != (actor, reference) {
            return Err(Reason::Forbidden);
        }
        self.keys.decrypt(reference, &envelope)
    }
}
