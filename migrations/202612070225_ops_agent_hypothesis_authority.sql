-- 服务端持有的不透明能力对象只携带数据库身份；本迁移绝不保存共享密钥。
ALTER TABLE ops_knowledge_catalog_targets
    ADD CONSTRAINT ops_knowledge_catalog_target_agent_scope
    UNIQUE (selector, instance_id, target_version, group_id, line_id,
            request_model, expected_model, mapping_version);

CREATE TABLE ops_knowledge_agent_authorities (
    agent_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    selector uuid NOT NULL,
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    target_version bigint NOT NULL CHECK (target_version > 0),
    group_id text NOT NULL,
    line_id text NOT NULL,
    request_model text NOT NULL,
    expected_model text NOT NULL,
    mapping_version text NOT NULL,
    entry_id text CHECK(entry_id ~ '^[a-zA-Z0-9_:-]{1,96}$'),
    purpose text NOT NULL CHECK (purpose = 'knowledge_hypothesis'),
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CHECK(expires_at>created_at AND expires_at<=created_at+interval '1 hour'),
    FOREIGN KEY (selector, instance_id, target_version, group_id, line_id,
                 request_model, expected_model, mapping_version)
        REFERENCES ops_knowledge_catalog_targets
            (selector, instance_id, target_version, group_id, line_id,
             request_model, expected_model, mapping_version)
);

-- 来源使用许可与知识写动作分开存储、分别撤回和审计。
CREATE TABLE ops_knowledge_agent_action_grants (
    agent_id uuid PRIMARY KEY REFERENCES ops_knowledge_agent_authorities(agent_id),
    purpose text NOT NULL CHECK (purpose = 'knowledge_hypothesis'),
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz
);
CREATE TABLE ops_knowledge_agent_source_grants (
    agent_id uuid PRIMARY KEY REFERENCES ops_knowledge_agent_authorities(agent_id),
    purpose text NOT NULL CHECK (purpose = 'knowledge_hypothesis_source_use'),
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz
);
CREATE TABLE ops_knowledge_agent_authority_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    agent_id uuid NOT NULL REFERENCES ops_knowledge_agent_authorities(agent_id),
    selector uuid NOT NULL REFERENCES ops_knowledge_catalog_targets(selector),
    event text NOT NULL CHECK
        (event IN ('granted', 'source_granted', 'source_revoked', 'agent_revoked')),
    purpose text NOT NULL CHECK (purpose IN
        ('knowledge_hypothesis', 'knowledge_hypothesis_source_use')),
    occurred_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX ops_knowledge_agent_live
    ON ops_knowledge_agent_authorities(selector, instance_id, agent_id)
    WHERE revoked_at IS NULL;

CREATE FUNCTION ops_knowledge_agent_revoke_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'immutable agent authority';
    END IF;
    IF (to_jsonb(NEW) - 'revoked_at') IS DISTINCT FROM
       (to_jsonb(OLD) - 'revoked_at')
       OR OLD.revoked_at IS NOT NULL OR NEW.revoked_at IS NULL THEN
        RAISE EXCEPTION 'agent authority can only be revoked once';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER ops_knowledge_agent_authority_guard
    BEFORE UPDATE OR DELETE ON ops_knowledge_agent_authorities
    FOR EACH ROW EXECUTE FUNCTION ops_knowledge_agent_revoke_guard();
CREATE TRIGGER ops_knowledge_agent_action_guard
    BEFORE UPDATE OR DELETE ON ops_knowledge_agent_action_grants
    FOR EACH ROW EXECUTE FUNCTION ops_knowledge_agent_revoke_guard();
CREATE TRIGGER ops_knowledge_agent_source_guard
    BEFORE UPDATE OR DELETE ON ops_knowledge_agent_source_grants
    FOR EACH ROW EXECUTE FUNCTION ops_knowledge_agent_revoke_guard();

CREATE FUNCTION ops_knowledge_agent_audit_immutable() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'immutable agent authority audit';
END $$;
CREATE TRIGGER ops_knowledge_agent_audit_guard
    BEFORE UPDATE OR DELETE ON ops_knowledge_agent_authority_audit
    FOR EACH ROW EXECUTE FUNCTION ops_knowledge_agent_audit_immutable();
