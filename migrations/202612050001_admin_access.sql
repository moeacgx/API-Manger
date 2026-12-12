-- access 模块独占这些表；单组织安装，实例 ID 与显示名称严格分离。
CREATE TABLE access_users (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    login text NOT NULL UNIQUE CHECK (login ~ '^[a-z0-9_.-]{1,64}$'),
    password_hash text NOT NULL,
    role text NOT NULL CHECK (role IN ('administrator','reader','configurator','approver','agent')),
    enabled boolean NOT NULL DEFAULT true,
    session_version bigint NOT NULL DEFAULT 1
);
CREATE TABLE access_initialization (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    initialized_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE access_instances (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    display_name text NOT NULL,
    enabled boolean NOT NULL DEFAULT true
);
CREATE TABLE access_grants (
    actor_id bigint NOT NULL REFERENCES access_users ON DELETE CASCADE,
    instance_id bigint NOT NULL REFERENCES access_instances ON DELETE CASCADE,
    permission text NOT NULL CHECK (permission IN ('read','configure','approve_bind','agent_execute')),
    PRIMARY KEY (actor_id, instance_id, permission)
);
CREATE TABLE access_sessions (
    token_digest text PRIMARY KEY CHECK (token_digest ~ '^[0-9a-f]{64}$'),
    actor_id bigint NOT NULL REFERENCES access_users ON DELETE CASCADE,
    session_version bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX access_sessions_actor ON access_sessions(actor_id);
CREATE TABLE access_login_budget (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    window_started_at timestamptz NOT NULL DEFAULT now(),
    attempts integer NOT NULL DEFAULT 0
);
INSERT INTO access_login_budget(singleton) VALUES (true);
CREATE TABLE access_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    occurred_at timestamptz NOT NULL DEFAULT now(),
    actor_id bigint REFERENCES access_users ON DELETE SET NULL,
    event text NOT NULL CHECK (event IN ('initialized','login_succeeded','login_failed','logout')),
    scope text NOT NULL DEFAULT 'installation' CHECK (scope = 'installation'),
    schema_version bigint NOT NULL DEFAULT 202612050001
);
