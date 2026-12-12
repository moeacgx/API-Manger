use crate::{application::BindingStore, domain::*};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};

const CLAIM_LEASE_SECONDS: i64 = 30;

#[derive(Clone)]
pub struct PostgresBindingStore {
    pool: PgPool,
}

impl PostgresBindingStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl BindingStore for PostgresBindingStore {
    async fn reserve(&self, request: &BindingRequest) -> Result<Reservation, BindingError> {
        let key = serde_json::to_value(&request.key).map_err(|_| BindingError::InvalidRequest)?;
        let binding_key = key.to_string();
        let write_snapshot = request.write_snapshot()?;
        let safe_request = json!({
            "request_id":request.request_id,
            "quote_id":request.quote_id,
            "confirmed_tags":request.confirmed_tags,
            "authorized":request.authorized,"passed":request.passed,"listed":request.listed,
            "target_permission":request.target_permission,"single_model_single_group":request.single_model_single_group,
            "existing_owner":format!("{:?}",request.existing_owner)
        });
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| BindingError::Unavailable)?;
        let inserted = sqlx::query(
            "INSERT INTO downstream_binding_intents(\
                binding_key,key_snapshot,approval_ref,request_id,approval_version,rule_version,plan_version,\
                quote_id,write_snapshot,safe_request,state,claim_mode,claim_token,current_operation_id,claim_until\
             ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,'submitting','submit',\
                gen_random_uuid()::text,gen_random_uuid()::text,clock_timestamp()+($11 * interval '1 second'))\
             ON CONFLICT (binding_key) DO NOTHING RETURNING id,claim_token,current_operation_id,remote_channel_id",
        )
        .bind(&binding_key).bind(key.clone()).bind(&request.approval_ref).bind(&request.request_id)
        .bind(request.approval_version).bind(request.rule_version).bind(request.plan_version)
        .bind(&request.quote_id).bind(write_snapshot.clone()).bind(safe_request)
        .bind(CLAIM_LEASE_SECONDS).fetch_optional(&mut *tx).await.map_err(|_| BindingError::StorageStage("intent_insert"))?;

        if let Some(row) = inserted {
            let id: String = row.try_get("id").map_err(|_| BindingError::Unavailable)?;
            let token: String = row
                .try_get("claim_token")
                .map_err(|_| BindingError::Unavailable)?;
            let operation_id: String = row
                .try_get("current_operation_id")
                .map_err(|_| BindingError::Unavailable)?;
            let remote_id: Option<String> = row
                .try_get("remote_channel_id")
                .map_err(|_| BindingError::Unavailable)?;
            // INSERT 的唯一性检查也可能等待；成功并持有新行后再开始完整租约。
            let initialized = sqlx::query("UPDATE downstream_binding_intents SET claim_until=clock_timestamp()+($2 * interval '1 second') WHERE id=$1")
                .bind(&id).bind(CLAIM_LEASE_SECONDS).execute(&mut *tx).await
                .map_err(|_| BindingError::StorageStage("initial_claim_clock"))?.rows_affected();
            if initialized != 1 {
                return Err(BindingError::StaleClaim);
            }
            self.audit(&mut tx, &id, &operation_id, "intent_recorded", json!({"key":key,"approval_version":request.approval_version,"rule_version":request.rule_version,"plan_version":request.plan_version})).await?;
            self.audit(
                &mut tx,
                &id,
                &operation_id,
                "submitting",
                json!({"event":"claim_acquired","mode":"submit","request_id":request.request_id}),
            )
            .await?;
            tx.commit().await.map_err(|_| BindingError::Unavailable)?;
            return Ok(Reservation::Claimed(OperationClaim {
                binding_id: id,
                operation_id,
                fencing_token: token,
                mode: ClaimMode::Submit,
                remote_channel_id: remote_id,
            }));
        }

