-- 只登记模拟目标；稳定实例映射和分组必须显式授权，名称不构成权限。
CREATE TABLE downstream_simulation_targets (
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    stable_key text NOT NULL,
    group_id text NOT NULL CHECK(length(group_id) BETWEEN 1 AND 200),
    version bigint NOT NULL DEFAULT 1 CHECK(version > 0),
    enabled boolean NOT NULL DEFAULT false,
    allow_bind boolean NOT NULL DEFAULT false,
    PRIMARY KEY(instance_id,group_id),
    FOREIGN KEY(stable_key,instance_id) REFERENCES access_instance_targets(stable_key,instance_id)
);
CREATE TRIGGER downstream_target_identity_immutable BEFORE UPDATE OF instance_id,stable_key,group_id ON downstream_simulation_targets
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TRIGGER downstream_target_delete_immutable BEFORE DELETE ON downstream_simulation_targets
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TABLE intake_approval_heads (
    job_id text PRIMARY KEY REFERENCES intake_jobs(id),
    current_version bigint NOT NULL DEFAULT 0 CHECK(current_version >= 0)
);
CREATE TABLE intake_approval_versions (
    job_id text NOT NULL REFERENCES intake_approval_heads(job_id),
    version bigint NOT NULL CHECK(version > 0),
    decision text NOT NULL CHECK(decision IN ('approve','reject')),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    actor_version bigint NOT NULL,
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    target_version bigint,
    request_snapshot jsonb,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(job_id,version),
    CHECK((decision='approve' AND request_snapshot IS NOT NULL AND target_version IS NOT NULL)
       OR (decision='reject' AND request_snapshot IS NULL AND target_version IS NULL))
);
CREATE TRIGGER intake_approval_immutable BEFORE UPDATE OR DELETE ON intake_approval_versions
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TABLE intake_binding_tasks (
    job_id text NOT NULL,
    approval_version bigint NOT NULL,
    status text NOT NULL DEFAULT 'queued' CHECK(status IN ('queued','running','retryable','readback','succeeded','review','cancelled')),
    attempts integer NOT NULL DEFAULT 0 CHECK(attempts BETWEEN 0 AND 3),
    claim_token text,
    claim_until timestamptz,
    result jsonb,
    reason text,
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(job_id,approval_version),
    FOREIGN KEY(job_id,approval_version) REFERENCES intake_approval_versions(job_id,version),
    CHECK((status='running' AND claim_token IS NOT NULL AND claim_until IS NOT NULL)
       OR (status<>'running' AND claim_token IS NULL AND claim_until IS NULL))
);
CREATE INDEX intake_binding_tasks_queue ON intake_binding_tasks(status,updated_at);
CREATE TABLE intake_approval_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    job_id text NOT NULL,
    approval_version bigint NOT NULL,
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    event text NOT NULL CHECK(event IN ('approve','reject','review','binding_result','submit_permitted')),
    safe_details jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY(job_id,approval_version) REFERENCES intake_approval_versions(job_id,version)
);
