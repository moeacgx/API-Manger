CREATE TABLE finance_ledger_batches (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    source_namespace TEXT NOT NULL CHECK (length(source_namespace) BETWEEN 1 AND 160),
    instance_id TEXT NOT NULL CHECK (length(instance_id) BETWEEN 1 AND 160),
    binding_generation BIGINT NOT NULL CHECK (binding_generation > 0),
    stable_batch_key TEXT NOT NULL CHECK (length(stable_batch_key) BETWEEN 1 AND 200),
    currency CHAR(3) NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    billing_unit TEXT NOT NULL CHECK (billing_unit IN ('million_tokens', 'image')),
    watermark_start BIGINT NOT NULL,
    watermark_end BIGINT NOT NULL CHECK (watermark_end > watermark_start),
    frozen_at BIGINT NOT NULL,
    authorization_state TEXT NOT NULL CHECK (authorization_state IN ('authorized', 'revoked', 'unverified')),
    source_verification TEXT NOT NULL CHECK (source_verification IN ('verified', 'rejected')),
    content JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (source_namespace, instance_id, binding_generation, stable_batch_key)
);

CREATE TABLE finance_ledger_events (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    batch_id BIGINT NOT NULL REFERENCES finance_ledger_batches(id),
    source_namespace TEXT NOT NULL,
    instance_id TEXT NOT NULL,
    binding_generation BIGINT NOT NULL CHECK (binding_generation > 0),
    channel_id TEXT NOT NULL,
    group_id TEXT NOT NULL,
    requested_model TEXT NOT NULL,
    upstream_model TEXT NOT NULL,
    currency CHAR(3) NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    billing_unit TEXT NOT NULL CHECK (billing_unit IN ('million_tokens', 'image')),
    period_start BIGINT NOT NULL,
    period_end BIGINT NOT NULL CHECK (period_end > period_start),
    stable_record_key TEXT NOT NULL CHECK (length(stable_record_key) BETWEEN 1 AND 200),
    record_kind TEXT NOT NULL CHECK (record_kind IN ('request', 'coverage', 'attempt', 'bill')),
    occurred_at BIGINT NOT NULL,
    provenance TEXT NOT NULL CHECK (provenance IN ('synthetic', 'observed')),
    payload JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (source_namespace, instance_id, binding_generation, stable_record_key)
);

CREATE INDEX finance_ledger_scope_page_idx ON finance_ledger_events
    (instance_id, channel_id, group_id, requested_model, upstream_model,
     binding_generation, currency, billing_unit, period_start, period_end,
     occurred_at, stable_record_key);
CREATE INDEX finance_ledger_batch_watermark_idx ON finance_ledger_batches
    (source_namespace, instance_id, binding_generation, watermark_end DESC, id DESC);
