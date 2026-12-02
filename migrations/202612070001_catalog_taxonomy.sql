-- 本模块的规则版本独立追加；旧建议保留为历史，不回填虚构政策版本。
ALTER TABLE catalog_categories ADD COLUMN description text NOT NULL DEFAULT '';
ALTER TABLE catalog_categories ADD COLUMN match_prompt text NOT NULL DEFAULT '';
ALTER TABLE catalog_categories ADD COLUMN exclude_prompt text NOT NULL DEFAULT '';
ALTER TABLE catalog_categories ADD COLUMN positive_examples jsonb NOT NULL DEFAULT '[]';
ALTER TABLE catalog_categories ADD COLUMN negative_examples jsonb NOT NULL DEFAULT '[]';
ALTER TABLE catalog_categories ADD COLUMN version bigint NOT NULL DEFAULT 1 CHECK (version > 0);
ALTER TABLE catalog_tags ADD COLUMN positive_examples jsonb NOT NULL DEFAULT '[]';
ALTER TABLE catalog_tags ADD COLUMN negative_examples jsonb NOT NULL DEFAULT '[]';
ALTER TABLE catalog_tags ADD COLUMN version bigint NOT NULL DEFAULT 1 CHECK (version > 0);

CREATE TABLE catalog_taxonomy_policy (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    version bigint NOT NULL DEFAULT 1 CHECK (version > 0),
    template text NOT NULL DEFAULT '{{tag_name}}：{{tag_description}}。纳入：{{match_prompt}}；排除：{{exclude_prompt}}；示例：{{examples}}'
);
INSERT INTO catalog_taxonomy_policy DEFAULT VALUES;
CREATE TABLE catalog_taxonomy_history (
    revision bigint PRIMARY KEY,
    kind text NOT NULL,
    rule_key text NOT NULL,
    configuration jsonb NOT NULL,
    actor text NOT NULL,
    source text NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now()
);
INSERT INTO catalog_taxonomy_history
SELECT 1, 'bootstrap', 'taxonomy', jsonb_build_object(
    'categories', (SELECT jsonb_agg(to_jsonb(c) ORDER BY key) FROM catalog_categories c),
    'tags', COALESCE((SELECT jsonb_agg(to_jsonb(t) ORDER BY key) FROM catalog_tags t), '[]'),
    'policy', (SELECT to_jsonb(p) FROM catalog_taxonomy_policy p)), 'migration', '202612070001', now();

CREATE TABLE catalog_taxonomy_keys (
    key text PRIMARY KEY CHECK (key NOT IN ('tag_key','tag_name','tag_description','match_prompt','exclude_prompt','examples','group_name','group_description','model_names','source')),
    kind text NOT NULL CHECK (kind IN ('catalog_categories','catalog_tags'))
);
INSERT INTO catalog_taxonomy_keys SELECT key,'catalog_categories' FROM catalog_categories;
INSERT INTO catalog_taxonomy_keys SELECT key,'catalog_tags' FROM catalog_tags;

CREATE FUNCTION catalog_taxonomy_rule_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE epoch bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION '规则只能停用，稳定键与历史不可删除' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'UPDATE' THEN
        IF NEW.key <> OLD.key OR (TG_TABLE_NAME = 'catalog_tags' AND to_jsonb(NEW)->>'category_key' <> to_jsonb(OLD)->>'category_key') THEN
            RAISE EXCEPTION '稳定键与父分类不可修改' USING ERRCODE = '23514';
        END IF;
        IF to_jsonb(NEW) = to_jsonb(OLD) THEN RETURN NEW; END IF;
        NEW.version := OLD.version + 1;
    ELSE
        INSERT INTO catalog_taxonomy_keys(key,kind) VALUES(NEW.key,TG_TABLE_NAME);
        NEW.version := 1;
    END IF;
    UPDATE catalog_taxonomy_policy SET version=version+1 RETURNING version INTO epoch;
    INSERT INTO catalog_taxonomy_history(revision,kind,rule_key,configuration,actor,source)
    VALUES(epoch,TG_TABLE_NAME,NEW.key,to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('catalog.audit_actor',true),''),'legacy_api'),
        COALESCE(NULLIF(current_setting('catalog.audit_source',true),''),'legacy_api'));
    RETURN NEW;
