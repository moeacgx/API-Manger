-- 服务端预登记的财务只读范围；应用无 HTTP 写入口，访问绑定到正式访问实例。
CREATE TABLE finance_read_targets (
    target_key TEXT PRIMARY KEY REFERENCES access_instance_targets(stable_key),
    instance_id BIGINT NOT NULL,
    ledger_instance_id TEXT NOT NULL CHECK (length(ledger_instance_id) BETWEEN 1 AND 160),
    channel_id TEXT NOT NULL CHECK (length(channel_id) BETWEEN 1 AND 160),
    group_id TEXT NOT NULL CHECK (length(group_id) BETWEEN 1 AND 160),
    requested_model TEXT NOT NULL CHECK (length(requested_model) BETWEEN 1 AND 256),
    upstream_model TEXT NOT NULL CHECK (length(upstream_model) BETWEEN 1 AND 256),
    purpose TEXT NOT NULL CHECK (length(purpose) BETWEEN 1 AND 80),
    binding_generation BIGINT NOT NULL CHECK (binding_generation > 0),
    billing_unit TEXT NOT NULL CHECK (billing_unit IN ('million_tokens','image')),
    currency CHAR(3) NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    period_start BIGINT NOT NULL,
    period_end BIGINT NOT NULL CHECK (period_end > period_start),
    registration_revision BIGINT NOT NULL CHECK (registration_revision > 0),
    provenance TEXT NOT NULL CHECK (provenance IN ('synthetic','observed')),
    max_age_seconds BIGINT NOT NULL CHECK (max_age_seconds BETWEEN 1 AND 86400),
    billing_rules JSONB NOT NULL CHECK (jsonb_typeof(billing_rules)='array' AND jsonb_array_length(billing_rules)<=32),
    exchange_rates JSONB NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(exchange_rates)='array' AND jsonb_array_length(exchange_rates)<=32),
    low_margin NUMERIC NOT NULL DEFAULT 0.1 CHECK (low_margin BETWEEN 0 AND 1),
    cache_deviation NUMERIC NOT NULL DEFAULT 0.5 CHECK (cache_deviation BETWEEN 0 AND 100),
    minimum_samples INTEGER NOT NULL DEFAULT 3 CHECK (minimum_samples BETWEEN 1 AND 10000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (target_key, instance_id) REFERENCES access_instance_targets(stable_key, instance_id)
);
CREATE TABLE finance_read_sources (
    target_key TEXT NOT NULL REFERENCES finance_read_targets(target_key),
    source_namespace TEXT NOT NULL CHECK (length(source_namespace) BETWEEN 1 AND 160),
    evidence_side TEXT NOT NULL CHECK (evidence_side IN ('downstream','upstream')),
    PRIMARY KEY (target_key, source_namespace, evidence_side)
);
CREATE INDEX finance_read_target_instance_idx ON finance_read_targets(instance_id, target_key);
CREATE FUNCTION finance_read_registration_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'finance read registrations are managed out of band';
END;
$$;
CREATE TRIGGER finance_read_targets_immutable BEFORE UPDATE OR DELETE ON finance_read_targets
    FOR EACH ROW EXECUTE FUNCTION finance_read_registration_immutable();
CREATE TRIGGER finance_read_sources_immutable BEFORE UPDATE OR DELETE ON finance_read_sources
    FOR EACH ROW EXECUTE FUNCTION finance_read_registration_immutable();
