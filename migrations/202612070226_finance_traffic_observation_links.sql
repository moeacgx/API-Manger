-- 默认无关联；仅可信安装边界登记。来源许可仍由224单独决定，无HTTP写入口。
CREATE TABLE finance_traffic_observation_links (
    finance_target text PRIMARY KEY REFERENCES finance_read_targets(target_key),
    finance_revision bigint NOT NULL CHECK(finance_revision>0),
    traffic_target text NOT NULL REFERENCES traffic_history_targets(target_key),
    traffic_revision bigint NOT NULL CHECK(traffic_revision>0),
    service_id text NOT NULL REFERENCES traffic_collector_authorities(service_id),
    authority_version bigint NOT NULL CHECK(authority_version>0),
    link_revision bigint NOT NULL DEFAULT 1 CHECK(link_revision>0),
    enabled boolean NOT NULL DEFAULT false
);
-- 不可在同关联中偷换范围/来源；启停必须推进版本，重绑使用另一个正式财务登记。
CREATE FUNCTION finance_traffic_link_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP IN ('DELETE','TRUNCATE') THEN RAISE EXCEPTION 'finance traffic links cannot be removed'; END IF;
    IF TG_OP='INSERT' THEN
        IF NEW.link_revision<>1 THEN RAISE EXCEPTION 'initial link revision must be one'; END IF;
    ELSE
        IF NEW.link_revision<>OLD.link_revision+1 OR
          (to_jsonb(NEW)-'enabled'-'link_revision') IS DISTINCT FROM (to_jsonb(OLD)-'enabled'-'link_revision') THEN
            RAISE EXCEPTION 'finance traffic link scope is immutable';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER finance_traffic_link_version BEFORE INSERT OR UPDATE OR DELETE ON finance_traffic_observation_links
    FOR EACH ROW EXECUTE FUNCTION finance_traffic_link_guard();
CREATE TRIGGER finance_traffic_link_no_truncate BEFORE TRUNCATE ON finance_traffic_observation_links
    FOR EACH STATEMENT EXECUTE FUNCTION finance_traffic_link_guard();
