-- Catalog owns the projection and the source archive. No changes to access or legacy migration gates.
CREATE TABLE catalog_apw_batches (
    batch text PRIMARY KEY CHECK (batch ~ '^[a-f0-9]{64}$'),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    source_instance text NOT NULL,
    snapshot_id text NOT NULL,
    source_revision text NOT NULL,
    exported_at timestamptz NOT NULL,
    counts jsonb NOT NULL,
    plan text NOT NULL,
    applied_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(source_instance,snapshot_id)
);
CREATE TABLE catalog_apw_rollbacks (
    batch text PRIMARY KEY REFERENCES catalog_apw_batches,
    actor_id bigint NOT NULL,
    instance_id bigint NOT NULL,
    plan text NOT NULL,
    rolled_back_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
-- One immutable receipt per original array position, including edges and unprojected records.
CREATE TABLE catalog_apw_receipts (
    batch text NOT NULL REFERENCES catalog_apw_batches,
    kind text NOT NULL,
    ordinal integer NOT NULL CHECK (ordinal > 0),
    digest text NOT NULL,
    target_id text,
    disposition text NOT NULL CHECK (disposition IN ('created','reused','archived','unresolved')),
    PRIMARY KEY(batch,kind,ordinal)
);
CREATE TABLE catalog_apw_facts (
    batch text NOT NULL,
    kind text NOT NULL,
    ordinal integer NOT NULL,
    data jsonb NOT NULL CHECK (jsonb_typeof(data)='object'),
    PRIMARY KEY(batch,kind,ordinal),
    FOREIGN KEY(batch,kind,ordinal) REFERENCES catalog_apw_receipts
);
CREATE INDEX catalog_apw_channel ON catalog_apw_facts(batch,kind,(data->>'channel_id'));
-- After-images include generated columns, group tags and identity rows, never connection data.
CREATE TABLE catalog_apw_created (
    batch text NOT NULL REFERENCES catalog_apw_batches,
    kind text NOT NULL CHECK (kind IN ('site','grp','line','quote')),
    target_id text NOT NULL,
    after_image jsonb NOT NULL,
    PRIMARY KEY(batch,kind,target_id)
);
CREATE TRIGGER catalog_apw_batch_immutable BEFORE UPDATE OR DELETE ON catalog_apw_batches
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TRIGGER catalog_apw_receipt_immutable BEFORE UPDATE OR DELETE ON catalog_apw_receipts
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TRIGGER catalog_apw_created_immutable BEFORE UPDATE OR DELETE ON catalog_apw_created
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TRIGGER catalog_apw_rollback_immutable BEFORE UPDATE OR DELETE ON catalog_apw_rollbacks
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
