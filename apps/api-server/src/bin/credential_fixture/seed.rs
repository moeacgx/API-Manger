//! 凭据夹具的事务种子、精确撤权和无秘密证明。
use crate::credential_fixture::{self, BYPASS_INSTANCE, FAILURE, Gate, MAIN_INSTANCE, Result};
use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use std::io::Write;

const MAX_SLOTS: usize = 8;
const MAX_OPERATIONS: usize = 128;
const MAX_PROOF_BYTES: usize = 65536;

pub fn is_mode(mode: &str) -> bool {
    matches!(
        mode,
        "credential-seed" | "credential-proof" | "credential-revoke-grant"
    )
}

pub async fn run(mode: &str) -> Result<()> {
    let gate = Gate::from_env()?;
    let pool = gate.pool()?;
    let result = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        match mode {
            "credential-seed" => seed(&pool).await.map(|()| None),
            "credential-proof" => proof(&pool).await.map(Some),
            "credential-revoke-grant" => revoke(&pool).await.map(|()| None),
            _ => Err(FAILURE),
        }
    })
    .await
    .map_err(|_| FAILURE)
    .and_then(std::convert::identity);
    api_manger_runtime::close_pool(&pool)
        .await
        .map_err(|_| FAILURE)?;
    if let Some(mut bytes) = result? {
        bytes.push(b'\n');
        // 成功关闭连接池后才输出一条完整证明；写出失败也不输出驱动错误。
        std::io::stdout()
            .lock()
            .write_all(&bytes)
            .map_err(|_| FAILURE)?;
    }
    Ok(())
}

async fn administrator(db: &mut PgConnection) -> Result<i64> {
    let rows: Vec<(i64,)> = sqlx::query_as("SELECT id FROM access_users WHERE login='m2_admin' AND role='administrator' AND enabled ORDER BY id LIMIT 2 FOR SHARE")
        .fetch_all(db).await.map_err(|_| FAILURE)?;
    let [(actor,)] = rows.as_slice() else {
        return Err(FAILURE);
    };
    Ok(*actor)
}

async fn seed(pool: &PgPool) -> Result<()> {
    let mut tx = credential_fixture::transaction(pool, false).await?;
    // 名称没有唯一约束；锁表后再查，重复种子和并发同名插入都不可混淆。
    sqlx::query("LOCK TABLE access_instances IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await
        .map_err(|_| FAILURE)?;
    let present: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM access_instances WHERE display_name IN ($1,$2))",
    )
    .bind(MAIN_INSTANCE)
    .bind(BYPASS_INSTANCE)
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| FAILURE)?;
    if present {
        return Err(FAILURE);
    }
    let actor = administrator(&mut tx).await?;
    for (index, name) in [MAIN_INSTANCE, BYPASS_INSTANCE].into_iter().enumerate() {
        let instance: i64 = sqlx::query_scalar(
            "INSERT INTO access_instances(display_name,enabled) VALUES($1,true) RETURNING id",
        )
        .bind(name)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| FAILURE)?;
        let target: i64 = sqlx::query_scalar("INSERT INTO access_credential_targets(instance_id,enabled) VALUES($1,true) RETURNING id")
            .bind(instance).fetch_one(&mut *tx).await.map_err(|_| FAILURE)?;
        sqlx::query(
            "INSERT INTO access_grants(actor_id,instance_id,permission) VALUES($1,$2,'configure')",
        )
        .bind(actor)
        .bind(instance)
        .execute(&mut *tx)
        .await
        .map_err(|_| FAILURE)?;
        if index == 0 {
            sqlx::query("INSERT INTO access_credential_grants(actor_id,instance_id,target_id,purpose) VALUES($1,$2,$3,'model_test')")
                .bind(actor).bind(instance).bind(target).execute(&mut *tx).await.map_err(|_| FAILURE)?;
        }
    }
    tx.commit().await.map_err(|_| FAILURE)
}

async fn revoke(pool: &PgPool) -> Result<()> {
    let mut tx = credential_fixture::transaction(pool, false).await?;
    sqlx::query("LOCK TABLE access_instances IN SHARE MODE")
        .execute(&mut *tx)
        .await
        .map_err(|_| FAILURE)?;
    sqlx::query("LOCK TABLE access_credential_targets IN SHARE MODE")
        .execute(&mut *tx)
        .await
        .map_err(|_| FAILURE)?;
    let actor = administrator(&mut tx).await?;
    let [main, _] = credential_fixture::fixtures(&mut tx).await?;
    let changed = sqlx::query("DELETE FROM access_credential_grants WHERE actor_id=$1 AND instance_id=$2 AND target_id=$3 AND purpose='model_test'")
        .bind(actor).bind(main.instance_id).bind(main.target_id).execute(&mut *tx).await.map_err(|_| FAILURE)?.rows_affected();
    if changed != 1 {
        tx.rollback().await.map_err(|_| FAILURE)?;
        return Err(FAILURE);
    }
    tx.commit().await.map_err(|_| FAILURE)
}

#[derive(Serialize, sqlx::FromRow)]
struct Slot {
    id: i64,
    instance_id: i64,
    target_id: Option<i64>,
    purpose: String,
    version: i64,
    row_write_marker: String,
}
#[derive(Serialize, sqlx::FromRow)]
struct Operation {
    id: i64,
    actor_id: Option<i64>,
    credential_id: i64,
    instance_id: i64,
    target_id: Option<i64>,
    purpose: String,
    expected_version: i64,
    committed_version: Option<i64>,
    result: String,
}
#[derive(Serialize)]
struct Proof {
    slots: Vec<Slot>,
    operations: Vec<Operation>,
}

