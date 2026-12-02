-- 入库模块独占写权；规则历史和方案版本不可覆盖，目录事实仅引用、不复制写回。
CREATE TABLE intake_rules (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    current_version bigint NOT NULL DEFAULT 1 CHECK (current_version > 0)
);
CREATE TABLE intake_plans (
    key text NOT NULL,
    version bigint NOT NULL CHECK (version > 0),
    spec jsonb NOT NULL,
    PRIMARY KEY(key,version)
);
CREATE TABLE intake_rule_versions (
    rule_id text NOT NULL REFERENCES intake_rules(id),
    version bigint NOT NULL CHECK (version > 0),
    spec jsonb NOT NULL,
    deleted boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(rule_id,version)
);
ALTER TABLE intake_rules ADD CONSTRAINT intake_current_version
    FOREIGN KEY(id,current_version) REFERENCES intake_rule_versions(rule_id,version)
    DEFERRABLE INITIALLY DEFERRED;
CREATE TABLE intake_jobs (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    dedupe_key text NOT NULL UNIQUE,
    source text NOT NULL CHECK (source IN ('rule','manual')),
    rule_id text,
    rule_version bigint,
    site_id text NOT NULL REFERENCES catalog_sites(id),
    line_id text NOT NULL REFERENCES catalog_lines(id),
    status text NOT NULL CHECK (status IN ('queued','running','passed_pending_confirmation','failed','blocked','not_applicable')),
    payload jsonb NOT NULL,
    claim_token text,
    lease_until timestamptz,
    attempts integer NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY(rule_id,rule_version) REFERENCES intake_rule_versions(rule_id,version),
    CHECK ((source='rule' AND rule_id IS NOT NULL AND rule_version IS NOT NULL)
        OR (source='manual' AND rule_id IS NULL AND rule_version IS NULL)),
    CHECK ((status='running' AND claim_token IS NOT NULL AND lease_until IS NOT NULL)
        OR (status<>'running' AND claim_token IS NULL AND lease_until IS NULL))
);
CREATE INDEX intake_jobs_claim ON intake_jobs(status,lease_until,created_at,id);
CREATE INDEX intake_jobs_filter ON intake_jobs(rule_id,site_id,status,created_at DESC);
-- 逐轮结果随 payload 原子持久化。已保存轮次在恢复时保留，领取令牌作为写入隔离栅栏。

-- 执行保存固定目录范围、游标和逐线路结论，响应只分页读取。
CREATE TABLE intake_executions (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    request_key text NOT NULL UNIQUE,
    rule_id text NOT NULL,
    rule_version bigint NOT NULL,
    catalog_snapshot text NOT NULL,
    total bigint NOT NULL CHECK(total>=0),
    processed bigint NOT NULL DEFAULT 0 CHECK(processed>=0 AND processed<=total),
    created bigint NOT NULL DEFAULT 0,
    reused bigint NOT NULL DEFAULT 0,
    excluded bigint NOT NULL DEFAULT 0,
    cursor_group text,
    cursor_line text,
    status text NOT NULL DEFAULT 'queued' CHECK(status IN ('queued','running','completed','blocked')),
    reasons jsonb NOT NULL DEFAULT '[]',
    claim_token text,
    lease_until timestamptz,
    attempts integer NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY(rule_id,rule_version) REFERENCES intake_rule_versions(rule_id,version),
    CHECK(created+reused+excluded=processed),
    CHECK((status='running' AND claim_token IS NOT NULL AND lease_until IS NOT NULL)
        OR (status<>'running' AND claim_token IS NULL AND lease_until IS NULL))
);
CREATE INDEX intake_executions_claim ON intake_executions(status,lease_until,created_at,id);
CREATE TABLE intake_execution_items (
    execution_id text NOT NULL REFERENCES intake_executions(id),
    ordinal bigint NOT NULL CHECK(ordinal>0),
    line_id text NOT NULL,
    payload jsonb NOT NULL,
    PRIMARY KEY(execution_id,line_id),
    UNIQUE(execution_id,ordinal)
);
