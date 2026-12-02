-- 设置命令独占版本；授权撤回保留用户版本，防止撤回/重授的 ABA。
ALTER TABLE access_users ADD COLUMN management_version bigint NOT NULL DEFAULT 1 CHECK(management_version > 0);
ALTER TABLE access_instances ADD COLUMN version bigint NOT NULL DEFAULT 1 CHECK(version > 0);
ALTER TABLE access_credential_targets ADD COLUMN version bigint NOT NULL DEFAULT 1 CHECK(version > 0);
ALTER TABLE access_credentials ADD COLUMN revoked boolean NOT NULL DEFAULT false;
CREATE TABLE access_setup_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    actor_id bigint NOT NULL REFERENCES access_users,
    operation text NOT NULL CHECK(operation IN ('instance_create','instance_update','user_create','user_update','password_reset','instance_grant','target_create','target_update','credential_grant','credential_revoke')),
    object_kind text NOT NULL CHECK(object_kind IN ('instance','user','target','credential')),
    object_id bigint NOT NULL,
    instance_id bigint REFERENCES access_instances,
    target_id bigint REFERENCES access_credential_targets,
    grantee_id bigint REFERENCES access_users,
    capability text CHECK(capability IN ('read','configure','approve_bind','upstream_admin','model_test','downstream_admin')),
    granted boolean,
    expected_version bigint NOT NULL CHECK(expected_version >= 0),
    committed_version bigint NOT NULL CHECK(committed_version > expected_version),
    result_code text NOT NULL DEFAULT 'succeeded' CHECK(result_code = 'succeeded'),
    occurred_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    schema_version bigint NOT NULL DEFAULT 202612070001
);
