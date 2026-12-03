-- Scope fence is a durable tombstone: revoked scopes cannot be re-created by ingest.
CREATE TABLE finance_ledger_source_fences (
    source_namespace TEXT NOT NULL,
    instance_id TEXT NOT NULL,
    binding_generation BIGINT NOT NULL CHECK (binding_generation > 0),
    authorized BOOLEAN NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (source_namespace, instance_id, binding_generation)
);

INSERT INTO finance_ledger_source_fences
    (source_namespace, instance_id, binding_generation, authorized)
SELECT source_namespace, instance_id, binding_generation, bool_and(authorization_state='authorized')
FROM finance_ledger_batches
GROUP BY source_namespace, instance_id, binding_generation;

CREATE INDEX finance_ledger_scope_page_v2_idx ON finance_ledger_events
    (instance_id, channel_id, group_id, requested_model, upstream_model,
     binding_generation, currency, billing_unit, period_start, period_end,
     occurred_at, source_namespace, stable_record_key);
