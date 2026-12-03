-- 仅由受信安装/应用登记边界维护，不提供浏览器写入、管理设置或自动发现入口。
CREATE TABLE traffic_history_targets (
    target_key text PRIMARY KEY CHECK (octet_length(target_key) BETWEEN 1 AND 128),
    instance_id bigint NOT NULL,
    ledger_instance_id text NOT NULL CHECK (octet_length(ledger_instance_id) BETWEEN 1 AND 128),
    channel_id bigint NOT NULL CHECK (channel_id BETWEEN 1 AND 2147483647),
    group_code text NOT NULL CHECK (octet_length(group_code) BETWEEN 1 AND 64),
    requested_model text NOT NULL CHECK (octet_length(requested_model) BETWEEN 1 AND 128),
    upstream_model text NOT NULL CHECK (octet_length(upstream_model) BETWEEN 1 AND 128),
    binding_generation bigint NOT NULL CHECK (binding_generation > 0),
    source_ref text NOT NULL CHECK (octet_length(source_ref) BETWEEN 1 AND 128),
    registration_revision bigint NOT NULL CHECK (registration_revision > 0),
    bucket_level text NOT NULL CHECK (bucket_level ~ '^[a-z0-9_]{1,32}$'),
    bucket_seconds bigint NOT NULL CHECK (bucket_seconds BETWEEN 1 AND 86400),
    max_age_seconds bigint NOT NULL CHECK (max_age_seconds BETWEEN 1 AND 1209600),
    enabled boolean NOT NULL DEFAULT false,
    FOREIGN KEY (target_key,instance_id) REFERENCES access_instance_targets(stable_key,instance_id)
);
-- 稳定键和实例映射不可迁移；更新范围必须推进版本及保持归属代数单调。
CREATE FUNCTION traffic_history_check_registration() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.target_key <> OLD.target_key OR NEW.instance_id <> OLD.instance_id
       OR NEW.ledger_instance_id <> OLD.ledger_instance_id
       OR NEW.registration_revision <= OLD.registration_revision
       OR NEW.binding_generation < OLD.binding_generation THEN
        RAISE EXCEPTION 'invalid traffic registration transition';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER traffic_history_registration_version BEFORE UPDATE ON traffic_history_targets
    FOR EACH ROW EXECUTE FUNCTION traffic_history_check_registration();
