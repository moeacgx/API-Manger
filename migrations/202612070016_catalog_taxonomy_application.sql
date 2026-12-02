-- 不改已交付的 202612070001；正式会话收藏独立追加。
CREATE TABLE catalog_favorites (
    actor_id bigint NOT NULL REFERENCES access_users(id),
    site_id text NOT NULL REFERENCES catalog_sites(id),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(actor_id,site_id)
);
CREATE FUNCTION catalog_taxonomy_source_digest(sid text) RETURNS text LANGUAGE sql STABLE AS $$
 SELECT md5(COALESCE(jsonb_agg(jsonb_build_array(s.id,s.payload,s.revision_key,s.url) ORDER BY s.id)::text,'[]'))
 FROM catalog_snapshots s JOIN catalog_sources c ON c.id=s.source_id WHERE c.site_id=sid
$$;
-- 来源正文不能出现在公共/Provider 上下文；内部摘要仍捕获所有字段的变化。
ALTER VIEW catalog_current_suggestions RENAME TO catalog_versioned_suggestions;
CREATE VIEW catalog_current_suggestions AS
SELECT s.* FROM catalog_versioned_suggestions s JOIN catalog_analyses a ON a.id=s.analysis_id
WHERE a.context->>'source_digest'=catalog_taxonomy_source_digest(a.site_id);
-- 规则历史在应用层与数据库层都只追加。
CREATE FUNCTION catalog_taxonomy_history_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 RAISE EXCEPTION '分类历史只允许追加' USING ERRCODE='23514';
END $$;
CREATE TRIGGER catalog_taxonomy_history_immutable BEFORE UPDATE OR DELETE ON catalog_taxonomy_history FOR EACH ROW EXECUTE FUNCTION catalog_taxonomy_history_guard();

ALTER TABLE access_business_audit DROP CONSTRAINT access_business_audit_operation_check;
ALTER TABLE access_business_audit ADD CONSTRAINT access_business_audit_operation_check CHECK(operation IN ('catalog_write','discovery_import','rule_create','rule_update','rule_delete','rule_preview','rule_enqueue','manual_test','taxonomy_write','favorite_add','favorite_remove'));
