CREATE TABLE intake_trials (
    job_id text PRIMARY KEY REFERENCES quality_jobs(id),
    rule_id text NOT NULL,
    rule_version bigint NOT NULL,
    actor_id bigint NOT NULL REFERENCES access_users(id),
    line_id text NOT NULL REFERENCES catalog_lines(id),
    account_id text NOT NULL REFERENCES catalog_upstream_accounts(id),
    plan_key text NOT NULL,
    plan_version bigint NOT NULL,
    target jsonb NOT NULL,
    facts jsonb NOT NULL,
    observation_seconds integer NOT NULL CHECK (observation_seconds BETWEEN 0 AND 604800),
    stopped_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY(rule_id,rule_version) REFERENCES intake_rule_versions(rule_id,version),
    FOREIGN KEY(plan_key,plan_version) REFERENCES quality_plan_versions(plan_key,version),
    UNIQUE(line_id,target,plan_key,plan_version)
);
CREATE INDEX intake_trials_actor ON intake_trials(actor_id,created_at DESC);
