-- Keep identity, scope counts and details in the same statement snapshot.
options AS (
    SELECT NOT $18::boolean AND $16::text IS NULL AND $8::text IN ('group','multiplier','multiplier_desc') AND coalesce(cardinality($2::text[]),0)=0
       AND $3::text IS NULL AND $4::text IS NULL AND $7::text IS NULL AND $15::text IS NULL AS page_first
), snapshots AS MATERIALIZED (
    SELECT DISTINCT ON (c.id) c.site_id,c.source,c.stable_id,s.id AS snapshot_id,
      s.url,s.captured_at,s.review_required,coalesce(s.payload->'fields',s.payload) AS payload
    FROM catalog_sources c JOIN catalog_snapshots s ON s.source_id=c.id
    WHERE $16 IS NULL OR (c.site_id=$12 AND $13::text IS NULL)
    ORDER BY c.id,s.snapshot_order DESC,s.id COLLATE "C" DESC
), public_items AS MATERIALIZED (
    SELECT p.site_id,p.source,p.stable_id,p.snapshot_id,p.url,p.captured_at,p.review_required,
      gd->>'key' AS group_key,coalesce(nullif(gd->>'name',''),gd->>'key') AS group_name,
      gd->>'multiplier' AS raw_multiplier,
      jsonb_strip_nulls(jsonb_build_object('description',coalesce(nullif(btrim(gd->>'description'),''),gd->>'desc'),
        'vendor_name',coalesce(nullif(gd->>'vendor_name',''),gd->>'vendor'))) AS group_data
    FROM snapshots p CROSS JOIN LATERAL jsonb_array_elements(
      CASE WHEN p.payload->'groups'->>'state'='reported' AND jsonb_typeof(p.payload->'groups'->'value')='array'
           THEN p.payload->'groups'->'value' ELSE '[]'::jsonb END) AS groups(gd)
    WHERE nullif(gd->>'key','') IS NOT NULL
), public_groups AS MATERIALIZED (
    SELECT site_id,group_key,
      (array_agg(group_name ORDER BY captured_at DESC,source,stable_id))[1] AS group_name,
      (array_agg(group_data ORDER BY captured_at DESC,source,stable_id))[1] AS group_data,
      CASE WHEN count(DISTINCT raw_multiplier)=1 THEN min(raw_multiplier) END AS raw_multiplier
    FROM public_items GROUP BY site_id,group_key
), scoped_edges AS MATERIALIZED (
    -- In site browsing mode a matching source key alone is not an account edge.
    SELECT b.batch,a.id AS account_id,ag.group_id,ag.upstream_key
    FROM batches b JOIN catalog_apw_facts ch ON ch.batch=b.batch AND ch.kind='channels'
    JOIN catalog_apw_receipts cr ON (cr.batch,cr.kind,cr.ordinal)=(ch.batch,ch.kind,ch.ordinal)
      AND cr.disposition IN ('created','reused') AND cr.target_id=$12
      AND cr.digest=encode(sha256(convert_to(ch.data::text,'UTF8')),'hex')
    JOIN archive_accounts a ON a.source_instance=b.source_instance AND a.channel_id=ch.data->>'id'
      AND a.site_id=cr.target_id AND a.actor_id=$11
    JOIN catalog_account_groups ag ON ag.account_id=a.id AND ag.site_id=a.site_id
    JOIN catalog_apw_facts f ON f.batch=b.batch AND f.kind='group_rates'
      AND f.data->>'channel_id'=a.channel_id AND f.data->>'id'=ag.upstream_key
    JOIN catalog_apw_receipts r ON (r.batch,r.kind,r.ordinal)=(f.batch,f.kind,f.ordinal)
      AND r.target_id=ag.group_id AND r.disposition IN ('created','reused')
      AND r.digest=encode(sha256(convert_to(f.data::text,'UTF8')),'hex')
    WHERE $16 IS NOT NULL AND $17::text IS NULL AND a.site_id=$12::text AND ($13::text IS NULL OR a.id=$13)
), sync_scope AS MATERIALIZED (
    SELECT j.*,a.display_name FROM catalog_current_account_sync j
    JOIN catalog_account_directory a ON a.site_id=j.site_id AND a.id=j.account_id
    WHERE $17::text IS NOT NULL AND j.site_id=$12 AND j.account_id=$13 AND j.resource='catalog'
      AND j.revision::text=$17 AND j.snapshot_id IS NOT NULL AND (a.actor_id IS NULL OR a.actor_id=$11)
), identities AS (
    -- A live group has at most one account mapping (PK group_id). Archived
    -- accounts are represented only by their source/channel/original group.
    SELECT CASE WHEN ag.account_id IS NULL THEN 'catalog:'||g.site_id||':'||g.id
                ELSE 'account-live:'||ag.account_id||':'||ag.upstream_key END AS row_key,
      CASE WHEN ag.account_id IS NULL THEN 'catalog_group' ELSE 'account_group' END AS record_kind,
      g.site_id,ag.account_id,account.display_name AS account_name,
      NULL::text AS source_instance,NULL::text AS channel_id,g.id AS group_id,
      coalesce(ag.upstream_key,g.upstream_key) AS upstream_key,g.name AS group_name,
      g.upstream_key AS public_key,NULL::jsonb AS channel_data,p.group_data,
      NULL::text AS snapshot_id,NULL::text AS source_revision,NULL::timestamptz AS exported_at,p.raw_multiplier
    FROM catalog_groups g
    LEFT JOIN public_groups p ON p.site_id=g.site_id AND p.group_key=g.upstream_key
    LEFT JOIN catalog_account_groups ag ON ag.site_id=g.site_id AND ag.group_id=g.id
    LEFT JOIN catalog_upstream_accounts account ON account.site_id=ag.site_id AND account.id=ag.account_id
    WHERE $17 IS NULL AND (account.actor_id IS NULL OR account.actor_id=$11) AND (account.apw_batch IS NULL OR (
      $16 IS NOT NULL AND EXISTS (SELECT FROM archive_accounts d WHERE d.id=account.id)
      AND NOT EXISTS (SELECT FROM catalog_apw_receipts r WHERE r.kind='group_rates' AND r.target_id=g.id)))
    UNION ALL
    SELECT 'apw:'||jsonb_build_array(a.source_instance,a.channel_id,a.group_data->>'id')::text,
      'account_group',coalesce(a.site_id,a.account_site_id),a.account_id,coalesce(a.account_name,a.channel_data->>'name'),
      a.source_instance,a.channel_id,a.group_id,a.group_data->>'id',a.group_data->>'name',
      NULL::text,a.channel_data,a.group_data,a.snapshot_id,a.source_revision,a.exported_at,a.raw_multiplier
    FROM archived_values a
    WHERE $17 IS NULL AND (a.actor_id IS NULL OR a.actor_id=$11) AND ($16 IS NULL OR EXISTS (
      SELECT FROM scoped_edges e WHERE e.batch=a.batch AND e.account_id=a.account_id
        AND e.group_id=a.group_id AND e.upstream_key=a.group_data->>'id'))
    UNION ALL
    SELECT 'public:'||jsonb_build_array(p.site_id,p.group_key)::text,'public_reference',
      p.site_id,NULL::text,NULL::text,NULL::text,NULL::text,NULL::text,p.group_key,p.group_name,p.group_key,
      NULL::jsonb,p.group_data,NULL::text,NULL::text,NULL::timestamptz,p.raw_multiplier
    FROM public_groups p
    WHERE $17 IS NULL AND NOT EXISTS (SELECT FROM catalog_groups g WHERE g.site_id=p.site_id AND g.upstream_key=p.group_key)
    UNION ALL
    -- 实时读取只通过账号内明确登记的上游键关联。导入批次的组 ID 只在原归档中有效。
    SELECT 'sync:'||jsonb_build_array(s.site_id,s.account_id,item->>'key')::text,
      'account_group',s.site_id,s.account_id,s.display_name,NULL::text,NULL::text,ag.group_id,
      item->>'key',item->>'name',NULL::text,NULL::jsonb,item,s.snapshot_id::text,'ready',s.success_at,item->>'raw_multiplier'
    FROM sync_scope s CROSS JOIN LATERAL jsonb_array_elements(s.items) AS groups(item)
    LEFT JOIN catalog_account_groups ag ON ag.site_id=s.site_id AND ag.account_id=s.account_id
      AND ag.upstream_key=item->>'key' AND NOT EXISTS (
        SELECT FROM catalog_apw_receipts r WHERE r.kind='group_rates' AND r.target_id=ag.group_id)
), tag_rules AS MATERIALIZED (
    SELECT coalesce(jsonb_agg(rule),'[]'::jsonb) AS rules FROM catalog_active_group_rules
), index_policy AS MATERIALIZED (
    -- 预览直接使用草稿（包括空词表），不能先套用旧规则，否则已排除的分组无法核对。
    SELECT coalesce($20::text, match_field) AS match_field, coalesce($21::text[], keywords) AS keywords
    FROM catalog_index_settings WHERE singleton
), candidates AS MATERIALIZED (
    SELECT i.*,s.name AS site_name,s.entry_url,s.authorization_state,g.category_key,g.version AS group_version,
      hits.index_hits,description.text_value AS group_description,
      CASE WHEN $8 IN ('multiplier','multiplier_desc') AND length(i.raw_multiplier)<=80 AND i.raw_multiplier ~ '^-?[0-9]+(\.[0-9]+)?$'
           THEN i.raw_multiplier::numeric * CASE WHEN $8='multiplier_desc' AND NOT $18 THEN -1 ELSE 1 END END AS sort_multiplier,
      CASE WHEN s.id IS NULL THEN 'unknown' WHEN s.collected THEN 'collected' ELSE 'uncollected' END AS collection_state
    FROM identities i LEFT JOIN directory_sites s ON s.id=i.site_id
    LEFT JOIN catalog_groups g ON g.id=i.group_id
    CROSS JOIN index_policy policy
    -- 每个可见分组只匹配一次。预览保留命中行，目录在提前分页、搜索和模型聚合前排除命中行。
    CROSS JOIN LATERAL (
      SELECT CASE WHEN $22::boolean OR cardinality(policy.keywords)=0 THEN ARRAY[]::text[]
             ELSE catalog_index_hits(policy.match_field,policy.keywords,i.group_name,s.name,
                                     i.account_name,i.channel_data->>'name') END AS index_hits
      OFFSET 0
    ) hits
    CROSS JOIN LATERAL (SELECT coalesce(nullif(btrim(g.description),''),
      nullif(btrim(i.group_data->>'description'),''), btrim(i.group_data->>'desc'), '') AS text_value) description
    WHERE ($12::text IS NULL OR i.site_id=$12) AND ($13::text IS NULL OR i.account_id=$13)
      AND (cardinality(hits.index_hits)>0) = ($20 IS NOT NULL)
      -- 在统计与分页前精确排除两个占位倍率，保留缺失值和其他小数。
      AND CASE WHEN length(i.raw_multiplier)<=80 AND i.raw_multiplier ~ '^-?[0-9]+(\.[0-9]+)?$'
               THEN i.raw_multiplier::numeric NOT IN (0,0.001) ELSE true END
      AND ($5::text IS NULL OR g.category_key=$5)
      AND ($6::text IS NULL OR EXISTS (
        SELECT FROM catalog_group_labels(i.group_id,i.group_name,
          description.text_value,g.category_key,(SELECT rules FROM tag_rules)) labels
        WHERE CASE $6 WHEN '@pending' THEN labels.pending
          WHEN '@none' THEN cardinality(labels.confirmed)=0 AND labels.inferred IS NULL AND NOT labels.pending
          ELSE $6=ANY(labels.confirmed) OR labels.inferred=$6 END))
), work AS MATERIALIZED (
    -- 站点、用途、标签和原始倍率均可在展开模型与分类证据前确定。
    SELECT c.* FROM candidates c CROSS JOIN options o
    WHERE NOT o.page_first OR $1::text='all' OR c.collection_state=$1
    ORDER BY sort_multiplier NULLS LAST,site_name COLLATE "C" NULLS LAST,source_instance COLLATE "C" NULLS FIRST,
      channel_id COLLATE "C" NULLS FIRST,group_name COLLATE "C",row_key COLLATE "C"
    LIMIT (SELECT CASE WHEN page_first THEN $9::bigint END FROM options)
    OFFSET (SELECT CASE WHEN page_first THEN $10::bigint ELSE 0 END FROM options)
), public_details AS (
    SELECT i.site_id,i.group_key,
      string_agg(DISTINCT i.source||' '||i.stable_id,' ') AS source_aliases,
      jsonb_agg(jsonb_build_object('source',i.source,'stable_id',i.stable_id,'snapshot_id',i.snapshot_id,
        'url',i.url,'captured_at',i.captured_at,'review_required',i.review_required,
        'raw_multiplier',i.raw_multiplier) ORDER BY i.source,i.stable_id) AS citations
    FROM public_items i WHERE EXISTS (SELECT FROM work w WHERE w.site_id=i.site_id AND w.public_key=i.group_key)
    GROUP BY i.site_id,i.group_key
), public_members AS MATERIALIZED (
    SELECT DISTINCT p.snapshot_id,member.group_key,m.value->>'name' AS model_name
    FROM snapshots p CROSS JOIN LATERAL jsonb_array_elements(
      CASE WHEN p.payload->'declared_models'->>'state'='reported'
                 AND jsonb_typeof(p.payload->'declared_models'->'value')='array'
           THEN p.payload->'declared_models'->'value' ELSE '[]'::jsonb END) AS m(value)
    CROSS JOIN LATERAL jsonb_array_elements_text(CASE WHEN jsonb_typeof(m.value->'groups')='array'
      THEN m.value->'groups' ELSE '[]'::jsonb END) AS member(group_key)
    WHERE m.value->>'name' IS NOT NULL AND EXISTS (
      SELECT FROM work w WHERE w.site_id=p.site_id AND w.record_kind='public_reference')
), links AS MATERIALIZED (
    -- Retain explicit links across visible snapshots. Token ids are local to
    -- their batch and channel. Never multiply model/vendor rows by aliases.
    SELECT w.row_key,b.batch,w.channel_id,f.data->>'model_key' AS model_key,f.data->'token_entry_ids' AS token_ids
    FROM work w JOIN batches b ON b.source_instance=w.source_instance
    JOIN catalog_apw_facts f ON f.batch=b.batch AND f.kind='model_links'
      AND f.data->>'channel_id'=w.channel_id AND f.data->>'group_rate_id'=w.upstream_key
    WHERE $16 IS NULL OR EXISTS (
      SELECT FROM scoped_edges e JOIN catalog_apw_receipts r ON r.batch=e.batch AND r.kind=f.kind AND r.ordinal=f.ordinal
      JOIN catalog_lines l ON l.id=r.target_id AND l.group_id=e.group_id AND l.model_key=f.data->>'model_key'
      WHERE e.batch=b.batch AND e.account_id=w.account_id AND e.group_id=w.group_id AND e.upstream_key=w.upstream_key
        AND r.disposition IN ('created','reused') AND r.digest=encode(sha256(convert_to(f.data::text,'UTF8')),'hex'))
), token_refs AS MATERIALIZED (
    SELECT DISTINCT l.row_key,l.batch,l.channel_id,t.token_id
    FROM links l CROSS JOIN LATERAL jsonb_array_elements_text(l.token_ids) AS t(token_id)
    WHERE $16 IS NULL
), tokens AS MATERIALIZED (
    SELECT f.batch,f.data->>'channel_id' AS channel_id,f.data->>'id' AS token_id,
      f.data->>'group_name' AS group_name,f.data->>'main_model' AS main_model,f.data->'selected_models' AS selected
    FROM catalog_apw_facts f JOIN (SELECT DISTINCT batch,channel_id,token_id FROM token_refs) r
      ON f.batch=r.batch AND f.data->>'channel_id'=r.channel_id AND f.data->>'id'=r.token_id
    WHERE f.kind='token_entries'
), token_aliases AS MATERIALIZED (
    SELECT t.batch,t.channel_id,t.token_id,a.name
    FROM tokens t CROSS JOIN LATERAL (
      VALUES (t.group_name),(t.main_model) UNION ALL SELECT jsonb_array_elements_text(t.selected)
    ) a(name) WHERE a.name IS NOT NULL
), members AS MATERIALIZED (
    SELECT w.row_key,w.group_id,l.id AS line_id,l.model_key,l.model_name,l.listed
    FROM work w JOIN catalog_lines l ON l.group_id=w.group_id WHERE w.source_instance IS NULL AND $17 IS NULL
    UNION ALL
    SELECT w.row_key,w.group_id,l.id,m.key,coalesce(l.model_name,m.key),l.listed
    FROM work w CROSS JOIN LATERAL jsonb_array_elements_text(w.group_data->'models') m(key)
    LEFT JOIN catalog_lines l ON l.group_id=w.group_id AND l.model_key=m.key
    WHERE $17 IS NOT NULL
    UNION ALL
    SELECT w.row_key,w.group_id,c.id,l.model_key,coalesce(c.model_name,l.model_key),c.listed
    FROM (SELECT DISTINCT row_key,model_key FROM links) l JOIN work w USING(row_key)
    LEFT JOIN catalog_lines c ON c.group_id=w.group_id AND c.model_key=l.model_key
    UNION ALL
    -- DISTINCT resolves untyped NULLs to text before UNION type matching.
    -- This last column must remain nullable boolean, like catalog_lines.listed.
    SELECT DISTINCT w.row_key,NULL::text,NULL::text,NULL::text,m.model_name,NULL::boolean
    FROM work w JOIN public_items i ON i.site_id=w.site_id AND i.group_key=w.public_key
    JOIN public_members m ON m.snapshot_id=i.snapshot_id AND m.group_key=i.group_key
    WHERE w.record_kind='public_reference'
), aliases AS (
    SELECT row_key,array_agg(DISTINCT name ORDER BY name) AS names FROM (
      SELECT m.row_key,a.name FROM members m JOIN work w USING(row_key)
      CROSS JOIN LATERAL (VALUES (m.model_key),(CASE WHEN w.source_instance IS NULL THEN m.model_name END)) a(name)
      UNION ALL
      SELECT w.row_key,a.name FROM work w CROSS JOIN LATERAL
        (VALUES (w.group_data->>'code'),(w.group_data->>'upstream_id'),(w.upstream_key)) a(name)
      WHERE w.source_instance IS NOT NULL AND EXISTS (SELECT FROM links l WHERE l.row_key=w.row_key)
      UNION ALL
      SELECT r.row_key,t.name FROM token_refs r JOIN token_aliases t USING(batch,channel_id,token_id)
    ) names WHERE name IS NOT NULL GROUP BY row_key
), rules AS MATERIALIZED (
    SELECT r.*,v.name FROM catalog_latest_model_vendor r
    LEFT JOIN catalog_vendors v ON v.key=r.vendor_key AND v.active
), matched AS (
    SELECT m.*,mv.group_id IS NOT NULL AS manual,
      CASE WHEN mv.group_id IS NOT NULL THEN mv.vendor_key
           WHEN k.identifier IS NOT NULL AND n.identifier IS NOT NULL THEN
             CASE WHEN k.vendor_key=n.vendor_key THEN k.vendor_key END
           WHEN m.model_key IS NULL AND n.name IS NULL THEN NULL
           ELSE coalesce(k.vendor_key,n.vendor_key) END AS vendor_key,
      CASE WHEN mv.group_id IS NOT NULL THEN mv.version ELSE greatest(k.version,n.version) END AS version,
      CASE WHEN mv.group_id IS NOT NULL THEN mv.evidence_url
           WHEN k.evidence_url IS NULL OR k.evidence_url=n.evidence_url THEN n.evidence_url
           WHEN n.evidence_url IS NULL THEN k.evidence_url END AS evidence_url
    FROM members m
    LEFT JOIN catalog_group_model_vendors mv ON mv.group_id=m.group_id AND mv.model_key=m.model_key
    LEFT JOIN rules k ON k.namespace='model_key' AND k.identifier=m.model_key
    LEFT JOIN rules n ON n.namespace='public_name' AND n.identifier=m.model_name
), attributed AS (
    SELECT m.*,v.name AS vendor_name,
      CASE WHEN m.vendor_key IS NOT NULL THEN 'confirmed'
           WHEN m.version IS NOT NULL OR m.model_key IS NULL THEN 'needs_review' END AS state
    FROM matched m LEFT JOIN catalog_vendors v ON v.key=m.vendor_key AND (m.manual OR v.active)
), models AS (
    SELECT row_key,array_agg(model_key ORDER BY model_key COLLATE "C") FILTER (WHERE model_key IS NOT NULL) AS model_keys,
      array_agg(DISTINCT vendor_key ORDER BY vendor_key) FILTER (WHERE vendor_key IS NOT NULL AND ($16 IS NULL OR vendor_name IS NOT NULL)) AS vendor_keys,
      bool_or(vendor_key IS NULL OR ($16 IS NOT NULL AND vendor_name IS NULL)) AS has_unknown,
      max(vendor_key) FILTER (WHERE coalesce(model_key,model_name)=$7::text) AS selected_vendor,
      jsonb_agg(jsonb_build_object('line_id',line_id,'key',model_key,'name',model_name,'listed',listed,
        'vendor_key',vendor_key,'vendor_name',vendor_name,'vendor_state',state,
        'vendor_version',version,'vendor_evidence_url',evidence_url) ORDER BY coalesce(model_key,model_name) COLLATE "C") AS items,
      jsonb_agg(assignment ORDER BY model_key,model_name) FILTER (WHERE state IS NOT NULL) AS assignments,
      jsonb_agg(assignment ORDER BY model_key) FILTER (WHERE manual) AS manual_assignments
    FROM attributed CROSS JOIN LATERAL (SELECT jsonb_build_object('model_key',model_key,'vendor_key',vendor_key,
      'vendor_name',vendor_name,'state',state,'version',version,'evidence_url',evidence_url)
      || CASE WHEN model_key IS NULL THEN jsonb_build_object('model_name',model_name) ELSE '{}'::jsonb END AS assignment) a
    GROUP BY row_key
), details AS (
    SELECT w.*,
      CASE WHEN w.source_instance IS NOT NULL THEN w.channel_data->>'platform'
           WHEN w.record_kind<>'public_reference' THEN (SELECT CASE WHEN count(DISTINCT p.platform)=1 THEN min(p.platform) END
             FROM catalog_site_api_grants p WHERE p.site_id=w.site_id AND p.account_id IS NOT DISTINCT FROM w.account_id
               AND p.enabled AND p.expires_at>statement_timestamp()) END AS platform_key,
      coalesce(m.model_keys,ARRAY[]::text[]) AS model_keys,coalesce(m.items,'[]'::jsonb) AS models,
      coalesce(m.vendor_keys,ARRAY[]::text[]) AS vendor_keys,coalesce(m.has_unknown,true) AS has_unknown,
      coalesce(m.assignments,'[]'::jsonb) AS vendor_assignments,coalesce(m.manual_assignments,'[]'::jsonb) AS group_vendor_assignments,
      m.selected_vendor AS vendor_key,coalesce(a.names,ARRAY[]::text[]) AS aliases,
      CASE WHEN w.record_kind='public_reference' THEN 'public_reference'
           WHEN $7::text IS NULL THEN 'select_model' WHEN l.id IS NULL THEN 'model_not_linked'
           WHEN q.id IS NULL THEN 'unknown'
           WHEN q.checked_at IS NULL OR q.checked_at>statement_timestamp() OR NOT q.rank_ready THEN 'unverified'
           WHEN q.valid_until IS NULL OR q.valid_until<=statement_timestamp() THEN 'stale'
           WHEN q.rank_multiplier IS NULL THEN 'unknown'
           WHEN q.currency IS DISTINCT FROM 'CNY' OR q.billing_unit IS DISTINCT FROM 'token_reference' THEN 'incomparable'
           ELSE 'verified' END AS quote_state,
      l.model_key AS quote_model_key,l.model_name AS quote_model_name,q.nominal_multiplier::text AS nominal_multiplier,
      q.rank_multiplier::text AS effective_multiplier,q.currency,q.billing_unit,q.checked_at,q.rank_multiplier AS rank_value,
      coalesce(p.citations,'[]'::jsonb) AS citations,
      CASE WHEN $16 IS NULL AND cardinality($2::text[])>0 THEN concat_ws(' ',w.site_name,w.entry_url,w.account_name,w.source_instance,
        w.channel_id,w.channel_data->>'name',w.channel_data->>'parent_channel_id',w.channel_data->>'platform',
        w.upstream_key,w.group_name,w.group_data->>'code',w.group_data->>'upstream_id',
        CASE WHEN w.record_kind='public_reference' THEN p.source_aliases END,array_to_string(m.model_keys,' '),
        array_to_string(a.names,' '),(SELECT string_agg(i.entry_url,' ') FROM catalog_identities i WHERE i.site_id=w.site_id)) END AS search_text
    FROM work w
    LEFT JOIN models m ON m.row_key=w.row_key LEFT JOIN aliases a ON a.row_key=w.row_key
    LEFT JOIN public_details p ON p.site_id=w.site_id AND p.group_key=w.public_key
    LEFT JOIN catalog_lines l ON w.collection_state='collected' AND l.group_id=w.group_id AND l.model_key=$7
    LEFT JOIN catalog_quotes q ON q.line_id=l.id AND q.id=l.current_quote_id
      AND ($17 IS NULL OR (w.source_revision='ready' AND q.checked_at<=statement_timestamp()
          AND q.nominal_multiplier=(w.group_data->>'raw_multiplier')::numeric))
), name_rules(key,label,pattern) AS (
    VALUES ('anthropic','Anthropic','claude|anthropic|克劳德'),
           ('openai','OpenAI','codex|openai|chatgpt|gpt'),
           ('google','Google','gemini|google|谷歌'),
           ('deepseek','DeepSeek','deepseek|深度求索'),
           ('xai','xAI','grok|xai'),
           ('zhipu','智谱','glm|智谱'),
           ('alibaba','阿里云','qwen|通义千问'),
           ('doubao','豆包','doubao|豆包')
), reported_vendors AS MATERIALIZED (
    -- 从上游的厂商字段及模型命名空间提取候选。只用于目录筛选。
    SELECT lower(trim(label)) AS key, min(trim(label)) AS label
    FROM (
        SELECT coalesce(nullif(w.group_data->>'vendor_name',''),nullif(w.group_data->>'vendor','')) AS label
        FROM candidates w
        UNION ALL
        SELECT split_part(m.model_key,'/',1) FROM catalog_lines m
        WHERE EXISTS (SELECT FROM candidates candidate WHERE candidate.group_id=m.group_id) AND m.model_key ~ '^[a-zA-Z][a-zA-Z0-9_-]{1,39}/[^/]+$'
        UNION ALL
        SELECT split_part(m.model_key,'/',1) FROM members m
        WHERE m.model_key ~ '^[a-zA-Z][a-zA-Z0-9_-]{1,39}/[^/]+$'
    ) names
    WHERE trim(label) ~ '^[[:alpha:]][[:alnum:]_-]{0,39}$'
      AND lower(trim(label)) NOT IN ('unknown','other','mixed','all','models','model')
    GROUP BY lower(trim(label))
), detected_names AS MATERIALIZED (
    SELECT r.key,r.label FROM name_rules r
    WHERE EXISTS (SELECT FROM candidates c WHERE c.group_name ~* ('(^|[^a-z])('||r.pattern||')([^a-z]|$)')
      OR lower(coalesce(c.group_data->>'vendor_name',c.group_data->>'vendor')) IN (r.key,lower(r.label)))
      OR EXISTS (SELECT FROM reported_vendors rv WHERE rv.key IN (r.key,lower(r.label)))
      OR EXISTS (SELECT FROM catalog_lines l JOIN candidates c ON c.group_id=l.group_id
        WHERE l.model_key ~* ('(^|[^a-z])('||r.pattern||')([^a-z]|$)'))
), directory_vendors AS MATERIALIZED (
    SELECT key,name AS label FROM catalog_vendors WHERE active
    UNION ALL
    SELECT r.key,r.label FROM detected_names r
    WHERE NOT EXISTS (SELECT FROM catalog_vendors v WHERE v.key=r.key OR lower(v.name)=lower(r.label))
    UNION ALL
    SELECT f.key,f.label FROM reported_vendors f
    WHERE NOT EXISTS (SELECT FROM catalog_vendors v WHERE v.key=f.key OR lower(v.name)=f.key)
      AND NOT EXISTS (SELECT FROM detected_names r WHERE r.key=f.key OR lower(r.label)=f.key)
), classified AS (
    SELECT d.*,hint.vendor_hints,CASE WHEN $16 IS NULL THEN NULL
      WHEN cardinality(vendor_keys)>1 THEN 'mixed'
      WHEN cardinality(vendor_keys)=1 AND NOT has_unknown THEN 'vendor:'||vendor_keys[1]
      WHEN cardinality(hint.vendor_hints)>1 THEN 'mixed'
      WHEN cardinality(hint.vendor_hints)=1 THEN 'vendor:'||hint.vendor_hints[1]
      ELSE 'unknown' END AS section_key
    FROM details d
    -- 组名仅用于浏览分区，不写入模型厂商或参与报价判定。
    LEFT JOIN LATERAL (
      SELECT array_agg(DISTINCT v.key ORDER BY v.key) AS vendor_hints
      FROM directory_vendors v LEFT JOIN name_rules r ON r.key=v.key OR lower(r.label)=lower(v.label)
      WHERE ($16 IS NOT NULL OR $3 IS NOT NULL OR $18) AND cardinality(d.vendor_keys)=0
        AND (lower(coalesce(d.group_data->>'vendor_name',d.group_data->>'vendor')) IN (v.key,lower(v.label))
          OR EXISTS (SELECT FROM unnest(d.model_keys) AS identifiers(model_key) WHERE strpos(model_key,'/')>0
             AND lower(split_part(model_key,'/',1)) IN (v.key,lower(v.label)))
          OR catalog_group_term(lower(d.group_name),lower(v.label)) OR
          (r.pattern IS NOT NULL AND concat_ws(' ',d.group_name,array_to_string(d.model_keys,' ')) ~* ('(^|[^a-z])('||r.pattern||')([^a-z]|$)')))
    ) hint ON true
), sections AS (
    SELECT section_key,CASE section_key WHEN 'mixed' THEN '混合' WHEN 'unknown' THEN '未分类' ELSE coalesce(v.name,r.label,reported.label) END AS label,
      count(*) AS amount
    FROM classified LEFT JOIN catalog_vendors v ON section_key='vendor:'||v.key
    LEFT JOIN name_rules r ON section_key='vendor:'||r.key
    LEFT JOIN reported_vendors reported ON section_key='vendor:'||reported.key
    WHERE $16 IS NOT NULL GROUP BY section_key,v.name,r.label,reported.label
), filtered AS MATERIALIZED (
    SELECT r.*,CASE WHEN $8<>'price' THEN 'not_requested'
      WHEN record_kind='public_reference' THEN 'reference_only' WHEN $7 IS NULL THEN 'select_model'
      WHEN category_key IS NULL THEN 'purpose_unknown' WHEN vendor_key IS NULL THEN 'vendor_unknown'
      WHEN quote_state<>'verified' THEN 'quote_unknown' ELSE 'ranked' END AS rank_state
    FROM classified r
    WHERE ($16 IS NULL OR $16='all' OR section_key=$16)
      AND ($18 OR NOT EXISTS (SELECT FROM unnest($2::text[]) terms(term)
        WHERE strpos(lower(CASE WHEN $16 IS NULL THEN coalesce(search_text,'') ELSE group_name END),term)=0))
      AND ($3 IS NULL OR CASE WHEN $7 IS NOT NULL AND vendor_key IS NOT NULL THEN vendor_key=$3
                              WHEN $3='unknown' THEN has_unknown AND coalesce(cardinality(vendor_hints),0)=0
                              ELSE $3=ANY(vendor_keys) OR $3=ANY(vendor_hints) END)
      AND ($4 IS NULL OR coalesce(platform_key,'unknown')=$4)
      AND ($7 IS NULL OR $7=ANY(model_keys) OR (record_kind='public_reference' AND $7=ANY(aliases)))
      AND ($15::text IS NULL OR (record_kind<>'public_reference' AND
        coalesce((SELECT state FROM catalog_group_classification_status c WHERE c.group_id=r.group_id),'needs_review')=$15))
)
