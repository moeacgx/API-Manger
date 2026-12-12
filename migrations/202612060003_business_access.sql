-- 独立追加迁移；旧规则需明确映射每个版本，不按名称推断。
CREATE TABLE access_instance_targets (
    stable_key text PRIMARY KEY CHECK(length(stable_key) BETWEEN 1 AND 200),
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    UNIQUE(stable_key,instance_id)
);
CREATE TABLE intake_rule_scopes (
    rule_id text NOT NULL,
    rule_version bigint NOT NULL,
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    PRIMARY KEY(rule_id,rule_version),
    FOREIGN KEY(rule_id,rule_version) REFERENCES intake_rule_versions(rule_id,version)
);
CREATE TABLE access_business_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    occurred_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    instance_id bigint REFERENCES access_instances(id),
    operation text NOT NULL CHECK(operation IN ('catalog_write','discovery_import','rule_create','rule_update','rule_delete','rule_preview','rule_enqueue','manual_test')),
    schema_version bigint NOT NULL DEFAULT 202612060003
);
CREATE INDEX intake_rule_scopes_instance ON intake_rule_scopes(instance_id,rule_id,rule_version);

CREATE FUNCTION access_reject_scope_change() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'immutable access mapping';
END;
$$;
CREATE TRIGGER access_target_immutable BEFORE UPDATE OR DELETE ON access_instance_targets
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TRIGGER intake_scope_immutable BEFORE UPDATE OR DELETE ON intake_rule_scopes
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
