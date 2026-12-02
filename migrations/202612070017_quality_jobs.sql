-- 正式质量队列独立于模拟入库；旧迁移不改写。
CREATE TABLE quality_targets (
    line_id text PRIMARY KEY REFERENCES catalog_lines(id),
    current_version bigint NOT NULL CHECK(current_version > 0)
);
-- 仅受信服务端登记；没有浏览器写接口。此表没有 URL、密钥或客户正文。
CREATE TABLE quality_target_versions (
    line_id text NOT NULL REFERENCES quality_targets(line_id),
    version bigint NOT NULL CHECK(version > 0),
    instance_id bigint REFERENCES access_instances(id),
    snapshot jsonb NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY(line_id,version)
);
ALTER TABLE quality_targets ADD CONSTRAINT quality_current_target FOREIGN KEY(line_id,current_version)
    REFERENCES quality_target_versions(line_id,version) DEFERRABLE INITIALLY DEFERRED;
CREATE TABLE quality_plans (
    key text PRIMARY KEY CHECK(key ~ '^[a-z][a-z0-9_]{0,63}$'),
    current_version bigint NOT NULL CHECK(current_version>0),
    owner_id bigint NOT NULL REFERENCES access_users(id),
    requests_reserved bigint NOT NULL DEFAULT 0 CHECK(requests_reserved>=0),
    tokens_reserved bigint NOT NULL DEFAULT 0 CHECK(tokens_reserved>=0),
    cost_reserved bigint NOT NULL DEFAULT 0 CHECK(cost_reserved>=0),
    next_due_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE quality_plan_versions (
    plan_key text NOT NULL REFERENCES quality_plans(key),
    version bigint NOT NULL CHECK(version>0),
    spec jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(plan_key,version)
);
ALTER TABLE quality_plans ADD CONSTRAINT quality_current_plan FOREIGN KEY(key,current_version)
    REFERENCES quality_plan_versions(plan_key,version) DEFERRABLE INITIALLY DEFERRED;
-- 每版范围从服务端关联推导并冻结，客户端不能填写 instance_id。
CREATE TABLE quality_plan_scopes (
    plan_key text NOT NULL,
    version bigint NOT NULL,
    line_id text NOT NULL REFERENCES catalog_lines(id),
    instance_id bigint REFERENCES access_instances(id),
    PRIMARY KEY(plan_key,version,line_id),
    FOREIGN KEY(plan_key,version) REFERENCES quality_plan_versions(plan_key,version)
);
CREATE TABLE quality_operations (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    plan_key text NOT NULL,
    plan_version bigint NOT NULL,
    operation_key text NOT NULL CHECK(length(operation_key) BETWEEN 1 AND 128),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    periodic boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(plan_key,operation_key),
    FOREIGN KEY(plan_key,plan_version) REFERENCES quality_plan_versions(plan_key,version)
);
CREATE TABLE quality_line_budgets (
    plan_key text NOT NULL REFERENCES quality_plans(key),
    line_id text NOT NULL REFERENCES catalog_lines(id),
    requests_reserved bigint NOT NULL DEFAULT 0 CHECK(requests_reserved>=0),
    tokens_reserved bigint NOT NULL DEFAULT 0 CHECK(tokens_reserved>=0),
    cost_reserved bigint NOT NULL DEFAULT 0 CHECK(cost_reserved>=0),
    PRIMARY KEY(plan_key,line_id)
);
CREATE TABLE quality_jobs (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    operation_id text NOT NULL REFERENCES quality_operations(id),
    plan_key text NOT NULL,
    plan_version bigint NOT NULL,
    line_id text NOT NULL REFERENCES catalog_lines(id),
    target_version bigint,
    snapshot jsonb,
    status text NOT NULL CHECK(status IN ('queued','running','completed','blocked','cancelled','unknown','budget_exhausted','superseded','expired')),
    reason text NOT NULL,
    round integer NOT NULL DEFAULT 1 CHECK(round BETWEEN 1 AND 21),
    fence bigint NOT NULL DEFAULT 0,
    lease_until timestamptz,
    next_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    requests_reserved bigint NOT NULL DEFAULT 0,
    tokens_reserved bigint NOT NULL DEFAULT 0,
    cost_reserved bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(operation_id,line_id),
    FOREIGN KEY(plan_key,plan_version) REFERENCES quality_plan_versions(plan_key,version),
    FOREIGN KEY(line_id,target_version) REFERENCES quality_target_versions(line_id,version)
);
CREATE INDEX quality_ready ON quality_jobs(next_at,plan_key) WHERE status IN ('queued','running');
CREATE TABLE quality_requests (
    job_id text NOT NULL REFERENCES quality_jobs(id),
    round integer NOT NULL,
    sample_key text NOT NULL,
    fence bigint NOT NULL,
    reserved_tokens bigint NOT NULL CHECK(reserved_tokens>0),
    reserved_cost bigint NOT NULL CHECK(reserved_cost>0),
    committed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(job_id,round,sample_key)
);
-- 先提交请求意图再发送；任何未知结果都保留全额预留，无自动计费重试。
CREATE TABLE quality_rounds (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    job_id text NOT NULL REFERENCES quality_jobs(id),
    round integer NOT NULL,
    fence bigint NOT NULL,
    source text NOT NULL CHECK(source IN ('authorized_trial','protocol_fixture','simulation')),
    outcome text NOT NULL,
    evidence jsonb NOT NULL,
    snapshot jsonb NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(job_id,round)
);
CREATE INDEX quality_history ON quality_rounds(recorded_at,id);
CREATE TABLE quality_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    actor_id bigint NOT NULL REFERENCES access_users(id),
    plan_key text NOT NULL REFERENCES quality_plans(key),
    version bigint NOT NULL,
    operation text NOT NULL CHECK(operation IN ('save','enqueue','cancel')),
    resource_id text NOT NULL,
    occurred_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TRIGGER quality_target_immutable BEFORE UPDATE OR DELETE ON quality_target_versions FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TRIGGER quality_plan_immutable BEFORE UPDATE OR DELETE ON quality_plan_versions FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TRIGGER quality_scope_immutable BEFORE UPDATE OR DELETE ON quality_plan_scopes FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TRIGGER quality_round_immutable BEFORE UPDATE OR DELETE ON quality_rounds FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TRIGGER quality_request_immutable BEFORE UPDATE OR DELETE ON quality_requests FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
