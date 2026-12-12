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
ALTER TABLE access_business_audit ADD CONSTRAINT access_business_audit_operation_check CHECK(operation IN ('catalog_write','discovery_import','discovery_fetch','discovery_icon','rule_create','rule_update','rule_delete','rule_preview','rule_enqueue','manual_test','taxonomy_write','favorite_add','favorite_remove'));

-- 同上下文的新分析是新审计；仅相同请求键重放原回执。
ALTER TABLE catalog_analyses DROP CONSTRAINT catalog_analyses_group_id_context_key_key;
ALTER TABLE catalog_analyses ADD COLUMN request_id text NOT NULL DEFAULT gen_random_uuid()::text
    CHECK(length(request_id) BETWEEN 1 AND 128 AND request_id ~ '^[A-Za-z0-9._:-]+$');
ALTER TABLE catalog_analyses ADD CONSTRAINT catalog_analyses_group_request_unique UNIQUE(group_id,request_id);
CREATE INDEX catalog_analyses_group_context_latest ON catalog_analyses(group_id,context_key,created_at DESC,id DESC);

-- 分析上下文只含当前分组有明确归属的有界来源证据；全站来源变化仍由 source_digest 失效。
CREATE OR REPLACE VIEW catalog_current_suggestions AS
SELECT s.* FROM catalog_versioned_suggestions s
JOIN catalog_analyses a ON a.id=s.analysis_id
JOIN catalog_groups g ON g.id=a.group_id AND g.site_id=a.site_id
JOIN catalog_sites site ON site.id=a.site_id
JOIN catalog_tags t ON t.key=s.tag_key
JOIN catalog_categories c ON c.key=t.category_key
JOIN catalog_taxonomy_policy p ON p.singleton
WHERE t.active AND c.active AND s.rule_version=t.version AND a.policy_version=p.version
 AND a.group_version=g.version AND a.site_version=site.version AND a.expires_at>statement_timestamp()
 AND s.verdict='match' AND s.confidence>=60 AND jsonb_array_length(s.evidence_keys)>0
 AND a.context->>'group_name'=g.name AND a.context->>'group_description'=g.description
 AND a.context->'models'=catalog_taxonomy_models(g.id)
 AND a.context->>'source_digest'=catalog_taxonomy_source_digest(a.site_id)
 AND (SELECT count(*) FROM jsonb_array_elements(a.response->'decisions') d WHERE d->>'kind'='category' AND d->>'verdict'='match' AND (d->>'confidence')::int>=60)=1
 AND EXISTS(SELECT 1 FROM jsonb_array_elements(a.response->'decisions') d WHERE d->>'kind'='category' AND d->>'key'=c.key AND d->>'verdict'='match' AND (d->>'confidence')::int>=60);
