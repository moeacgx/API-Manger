-- 独立迁移应用账本；不修改历史迁移及目录业务数据。
CREATE TABLE legacy_migration_controls (
    scope text PRIMARY KEY CHECK(scope ~ '^[a-z][a-z0-9_]{0,63}$'),
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    enabled boolean NOT NULL DEFAULT false,
    version bigint NOT NULL DEFAULT 1 CHECK(version>0)
);
CREATE FUNCTION legacy_migration_control_version() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.scope <> OLD.scope OR NEW.instance_id <> OLD.instance_id THEN
        RAISE EXCEPTION 'immutable migration scope';
    END IF;
    NEW.version := OLD.version + 1;
    RETURN NEW;
END;
$$;
CREATE TRIGGER legacy_migration_control_version BEFORE UPDATE ON legacy_migration_controls
    FOR EACH ROW EXECUTE FUNCTION legacy_migration_control_version();
CREATE TABLE legacy_migration_batches (
    operation_key text PRIMARY KEY CHECK (length(operation_key) BETWEEN 1 AND 128),
    plan_id text NOT NULL CHECK (length(plan_id) BETWEEN 1 AND 128),
    input_sha256 text NOT NULL CHECK (input_sha256 ~ '^[0-9a-f]{64}$'),
    approved_item_keys jsonb NOT NULL CHECK (jsonb_typeof(approved_item_keys) = 'array'),
    scope text NOT NULL REFERENCES legacy_migration_controls(scope),
    control_version bigint NOT NULL CHECK(control_version>0),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    approval_sha256 text NOT NULL,
    preview_id text NOT NULL,
    status text NOT NULL CHECK (status IN ('previewed','applying','paused','complete','rollback_previewed','rolled_back')),
    cursor_key integer NOT NULL DEFAULT 0 CHECK(cursor_key BETWEEN 0 AND 100),
    schema_version bigint NOT NULL DEFAULT 202612070121,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

CREATE TABLE legacy_migration_receipts (
    operation_key text NOT NULL REFERENCES legacy_migration_batches(operation_key),
    item_key text NOT NULL CHECK (length(item_key) BETWEEN 1 AND 512),
    item_sha256 text NOT NULL CHECK (item_sha256 ~ '^[0-9a-f]{64}$'),
    ordinal integer NOT NULL CHECK(ordinal BETWEEN 0 AND 99),
    planned jsonb NOT NULL,
    outcome text NOT NULL CHECK (outcome IN ('pending','applied','review','conflict','failed','rolled_back','skipped')),
    object_ref text,
    before_version bigint,
    after_version bigint,
    reason_code text,
    receipt jsonb NOT NULL CHECK (jsonb_typeof(receipt) = 'object'),
    rollback_state text CHECK(rollback_state IN ('done','blocked')),
    rollback_reason text,
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (operation_key, item_key),
    UNIQUE(operation_key, ordinal),
    CHECK (before_version IS NULL OR before_version > 0),
    CHECK (after_version IS NULL OR after_version > 0),
    CHECK (object_ref IS NULL OR length(object_ref) BETWEEN 1 AND 200),
    CHECK (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$')
);

CREATE INDEX legacy_migration_receipts_outcome
    ON legacy_migration_receipts(operation_key, outcome, item_key COLLATE "C");

-- 固定失败码单独追加；重启重试不覆盖上一次失败或已经完成的证据。
CREATE TABLE legacy_migration_failures (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    operation_key text NOT NULL REFERENCES legacy_migration_batches(operation_key),
    item_key text,
    code text NOT NULL CHECK(code ~ '^[a-z][a-z0-9_]{0,63}$'),
    occurred_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