        let row = sqlx::query(
            "SELECT id,key_snapshot,approval_ref,approval_version,rule_version,plan_version,write_snapshot,state,\
                    result,remote_channel_id,claim_mode,claim_token,current_operation_id,claim_until \
             FROM downstream_binding_intents WHERE binding_key=$1 FOR UPDATE",
        )
        .bind(&binding_key).fetch_optional(&mut *tx).await.map_err(|_| BindingError::StorageStage("intent_select"))?.ok_or(BindingError::StorageStage("intent_missing_after_conflict"))?;
        let stored_key: Value = row
            .try_get("key_snapshot")
            .map_err(|_| BindingError::Unavailable)?;
        let stored_write: Value = row
            .try_get("write_snapshot")
            .map_err(|_| BindingError::Unavailable)?;
        let approval_ref: String = row
            .try_get("approval_ref")
            .map_err(|_| BindingError::Unavailable)?;
        let approval_version: i64 = row
            .try_get("approval_version")
            .map_err(|_| BindingError::Unavailable)?;
        let rule_version: i64 = row
            .try_get("rule_version")
            .map_err(|_| BindingError::Unavailable)?;
        let plan_version: i64 = row
            .try_get("plan_version")
            .map_err(|_| BindingError::Unavailable)?;
        if stored_key != key
            || stored_write != write_snapshot
            || approval_ref != request.approval_ref
            || approval_version != request.approval_version
            || rule_version != request.rule_version
            || plan_version != request.plan_version
        {
            return Err(BindingError::Conflict);
        }
        let id: String = row.try_get("id").map_err(|_| BindingError::Unavailable)?;
        let state: String = row
            .try_get("state")
            .map_err(|_| BindingError::Unavailable)?;
        // 上一语句返回才证明取得行锁；必须另发语句采样数据库时钟。
        let locked_at = self.locked_clock(&mut tx).await?;
        let claim_until: Option<chrono::DateTime<chrono::Utc>> = row
            .try_get("claim_until")
            .map_err(|_| BindingError::StorageStage("claim_until_decode"))?;
        // 空租约和恰好到期均不是活跃领取。
        let active = claim_until.is_some_and(|until| until > locked_at);
        if state == "conflict" {
            let result: Option<Value> = row
                .try_get("result")
                .map_err(|_| BindingError::Unavailable)?;
            let result = result
                .and_then(|v| serde_json::from_value(v).ok())
                .ok_or(BindingError::Unavailable)?;
            tx.commit().await.map_err(|_| BindingError::Unavailable)?;
            return Ok(Reservation::Existing(result));
        }
        if active {
            let operation_id: Option<String> = row
                .try_get("current_operation_id")
                .map_err(|_| BindingError::Unavailable)?;
            tx.commit().await.map_err(|_| BindingError::Unavailable)?;
            return Ok(Reservation::InProgress {
                binding_id: id,
                operation_id: operation_id.ok_or(BindingError::Unavailable)?,
            });
        }

