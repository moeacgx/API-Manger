-- access 独占；上游目标是内部身份，不保存 URL 或显示名称。
CREATE TABLE access_credential_targets (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    instance_id bigint NOT NULL REFERENCES access_instances,
    enabled boolean NOT NULL DEFAULT true,
    UNIQUE (id, instance_id)
);
CREATE SEQUENCE access_credential_ids;
CREATE TABLE access_credential_grants (
    actor_id bigint NOT NULL REFERENCES access_users ON DELETE CASCADE,
    instance_id bigint NOT NULL REFERENCES access_instances,
    target_id bigint,
    purpose text NOT NULL CHECK (purpose IN ('upstream_admin','model_test','downstream_admin')),
    CHECK ((purpose = 'downstream_admin') = (target_id IS NULL)),
    FOREIGN KEY (target_id, instance_id) REFERENCES access_credential_targets(id, instance_id),
    UNIQUE NULLS NOT DISTINCT (actor_id, instance_id, target_id, purpose)
);
-- 授权变更也只记录内部标识和固定结论。
CREATE TABLE access_credential_grant_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    actor_id bigint NOT NULL,
    grantee_id bigint NOT NULL,
    instance_id bigint NOT NULL,
    target_id bigint,
    purpose text NOT NULL,
    granted boolean NOT NULL,
    occurred_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE access_credentials (
    id bigint PRIMARY KEY DEFAULT nextval('access_credential_ids'),
    purpose text NOT NULL CHECK (purpose IN ('upstream_admin','model_test','downstream_admin')),
    instance_id bigint NOT NULL REFERENCES access_instances,
    target_id bigint REFERENCES access_credential_targets,
    version bigint NOT NULL CHECK (version > 0),
    key_version integer NOT NULL CHECK (key_version > 0),
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext bytea NOT NULL CHECK (octet_length(ciphertext) BETWEEN 17 AND 16400),
    CHECK ((purpose = 'downstream_admin') = (target_id IS NULL)),
    FOREIGN KEY (target_id, instance_id) REFERENCES access_credential_targets(id, instance_id),
    UNIQUE NULLS NOT DISTINCT (purpose, instance_id, target_id)
);
CREATE TABLE access_credential_operations (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    actor_id bigint,
    credential_id bigint NOT NULL,
    purpose text NOT NULL CHECK (purpose IN ('upstream_admin','model_test','downstream_admin')),
    instance_id bigint NOT NULL,
    target_id bigint,
    expected_version bigint NOT NULL CHECK (expected_version >= 0),
    committed_version bigint,
    result text NOT NULL CHECK (result IN ('validating','succeeded','unauthenticated','forbidden','stale_version','rejected','timed_out','unproven','unavailable','invalid_input','crypto_failed')),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    finished_at timestamptz,
    CHECK ((result = 'succeeded') = (committed_version IS NOT NULL))
);
CREATE INDEX access_credential_operations_pending ON access_credential_operations(created_at) WHERE result = 'validating';
