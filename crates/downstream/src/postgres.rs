use crate::{application::BindingStore, domain::*};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};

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
    async fn reserve(
        &self,
        request: &BindingRequest,
    ) -> Result<(String, Option<BindingResult>), BindingError> {
        let key = serde_json::to_value(&request.key).map_err(|_| BindingError::InvalidRequest)?;
        let safe_request = json!({
            "request_id":request.request_id,
            "channel_name":request.channel_name,"model":request.model,"group":request.group,
            "multiplier":request.multiplier,"confirmed_tags":request.confirmed_tags,
            "authorized":request.authorized,"passed":request.passed,"listed":request.listed,
            "target_permission":request.target_permission,"single_model_single_group":request.single_model_single_group,
            "existing_owner":format!("{:?}",request.existing_owner)
        });
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| BindingError::Unavailable)?;
        let row=sqlx::query("INSERT INTO downstream_binding_intents(key_hash,key_snapshot,approval_ref,request_id,approval_version,rule_version,plan_version,safe_request,state) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'submitting') ON CONFLICT (key_hash) DO NOTHING RETURNING id,state,result")
            .bind(key.to_string()).bind(key.clone()).bind(&request.approval_ref).bind(&request.request_id).bind(request.approval_version)
            .bind(request.rule_version).bind(request.plan_version).bind(safe_request)
            .fetch_optional(&mut *tx).await.map_err(|_|BindingError::Unavailable)?;
        let is_new = row.is_some();
        let mut should_submit = is_new;
        let (id, state, result) = if let Some(row) = row {
            let id: String = row.try_get("id").map_err(|_| BindingError::Unavailable)?;
            let state: String = row
                .try_get("state")
                .map_err(|_| BindingError::Unavailable)?;
            let result: Option<Value> = row
                .try_get("result")
                .map_err(|_| BindingError::Unavailable)?;
            (id, state, result)
        } else {
            let row=sqlx::query("SELECT id,state,result,key_snapshot,approval_ref,approval_version,rule_version,plan_version FROM downstream_binding_intents WHERE key_hash=$1 FOR UPDATE")
                .bind(key.to_string()).fetch_one(&mut *tx).await.map_err(|_|BindingError::Unavailable)?;
            let stored_key: Value = row
                .try_get("key_snapshot")
                .map_err(|_| BindingError::Unavailable)?;
            if stored_key != key {
                return Err(BindingError::Conflict);
            }
            // 同一绑定键的并发重试只允许重新复核；已终态直接回读，不再远端写入。
            let mut state: String = row
                .try_get("state")
                .map_err(|_| BindingError::Unavailable)?;
            let id: String = row.try_get("id").map_err(|_| BindingError::Unavailable)?;
            let result: Option<Value> = row
                .try_get("result")
                .map_err(|_| BindingError::Unavailable)?;
            let old_approval: String = row
                .try_get("approval_ref")
                .map_err(|_| BindingError::Unavailable)?;
            let old_approval_version: i64 = row
                .try_get("approval_version")
                .map_err(|_| BindingError::Unavailable)?;
            let old_rule: i64 = row
                .try_get("rule_version")
                .map_err(|_| BindingError::Unavailable)?;
            let old_plan: i64 = row
                .try_get("plan_version")
                .map_err(|_| BindingError::Unavailable)?;
            if old_approval != request.approval_ref
                || old_approval_version != request.approval_version
                || old_rule != request.rule_version
                || old_plan != request.plan_version
            {
                return Err(BindingError::Conflict);
            }
            if state == "retryable_not_submitted" {
                state = "submitting".into();
                should_submit = true;
                sqlx::query("UPDATE downstream_binding_intents SET state='submitting',result=NULL,updated_at=now() WHERE id=$1").bind(&id).execute(&mut *tx).await.map_err(|_|BindingError::Unavailable)?;
                (id, state, None)
            } else {
                (id, state, result)
            }
        };
        if should_submit {
            sqlx::query("INSERT INTO downstream_binding_audit(binding_id,operation_id,state,safe_details) VALUES ($1,$2,$3,$4)")
                .bind(&id).bind(&request.request_id).bind("intent_recorded").bind(json!({"event":"intent_reserved","key":key,"approval_version":request.approval_version,"rule_version":request.rule_version,"plan_version":request.plan_version}))
                .execute(&mut *tx).await.map_err(|_|BindingError::Unavailable)?;
            sqlx::query("INSERT INTO downstream_binding_audit(binding_id,operation_id,state,safe_details) VALUES ($1,$2,'submitting',$3)")
                .bind(&id).bind(&request.request_id).bind(json!({"event":"serialized_claim"}))
                .execute(&mut *tx).await.map_err(|_|BindingError::Unavailable)?;
        }
        tx.commit().await.map_err(|_| BindingError::Unavailable)?;
        let parsed = result.and_then(|v| serde_json::from_value(v).ok());
        let result = parsed.or_else(|| {
            if should_submit {
                None
            } else {
                let bind_state = match state.as_str() {
                    "submitting" | "outcome_unknown" => BindingState::OutcomeUnknown,
                    "confirmed" => BindingState::Confirmed,
                    "conflict" => BindingState::Conflict,
                    "unchanged" => BindingState::Unchanged,
                    "retryable_not_submitted" => BindingState::RetryableNotSubmitted,
                    _ => BindingState::OutcomeUnknown,
                };
                Some(BindingResult {
                    state: bind_state,
                    binding_id: id.clone(),
                    remote_channel_id: None,
                    reason: Some("existing_intent_requires_readback".into()),
                    simulated: false,
                    evidence: vec![],
                })
            }
        });
        Ok((id, result))
    }

    async fn set_state(
        &self,
        id: &str,
        state: BindingState,
        remote: Option<&str>,
        reason: Option<&str>,
        evidence: &[ReadbackEvidence],
        simulated: bool,
    ) -> Result<(), BindingError> {
        let state_name = serde_json::to_value(&state)
            .map_err(|_| BindingError::InvalidRequest)?
            .as_str()
            .ok_or(BindingError::InvalidRequest)?
            .to_owned();
        let details = json!({"reason":reason,"evidence":evidence});
        // state 由 serde snake_case；响应体仅含可审计的字段与分类原因。
        let result = json!({"state":state,"binding_id":id,"remote_channel_id":remote,"reason":reason,"simulated":simulated,"evidence":evidence});
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| BindingError::Unavailable)?;
        sqlx::query("UPDATE downstream_binding_intents SET state=$2,remote_channel_id=$3,result=$4,updated_at=now() WHERE id=$1")
            .bind(id).bind(&state_name).bind(remote).bind(result).execute(&mut *tx).await.map_err(|_|BindingError::Unavailable)?;
        sqlx::query("INSERT INTO downstream_binding_audit(binding_id,operation_id,state,safe_details) SELECT id,request_id,$2,$3 FROM downstream_binding_intents WHERE id=$1")
            .bind(id).bind(state_name).bind(details).execute(&mut *tx).await.map_err(|_|BindingError::Unavailable)?;
        tx.commit().await.map_err(|_| BindingError::Unavailable)?;
        Ok(())
    }
}
