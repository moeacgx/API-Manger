-- Human-confirmed vendor facts are independent of use taxonomy and upstream routing groups.
CREATE TABLE catalog_vendors (
    key text PRIMARY KEY CHECK (key ~ '^[a-z][a-z0-9_]{0,63}$' AND key <> 'unknown'),
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 200),
    evidence_url text NOT NULL CHECK (length(evidence_url) BETWEEN 1 AND 2048),
    active boolean NOT NULL DEFAULT true,
    actor_id bigint NOT NULL REFERENCES access_users(id),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

CREATE TABLE catalog_group_model_vendors (
    group_id text NOT NULL REFERENCES catalog_groups(id),
    model_key text NOT NULL CHECK (length(model_key) BETWEEN 1 AND 200),
    vendor_key text REFERENCES catalog_vendors(key),
    state text NOT NULL CHECK (state IN ('confirmed','needs_review')),
    evidence_url text,
    version bigint NOT NULL CHECK (version > 0),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(group_id,model_key),
    CHECK ((state='confirmed' AND vendor_key IS NOT NULL AND evidence_url IS NOT NULL)
        OR (state='needs_review' AND vendor_key IS NULL))
);
ALTER TABLE catalog_group_model_vendors
    ADD CONSTRAINT catalog_group_model_vendor_evidence_url
    CHECK (evidence_url IS NULL OR length(evidence_url) BETWEEN 1 AND 2048);

CREATE TABLE catalog_group_model_vendor_history (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    group_id text NOT NULL REFERENCES catalog_groups(id),
    model_key text NOT NULL,
    vendor_key text REFERENCES catalog_vendors(key),
    state text NOT NULL CHECK (state IN ('confirmed','needs_review')),
    evidence_url text,
    version bigint NOT NULL CHECK (version > 0),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX catalog_group_model_vendor_history_lookup
    ON catalog_group_model_vendor_history(group_id,model_key,version DESC);
CREATE TRIGGER catalog_group_model_vendor_history_immutable
    BEFORE UPDATE OR DELETE ON catalog_group_model_vendor_history
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();

-- Exact, case-sensitive lookup. A public display name is its own namespace, never a model ID.
-- Each correction appends a revision. There is no last-writer-wins importer.
CREATE TABLE catalog_model_vendor_rules (
    namespace text NOT NULL CHECK (namespace IN ('model_key','public_name')),
    identifier text COLLATE "C" NOT NULL CHECK (length(identifier) BETWEEN 1 AND 200),
    version bigint NOT NULL CHECK (version BETWEEN 1 AND 9007199254740991),
    vendor_key text REFERENCES catalog_vendors(key),
    evidence_url text CHECK (length(evidence_url) BETWEEN 1 AND 2048),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(namespace,identifier,version),
    CHECK ((vendor_key IS NULL) = (evidence_url IS NULL))
);
CREATE TRIGGER catalog_model_vendor_rule_immutable BEFORE UPDATE OR DELETE ON catalog_model_vendor_rules
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE VIEW catalog_latest_model_vendor AS
    SELECT DISTINCT ON (namespace,identifier) namespace,identifier,version,vendor_key,evidence_url
    FROM catalog_model_vendor_rules ORDER BY namespace,identifier,version DESC;