impl Proof {
    fn encode(&self) -> Result<Vec<u8>> {
        if self.slots.len() > MAX_SLOTS
            || self.operations.len() > MAX_OPERATIONS
            || self.slots.iter().any(|slot| {
                !purpose(&slot.purpose)
                    || slot.row_write_marker.len() > 10
                    || slot.row_write_marker.is_empty()
                    || !slot
                        .row_write_marker
                        .bytes()
                        .all(|byte| byte.is_ascii_digit())
            })
            || self.operations.iter().any(|operation| {
                !purpose(&operation.purpose)
                    || !matches!(
                        operation.result.as_str(),
                        "validating"
                            | "succeeded"
                            | "unauthenticated"
                            | "forbidden"
                            | "stale_version"
                            | "rejected"
                            | "timed_out"
                            | "unproven"
                            | "unavailable"
                            | "invalid_input"
                            | "crypto_failed"
                    )
            })
        {
            return Err(FAILURE);
        }
        let bytes = serde_json::to_vec(self).map_err(|_| FAILURE)?;
        if bytes.len() > MAX_PROOF_BYTES {
            return Err(FAILURE);
        }
        Ok(bytes)
    }
}
fn purpose(value: &str) -> bool {
    matches!(value, "model_test" | "upstream_admin" | "downstream_admin")
}

async fn proof(pool: &PgPool) -> Result<Vec<u8>> {
    let mut tx = credential_fixture::transaction(pool, true).await?;
    let [main, bypass] = credential_fixture::fixtures(&mut tx).await?;
    let slots = sqlx::query_as::<_, Slot>("SELECT id,instance_id,target_id,purpose,version,xmin::text AS row_write_marker FROM access_credentials WHERE instance_id IN ($1,$2) ORDER BY instance_id,target_id NULLS FIRST,purpose,id LIMIT $3")
        .bind(main.instance_id).bind(bypass.instance_id).bind((MAX_SLOTS + 1) as i64)
        .fetch_all(&mut *tx).await.map_err(|_| FAILURE)?;
    let operations = sqlx::query_as::<_, Operation>("SELECT id,actor_id,credential_id,instance_id,target_id,purpose,expected_version,committed_version,result FROM access_credential_operations WHERE instance_id IN ($1,$2) ORDER BY id LIMIT $3")
        .bind(main.instance_id).bind(bypass.instance_id).bind((MAX_OPERATIONS + 1) as i64)
        .fetch_all(&mut *tx).await.map_err(|_| FAILURE)?;
    let bytes = Proof { slots, operations }.encode()?;
    tx.commit().await.map_err(|_| FAILURE)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operation() -> Operation {
        Operation {
            id: 1,
            actor_id: Some(2),
            credential_id: 3,
            instance_id: 4,
            target_id: Some(5),
            purpose: "model_test".into(),
            expected_version: 1,
            committed_version: None,
            result: "rejected".into(),
        }
    }
    #[test]
    fn modes_are_exact_and_do_not_capture_existing_seed_modes() {
        for mode in [
            "credential-seed",
            "credential-proof",
            "credential-revoke-grant",
        ] {
            assert!(is_mode(mode), "应识别凭据模式");
        }
        for mode in [
            "",
            "seed",
            "restore",
            "revoke",
            "approval-proof",
            "credential-proof extra",
        ] {
            assert!(!is_mode(mode), "不得扩展精确模式");
        }
    }
    #[test]
    fn proof_shape_preserves_nullable_commit_and_rejection_audit() {
        let proof = Proof {
            slots: vec![Slot {
                id: 3,
                instance_id: 4,
                target_id: Some(5),
                purpose: "model_test".into(),
                version: 1,
                row_write_marker: "123".into(),
            }],
            operations: vec![operation()],
        };
        let bytes = proof.encode().expect("证明应有效");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("证明应为 JSON");
        assert!(
            value.as_object().is_some_and(|object| object.len() == 2),
            "顶层形状必须固定"
        );
        assert!(
            value["slots"][0]
                .as_object()
                .is_some_and(|object| object.len() == 6),
            "槽形状必须固定"
        );
        assert!(
            value["operations"][0]
                .as_object()
                .is_some_and(|object| object.len() == 9),
            "审计形状必须固定"
        );
        assert!(
            value["operations"][0]["committed_version"].is_null(),
            "失败提交版本必须可空"
        );
        assert!(
            value["operations"][0]["result"] == "rejected",
            "拒绝审计必须保留"
        );
        assert!(
            value["slots"][0]["row_write_marker"] == "123",
            "写入标记必须为文本"
        );
        assert!(!bytes.contains(&b'\n'), "证明必须为单行");
    }
    #[test]
    fn oversized_or_non_fixed_proof_fails_instead_of_truncating() {
        let proof = Proof {
            slots: vec![],
            operations: (0..=MAX_OPERATIONS).map(|_| operation()).collect(),
        };
        assert!(proof.encode().is_err(), "审计超限必须失败");
        let mut op = operation();
        op.result = "unexpected".into();
        assert!(
            (Proof {
                slots: vec![],
                operations: vec![op]
            })
            .encode()
            .is_err(),
            "非固定结论必须拒绝"
        );
        let slots = (0..=MAX_SLOTS)
            .map(|_| Slot {
                id: 1,
                instance_id: 2,
                target_id: Some(3),
                purpose: "model_test".into(),
                version: 1,
                row_write_marker: "1".into(),
            })
            .collect();
        assert!(
            (Proof {
                slots,
                operations: vec![]
            })
            .encode()
            .is_err(),
            "槽超限必须失败"
        );
    }
}
