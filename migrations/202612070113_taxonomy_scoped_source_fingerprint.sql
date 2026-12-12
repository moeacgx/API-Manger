-- 资格指纹与分析上下文使用同一组有界、可见来源证据。
CREATE OR REPLACE FUNCTION catalog_taxonomy_evidence_ids(gid text, sid text)
RETURNS jsonb LANGUAGE sql STABLE AS $$
 WITH latest AS (
   SELECT DISTINCT ON (c.id) c.id AS source_id, s.id, s.payload
   FROM catalog_sources c
   JOIN catalog_snapshots s ON s.source_id=c.id
   WHERE c.site_id=sid
   ORDER BY c.id, s.snapshot_order DESC
 ), bounded AS (
   SELECT * FROM latest ORDER BY id DESC LIMIT 64
 ), scoped AS (
   SELECT 'snapshot:' || b.id AS key
   FROM bounded b
   JOIN catalog_groups g ON g.id=gid AND g.site_id=sid
   CROSS JOIN LATERAL (SELECT COALESCE(b.payload->'fields', b.payload) AS fields) f
   WHERE
     EXISTS (
       SELECT 1 FROM jsonb_array_elements(
         CASE WHEN jsonb_typeof(f.fields->'groups'->'value')='array'
           THEN f.fields->'groups'->'value' ELSE '[]'::jsonb END
       ) WITH ORDINALITY AS values_(item, position)
       WHERE position<=256 AND jsonb_typeof(item->'key')='string'
         AND octet_length(item->>'key')<=2048 AND item->>'key'=g.upstream_key
     )
     OR EXISTS (
       SELECT 1 FROM jsonb_array_elements(
         CASE WHEN jsonb_typeof(f.fields->'declared_models'->'value')='array'
           THEN f.fields->'declared_models'->'value' ELSE '[]'::jsonb END
       ) WITH ORDINALITY AS values_(item, position)
       WHERE position<=256 AND jsonb_typeof(item->'name')='string'
         AND octet_length(item->>'name')<=2048 AND EXISTS (
         SELECT 1 FROM jsonb_array_elements(catalog_taxonomy_models(gid)) model
         WHERE model->>'name'=item->>'name'
       )
     )
     OR EXISTS (
       SELECT 1 FROM jsonb_array_elements(
         CASE WHEN jsonb_typeof(f.fields->'detected_models'->'value')='array'
           THEN f.fields->'detected_models'->'value' ELSE '[]'::jsonb END
       ) WITH ORDINALITY AS values_(item, position)
       WHERE position<=256 AND jsonb_typeof(item)='string'
         AND octet_length(item#>>'{}')<=2048 AND EXISTS (
         SELECT 1 FROM jsonb_array_elements(catalog_taxonomy_models(gid)) model
         WHERE model->>'name'=item#>>'{}'
       )
     )
   UNION ALL
   SELECT 'administrator:' || id FROM (
     SELECT id FROM catalog_admin_evidence WHERE group_id=gid
     ORDER BY created_at DESC,id DESC LIMIT 64
   ) administrator
 )
 SELECT COALESCE(jsonb_agg(key ORDER BY key), '[]'::jsonb) FROM scoped
$$;

CREATE FUNCTION catalog_taxonomy_source_digest(gid text, sid text)
RETURNS text LANGUAGE sql STABLE AS $$
 SELECT md5(COALESCE(jsonb_agg(jsonb_build_array(s.id,s.payload,s.revision_key,s.url) ORDER BY s.id)::text,'[]'))
 FROM catalog_snapshots s
 JOIN catalog_sources c ON c.id=s.source_id
 WHERE c.site_id=sid
   AND ('snapshot:' || s.id) IN (
     SELECT jsonb_array_elements_text(catalog_taxonomy_evidence_ids(gid,sid))
   )
$$;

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
 AND a.context->'external_evidence_ids'=catalog_taxonomy_evidence_ids(g.id,site.id)
 AND a.context->>'source_digest'=catalog_taxonomy_source_digest(g.id,site.id)
 AND (SELECT count(*) FROM jsonb_array_elements(a.response->'decisions') d WHERE d->>'kind'='category' AND d->>'verdict'='match' AND (d->>'confidence')::int>=60)=1
 AND EXISTS(SELECT 1 FROM jsonb_array_elements(a.response->'decisions') d WHERE d->>'kind'='category' AND d->>'key'=c.key AND d->>'verdict'='match' AND (d->>'confidence')::int>=60);

DROP FUNCTION catalog_taxonomy_source_digest(text);
