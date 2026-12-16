-- 一次性安装决定。撤权、停用或增加成员后不自动恢复权限。
CREATE TABLE access_personal_installation (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    actor_id bigint NOT NULL REFERENCES access_users,
    instance_id bigint NOT NULL,
    stable_key text NOT NULL,
    installed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (stable_key, instance_id) REFERENCES access_instance_targets(stable_key, instance_id)
);

CREATE VIEW access_personal_scope AS
SELECT p.actor_id, p.instance_id, p.stable_key
FROM access_personal_installation p
JOIN access_users u ON u.id=p.actor_id AND u.enabled AND u.role='administrator'
JOIN access_instances i ON i.id=p.instance_id AND i.enabled
WHERE NOT EXISTS (SELECT FROM access_users WHERE id<>p.actor_id)
  AND NOT EXISTS (SELECT FROM access_instances WHERE id<>p.instance_id)
  AND (SELECT count(*) FROM access_grants g WHERE g.actor_id=p.actor_id
       AND g.instance_id=p.instance_id AND g.permission IN ('read','configure','approve_bind'))=3;

CREATE FUNCTION access_initialize_personal() RETURNS void LANGUAGE plpgsql AS $$
DECLARE
    owner_id bigint;
    scope_id bigint;
    mapping text;
BEGIN
    PERFORM pg_advisory_xact_lock(1481201);
    LOCK TABLE access_users, access_instances, access_instance_targets, access_grants,
        access_credential_grants IN SHARE ROW EXCLUSIVE MODE;
    IF EXISTS (SELECT FROM access_personal_installation)
       OR (SELECT count(*) FROM access_users) <> 1
       OR (SELECT count(*) FROM access_instances) > 1
       OR (SELECT count(*) FROM access_instance_targets) > 1 THEN RETURN; END IF;
    SELECT id INTO owner_id FROM access_users WHERE enabled AND role='administrator';
    IF owner_id IS NULL THEN RETURN; END IF;
    -- 明确撤销过的旧配置不是空白安装。
    IF EXISTS (SELECT FROM access_setup_audit WHERE grantee_id=owner_id AND granted=false)
       OR EXISTS (SELECT FROM access_credential_grant_audit WHERE grantee_id=owner_id AND NOT granted)
       THEN RETURN; END IF;
    SELECT id INTO scope_id FROM access_instances;
    IF scope_id IS NULL THEN
        INSERT INTO access_instances(display_name) VALUES ('个人站点') RETURNING id INTO scope_id;
    ELSIF NOT EXISTS (SELECT FROM access_instances WHERE enabled) THEN RETURN;
    END IF;
    SELECT stable_key INTO mapping FROM access_instance_targets WHERE instance_id=scope_id;
    IF mapping IS NULL THEN
        mapping := 'instance-' || scope_id;
        INSERT INTO access_instance_targets(stable_key,instance_id) VALUES(mapping,scope_id);
    END IF;
    INSERT INTO access_grants(actor_id,instance_id,permission)
        SELECT owner_id,scope_id,p FROM unnest(ARRAY['read','configure','approve_bind']) p
        ON CONFLICT DO NOTHING;
    INSERT INTO access_credential_grants(actor_id,instance_id,target_id,purpose)
        VALUES(owner_id,scope_id,NULL,'downstream_admin') ON CONFLICT DO NOTHING;
    INSERT INTO access_personal_installation(actor_id,instance_id,stable_key)
        VALUES(owner_id,scope_id,mapping);
END;
$$;

SELECT access_initialize_personal();