        let old_operation: Option<String> = row
            .try_get("current_operation_id")
            .map_err(|_| BindingError::Unavailable)?;
        let recovery = state == "submitting" || state == "outcome_unknown";
        let mode = if recovery {
            "readback"
        } else if state == "confirmed" || state == "unchanged" {
            "verify"
        } else if state == "retryable_not_submitted" {
            "submit"
        } else {
            return Err(BindingError::Unavailable);
        };
        let claim = sqlx::query(
            "UPDATE downstream_binding_intents SET state=CASE WHEN $2='submit' THEN 'submitting' ELSE 'outcome_unknown' END,\
                claim_mode=$2,claim_token=gen_random_uuid()::text,current_operation_id=gen_random_uuid()::text,\
                claim_until=$4+($3 * interval '1 second'),result=CASE WHEN $2='submit' THEN NULL ELSE result END,updated_at=$4 \
             WHERE id=$1 RETURNING claim_token,current_operation_id,state,remote_channel_id",
        )
        .bind(&id).bind(mode).bind(CLAIM_LEASE_SECONDS).bind(locked_at).fetch_one(&mut *tx).await.map_err(|_| BindingError::StorageStage("recovery_claim"))?;
        let token: String = claim
            .try_get("claim_token")
            .map_err(|_| BindingError::Unavailable)?;
        let operation_id: String = claim
            .try_get("current_operation_id")
            .map_err(|_| BindingError::Unavailable)?;
        let remote_id: Option<String> = claim
            .try_get("remote_channel_id")
            .map_err(|_| BindingError::Unavailable)?;
        let claimed_state: String = claim
            .try_get("state")
            .map_err(|_| BindingError::Unavailable)?;
        if let Some(old_operation) = old_operation {
            self.audit(
                &mut tx,
                &id,
                &old_operation,
                &claimed_state,
                json!({"event":"claim_replaced_by_fence"}),
            )
            .await?;
        }
        self.audit(
            &mut tx,
            &id,
            &operation_id,
            &claimed_state,
            json!({"event":"claim_acquired","mode":mode,"request_id":request.request_id}),
        )
        .await?;
        tx.commit().await.map_err(|_| BindingError::Unavailable)?;
        let claim_mode = match mode {
            "submit" => ClaimMode::Submit,
            "verify" => ClaimMode::Verify,
            _ => ClaimMode::Readback,
        };
        Ok(Reservation::Claimed(OperationClaim {
            binding_id: id,
            operation_id,
            fencing_token: token,
            mode: claim_mode,
            remote_channel_id: remote_id,
        }))
    }

    async fn transition(
        &self,
        claim: &OperationClaim,
        change: &StateChange,
    ) -> Result<(), BindingError> {
        if change.keep_claim && change.state != BindingState::OutcomeUnknown {
            return Err(BindingError::InvalidRequest);
        }
        let state_name = serde_json::to_value(&change.state)
            .map_err(|_| BindingError::InvalidRequest)?
            .as_str()
            .ok_or(BindingError::InvalidRequest)?
            .to_owned();
        let details =
            json!({"reason":change.reason,"evidence":change.evidence,"simulated":change.simulated});
        let persisted_remote = change
            .remote_id
            .as_deref()
            .or(claim.remote_channel_id.as_deref());
        let result = json!({"state":change.state,"binding_id":claim.binding_id,"operation_id":claim.operation_id,"remote_channel_id":persisted_remote,"reason":change.reason,"simulated":change.simulated,"evidence":change.evidence});
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| BindingError::Unavailable)?;
        // 单独加锁，避免在锁等待前求值租约有效性。
        let locked: Option<String> =
            sqlx::query_scalar("SELECT id FROM downstream_binding_intents WHERE id=$1 FOR UPDATE")
                .bind(&claim.binding_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|_| BindingError::StorageStage("transition_lock"))?;
        if locked.is_none() {
            return Err(BindingError::StaleClaim);
        }
        let locked_at = self.locked_clock(&mut tx).await?;
        let rows=sqlx::query(
            "UPDATE downstream_binding_intents SET state=$4,remote_channel_id=COALESCE($5,remote_channel_id),result=$6,updated_at=$9,\
                claim_until=CASE WHEN $7 THEN $9+($8 * interval '1 second') ELSE NULL END,\
                claim_token=CASE WHEN $7 THEN claim_token ELSE NULL END,\
                claim_mode=CASE WHEN $7 THEN claim_mode ELSE NULL END,\
                current_operation_id=CASE WHEN $7 THEN current_operation_id ELSE NULL END \
             WHERE id=$1 AND current_operation_id=$2 AND claim_token=$3 AND claim_until>$9 \
               AND state IN ('submitting','outcome_unknown')\
               AND (($4 IN ('retryable_not_submitted','conflict') AND state='submitting')\
                    OR ($4 IN ('outcome_unknown','confirmed','unchanged','conflict') AND state='outcome_unknown')\
                    OR ($4 IN ('confirmed','unchanged') AND state='submitting')\
                    OR ($4='outcome_unknown' AND state='submitting'))",
        )
        .bind(&claim.binding_id).bind(&claim.operation_id).bind(&claim.fencing_token).bind(&state_name).bind(persisted_remote).bind(result).bind(change.keep_claim).bind(CLAIM_LEASE_SECONDS).bind(locked_at)
        .execute(&mut *tx).await.map_err(|_|BindingError::StorageStage("state_transition"))?.rows_affected();
        if rows != 1 {
            return Err(BindingError::StaleClaim);
        }
        self.audit(
            &mut tx,
            &claim.binding_id,
            &claim.operation_id,
            &state_name,
            details,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|_| BindingError::StorageStage("state_commit"))?;
        Ok(())
    }
}

impl PostgresBindingStore {
    // 仅在本事务持有所需行锁后调用；事务开始时间不适合判断租约。
    async fn locked_clock(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    ) -> Result<chrono::DateTime<chrono::Utc>, BindingError> {
        sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut **tx)
            .await
            .map_err(|_| BindingError::StorageStage("locked_clock"))
    }

    async fn audit(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        binding_id: &str,
        operation_id: &str,
        state: &str,
        details: Value,
    ) -> Result<(), BindingError> {
        sqlx::query("INSERT INTO downstream_binding_audit(binding_id,operation_id,state,safe_details) VALUES ($1,$2,$3,$4)")
            .bind(binding_id).bind(operation_id).bind(state).bind(details).execute(&mut **tx).await.map_err(|_|BindingError::Unavailable)?;
        Ok(())
    }
}
