-- 工作台只保存脱敏的既有审批事实；不保存会话、聊天正文或外部凭据。
CREATE TABLE ops_agent_settings (
    instance_id bigint PRIMARY KEY REFERENCES access_instances(id),
    enabled boolean NOT NULL DEFAULT false,
    preview_ttl_minutes integer NOT NULL DEFAULT 15 CHECK(preview_ttl_minutes IN (15,30,60)),
    revision bigint NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
    updated_by bigint NOT NULL REFERENCES access_users(id),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE ops_agent_runs (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    job_id text NOT NULL REFERENCES intake_jobs(id),
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    revision bigint NOT NULL DEFAULT 1 CHECK(revision BETWEEN 1 AND 9007199254740991),
    status text NOT NULL DEFAULT 'previewed' CHECK(status IN ('previewed','awaiting_approval','queued','rejected')),
    created_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    setting_revision bigint NOT NULL CHECK(setting_revision > 0),
    requester_id bigint NOT NULL REFERENCES access_users(id),
    submitted_by bigint REFERENCES access_users(id),
    decided_by bigint REFERENCES access_users(id),
    job_ref jsonb NOT NULL CHECK(octet_length(job_ref::text)<=32768),
    facts_snapshot jsonb NOT NULL CHECK(octet_length(facts_snapshot::text)<=262144),
    approval_version bigint,
    FOREIGN KEY(job_id,approval_version) REFERENCES intake_approval_versions(job_id,version),
    CHECK(expires_at > created_at),
    CHECK((status='queued' AND approval_version=1 AND decided_by IS NOT NULL)
       OR (status<>'queued' AND approval_version IS NULL))
);
CREATE INDEX ops_agent_runs_visible ON ops_agent_runs(instance_id,created_at DESC,id DESC);
CREATE UNIQUE INDEX ops_agent_run_consumed_approval ON ops_agent_runs(job_id,approval_version) WHERE approval_version IS NOT NULL;
CREATE TABLE ops_agent_run_events (
    run_id text NOT NULL REFERENCES ops_agent_runs(id),
    kind text NOT NULL CHECK(kind IN ('matched','tags_checked','group_proposed','submitted','approved','rejected')),
    at timestamptz NOT NULL,
    PRIMARY KEY(run_id,kind)
);
