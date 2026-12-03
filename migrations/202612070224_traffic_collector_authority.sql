-- 专用流量读取服务许可；不存令牌/密码，不授予任何下游写权限。
CREATE TABLE traffic_collector_authorities (
    service_id text PRIMARY KEY CHECK (octet_length(service_id) BETWEEN 1 AND 128),
    version bigint NOT NULL CHECK (version > 0),
    enabled boolean NOT NULL,
    expires_at timestamptz NOT NULL,
    protocol text NOT NULL DEFAULT 'newapi-stability-16e54faa-get' CHECK (protocol = 'newapi-stability-16e54faa-get')
);
CREATE TABLE traffic_collector_authority_targets (
    service_id text NOT NULL REFERENCES traffic_collector_authorities(service_id),
    target_key text NOT NULL,
    instance_id bigint NOT NULL,
    authority_version bigint NOT NULL CHECK (authority_version > 0),
    registration jsonb NOT NULL CHECK (octet_length(registration::text) <= 8192),
    origin text NOT NULL CHECK (octet_length(origin) BETWEEN 9 AND 2048),
    credential_ref text NOT NULL CHECK (octet_length(credential_ref) BETWEEN 1 AND 128),
    credential_version bigint NOT NULL CHECK (credential_version > 0),
    PRIMARY KEY(service_id,target_key),
    FOREIGN KEY(target_key,instance_id) REFERENCES access_instance_targets(stable_key,instance_id)
);
CREATE FUNCTION traffic_collector_authority_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP IN ('DELETE','TRUNCATE') THEN
        RAISE EXCEPTION 'traffic authority tombstones cannot be removed';
    END IF;
    IF TG_OP = 'INSERT' THEN
        IF NEW.version <> 1 THEN RAISE EXCEPTION 'initial traffic authority version must be one'; END IF;
    ELSE
        IF NEW.service_id <> OLD.service_id OR NEW.version <> OLD.version + 1 THEN
            RAISE EXCEPTION 'traffic authority version must advance exactly once';
        END IF;
    END IF;
    IF NEW.enabled AND (NEW.expires_at <= clock_timestamp() OR NEW.expires_at > clock_timestamp()+interval '24 hours') THEN
        RAISE EXCEPTION 'traffic authority lifetime must be finite and current';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER traffic_collector_authority_version BEFORE INSERT OR UPDATE OR DELETE ON traffic_collector_authorities
    FOR EACH ROW EXECUTE FUNCTION traffic_collector_authority_guard();
CREATE TRIGGER traffic_collector_authority_no_truncate BEFORE TRUNCATE ON traffic_collector_authorities
    FOR EACH STATEMENT EXECUTE FUNCTION traffic_collector_authority_guard();
-- 子项只能随父许可版本推进重配，禁止同stamp偷换端点/引用/维度。
CREATE FUNCTION traffic_collector_target_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE current_version bigint;
BEGIN
    IF TG_OP IN ('UPDATE','TRUNCATE') THEN RAISE EXCEPTION 'traffic target immutable within stamp'; END IF;
    IF TG_OP = 'DELETE' THEN
        SELECT version INTO current_version FROM traffic_collector_authorities WHERE service_id=OLD.service_id FOR SHARE;
        IF current_version <= OLD.authority_version THEN RAISE EXCEPTION 'advance authority before replacing targets'; END IF;
        RETURN OLD;
    END IF;
    SELECT version INTO current_version FROM traffic_collector_authorities WHERE service_id=NEW.service_id FOR SHARE;
    IF NEW.authority_version <> current_version THEN RAISE EXCEPTION 'traffic target stamp mismatch'; END IF;
    IF (SELECT count(*) FROM traffic_collector_authority_targets WHERE service_id=NEW.service_id) >= 32 THEN
        RAISE EXCEPTION 'traffic target limit';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER traffic_collector_target_version BEFORE INSERT OR UPDATE OR DELETE ON traffic_collector_authority_targets
    FOR EACH ROW EXECUTE FUNCTION traffic_collector_target_guard();
CREATE TRIGGER traffic_collector_target_no_truncate BEFORE TRUNCATE ON traffic_collector_authority_targets
    FOR EACH STATEMENT EXECUTE FUNCTION traffic_collector_target_guard();
