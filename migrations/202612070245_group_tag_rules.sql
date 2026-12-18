-- 独立的匹配选项默认留空，历史规则继续沿用原来的分类流程。
ALTER TABLE catalog_tags ADD COLUMN group_match jsonb
  CHECK (group_match IS NULL OR jsonb_typeof(group_match) = 'object');

ALTER TABLE catalog_taxonomy_policy ADD COLUMN tag_agent_enabled boolean NOT NULL DEFAULT false;

CREATE FUNCTION catalog_group_term(input_value text, term text) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT AS $$
  SELECT CASE WHEN word ~ '^[a-z0-9_-]+$' THEN input_value ~ ('(^|[^a-z0-9])'||word||'([^a-z0-9]|$)')
              ELSE strpos(input_value,word)>0 END
  FROM (SELECT lower(normalize(term,NFKC)) AS word) folded
$$;

CREATE VIEW catalog_active_group_rules AS
  SELECT t.key, t.group_match || jsonb_build_object('key',t.key,'category',t.category_key,'include',t.include_keywords,
    'exclude',t.exclude_keywords) AS rule
  FROM catalog_tags t JOIN catalog_categories c ON c.key=t.category_key
  WHERE t.active AND c.active AND t.group_match IS NOT NULL;

-- 在分页前匹配。人工标签优先，冲突或缺少证据只标记待判断。
CREATE FUNCTION catalog_group_tag_match(group_name text, description text, rules jsonb)
RETURNS TABLE (matched_tag text, pending boolean, eligible text[], reason text)
LANGUAGE sql IMMUTABLE AS $$
  WITH input AS (
    SELECT lower(normalize(coalesce(group_name,''), NFKC)) AS title,
           lower(normalize(coalesce(description,''), NFKC)) AS body
  ), candidates AS (
    SELECT r->>'key' AS key, (r->>'priority')::integer AS priority,
      r->>'mode' AS mode, r->'include' AS words,
      CASE r->>'field' WHEN 'name' THEN title WHEN 'desc' THEN body ELSE title || ' ' || body END AS text_value
    FROM input CROSS JOIN jsonb_array_elements(rules) AS entries(r)
    WHERE (jsonb_array_length(r->'scope')=0 OR EXISTS (
      SELECT FROM jsonb_array_elements_text(r->'scope') AS scopes(w)
      WHERE catalog_group_term(title || ' ' || body,w)))
    AND NOT EXISTS (SELECT FROM jsonb_array_elements_text(r->'exclude') AS exclusions(w)
      WHERE catalog_group_term(title || ' ' || body,w))
  ), matches AS (
    SELECT c.key,c.priority,string_agg(w, '、' ORDER BY w) FILTER(WHERE hit) AS found
    FROM candidates c CROSS JOIN jsonb_array_elements_text(c.words) AS keywords(w)
    CROSS JOIN LATERAL (SELECT catalog_group_term(c.text_value,w) AS hit) m
    GROUP BY c.key,c.priority,c.mode
    HAVING CASE WHEN c.mode='all' THEN bool_and(hit) ELSE bool_or(hit) END
  ), leaders AS (
    SELECT * FROM matches WHERE priority=(SELECT max(priority) FROM matches)
  )
  SELECT CASE WHEN count(*)=1 THEN min(key) END,
         count(*)<>1 AND EXISTS (SELECT FROM candidates),
         CASE WHEN count(*)=0 THEN ARRAY(SELECT key FROM candidates ORDER BY key)
              ELSE array_agg(key ORDER BY key) END,
         CASE WHEN count(*)>1 THEN '同优先级规则冲突'
              WHEN count(*)=1 THEN '命中「'||min(found)||'」'
              WHEN EXISTS (SELECT FROM candidates) THEN '未命中匹配词'
              ELSE '没有适用规则' END
  FROM leaders
$$;

-- 用同一个查询函数驱动列表、按模型筛选和分组详情。人工标签始终优先。
CREATE FUNCTION catalog_group_labels(gid text, title text, description text, category text, rules jsonb)
RETURNS TABLE (confirmed text[], inferred text, pending boolean)
LANGUAGE sql STABLE AS $$
  WITH assigned AS (
    SELECT ARRAY(SELECT tag_key FROM catalog_group_tags WHERE group_id=gid ORDER BY tag_key) AS keys
  )
  SELECT keys, result.matched_tag, coalesce(result.pending,false)
  FROM assigned LEFT JOIN LATERAL catalog_group_tag_match(title, description,
    CASE WHEN cardinality(keys)>0 THEN '[]'::jsonb
         WHEN category IS NULL THEN rules
         ELSE (SELECT coalesce(jsonb_agg(rule),'[]'::jsonb) FROM jsonb_array_elements(rules) AS entries(rule)
               WHERE rule->>'category'=category) END) result ON true
$$;