END $$;
CREATE TRIGGER catalog_category_revision BEFORE INSERT OR UPDATE OR DELETE ON catalog_categories FOR EACH ROW EXECUTE FUNCTION catalog_taxonomy_rule_guard();
CREATE TRIGGER catalog_tag_revision BEFORE INSERT OR UPDATE OR DELETE ON catalog_tags FOR EACH ROW EXECUTE FUNCTION catalog_taxonomy_rule_guard();

CREATE TABLE catalog_admin_evidence (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    group_id text NOT NULL REFERENCES catalog_groups(id),
    text text NOT NULL CHECK (length(trim(text)) BETWEEN 1 AND 4000),
    actor text NOT NULL,
    source text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE catalog_analyses (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    group_id text NOT NULL REFERENCES catalog_groups(id),
    site_id text NOT NULL REFERENCES catalog_sites(id),
    group_version bigint NOT NULL,
    site_version bigint NOT NULL,
    policy_version bigint NOT NULL,
    context jsonb NOT NULL,
    context_key text GENERATED ALWAYS AS (md5(context::text)) STORED,
    response jsonb NOT NULL,
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(group_id, context_key)
);
ALTER TABLE catalog_suggestions ADD COLUMN analysis_id text REFERENCES catalog_analyses(id);
ALTER TABLE catalog_suggestions ADD COLUMN rule_version bigint;
ALTER TABLE catalog_suggestions ADD COLUMN evidence_keys jsonb;
CREATE UNIQUE INDEX catalog_suggestion_analysis_tag ON catalog_suggestions(analysis_id,tag_key) WHERE analysis_id IS NOT NULL;

-- 输入快照由服务端从目录生成，Provider 无权补造证据。历史来源正文独立传输。
CREATE FUNCTION catalog_taxonomy_models(gid text) RETURNS jsonb LANGUAGE sql STABLE AS $$
 SELECT COALESCE(jsonb_agg(jsonb_build_object('id',id,'key',model_key,'name',model_name) ORDER BY id),'[]') FROM catalog_lines WHERE group_id=gid
$$;
CREATE FUNCTION catalog_taxonomy_evidence_ids(gid text, sid text) RETURNS jsonb LANGUAGE sql STABLE AS $$
 SELECT COALESCE(jsonb_agg(key ORDER BY key),'[]') FROM (
    SELECT 'snapshot:' || s.id AS key FROM catalog_snapshots s JOIN catalog_sources c ON c.id=s.source_id WHERE c.site_id=sid
    UNION ALL SELECT 'administrator:' || id FROM catalog_admin_evidence WHERE group_id=gid
 ) e
$$;
CREATE VIEW catalog_current_suggestions AS
SELECT s.*, a.policy_version,a.expires_at
FROM catalog_suggestions s JOIN catalog_analyses a ON a.id=s.analysis_id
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
 AND a.context->'external_evidence_ids'=catalog_taxonomy_evidence_ids(g.id,site.id)
 -- 两个用途都获肯定时仍是冲突建议，不能支撑资格。
 AND (SELECT count(*) FROM jsonb_array_elements(a.response->'decisions') d
      WHERE d->>'kind'='category' AND d->>'verdict'='match' AND (d->>'confidence')::int>=60)=1
 AND EXISTS(SELECT 1 FROM jsonb_array_elements(a.response->'decisions') d
      WHERE d->>'kind'='category' AND d->>'key'=c.key AND d->>'verdict'='match' AND (d->>'confidence')::int>=60);
