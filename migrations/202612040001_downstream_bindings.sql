-- 模型绑定意图与审计由 downstream crate 独占写入；不保存凭据或远端响应原文。
CREATE TABLE downstream_binding_intents (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    key_hash text NOT NULL UNIQUE,
    key_snapshot jsonb NOT NULL,
    approval_ref text NOT NULL,
    request_id text NOT NULL,
    approval_version bigint NOT NULL CHECK (approval_version > 0),
    rule_version bigint NOT NULL CHECK (rule_version > 0),
    plan_version bigint NOT NULL CHECK (plan_version > 0),
    safe_request jsonb NOT NULL,
    state text NOT NULL CHECK (state IN ('intent_recorded','submitting','outcome_unknown','confirmed','conflict','unchanged','retryable_not_submitted')),
    remote_channel_id text,
    result jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE downstream_binding_audit (
    id bigserial PRIMARY KEY,
    binding_id text NOT NULL REFERENCES downstream_binding_intents(id),
    operation_id text NOT NULL,
    state text NOT NULL,
    safe_details jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX downstream_binding_audit_by_binding ON downstream_binding_audit(binding_id, id);
