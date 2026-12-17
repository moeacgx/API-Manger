-- Keep identity, scope counts and details in the same statement snapshot.
options AS (
    SELECT $16::text IS NULL AND $8::text='group' AND coalesce(cardinality($2::text[]),0)=0
       AND $3::text IS NULL AND $4::text IS NULL AND $5::text IS NULL
       AND $6::text IS NULL AND $7::text IS NULL AND $15::text IS NULL AS page_first
), snapshots AS MATERIALIZED (
    SELECT DISTINCT ON (c.id) c.site_id,c.source,c.stable_id,s.id AS snapshot_id,
      s.url,s.captured_at,s.review_required,s.payload
    FROM catalog_sources c JOIN catalog_snapshots s ON s.source_id=c.id
    WHERE $16 IS NULL OR (c.site_id=$12 AND $13::text IS NULL)
    ORDER BY c.id,s.snapshot_order DESC,s.id COLLATE "C" DESC
), public_items AS MATERIALIZED (
    SELECT p.site_id,p.source,p.stable_id,p.snapshot_id,p.url,p.captured_at,p.review_required,
      gd->>'key' AS group_key,gd->>'name' AS group_name,gd->>'multiplier' AS raw_multiplier
    FROM snapshots p CROSS JOIN LATERAL jsonb_array_elements(
      CASE WHEN p.payload->'groups'->>'state'='reported' AND jsonb_typeof(p.payload->'groups'->'value')='array'
           THEN p.payload->'groups'->'value' ELSE '[]'::jsonb END) AS groups(gd)
    WHERE nullif(gd->>'key','') IS NOT NULL AND nullif(gd->>'name','') IS NOT NULL
), public_groups AS (
    SELECT site_id,group_key,
      (array_agg(group_name ORDER BY captured_at DESC,source,stable_id))[1] AS group_name
    FROM public_items GROUP BY site_id,group_key
), scoped_edges AS MATERIALIZED (
    -- In site browsing mode a matching source key alone is not an account edge.
    SELECT b.batch,a.id AS account_id,ag.group_id,ag.upstream_key
    FROM batches b JOIN catalog_apw_facts ch ON ch.batch=b.batch AND ch.kind='channels'
    JOIN catalog_apw_receipts cr ON (cr.batch,cr.kind,cr.ordinal)=(ch.batch,ch.kind,ch.ordinal)
      AND cr.disposition IN ('created','reused') AND cr.target_id=$12
      AND cr.digest=encode(sha256(convert_to(ch.data::text,'UTF8')),'hex')
    JOIN catalog_account_directory a ON a.source_instance=b.source_instance AND a.channel_id=ch.data->>'id'
      AND a.site_id=cr.target_id AND a.actor_id=$11
    JOIN catalog_account_groups ag ON ag.account_id=a.id AND ag.site_id=a.site_id
    JOIN catalog_apw_facts f ON f.batch=b.batch AND f.kind='group_rates'
      AND f.data->>'channel_id'=a.channel_id AND f.data->>'id'=ag.upstream_key
    JOIN catalog_apw_receipts r ON (r.batch,r.kind,r.ordinal)=(f.batch,f.kind,f.ordinal)
      AND r.target_id=ag.group_id AND r.disposition IN ('created','reused')
      AND r.digest=encode(sha256(convert_to(f.data::text,'UTF8')),'hex')
    WHERE $16 IS NOT NULL AND a.site_id=$12::text AND ($13::text IS NULL OR a.id=$13)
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
      g.upstream_key AS public_key,NULL::jsonb AS channel_data,NULL::jsonb AS group_data,
      NULL::text AS snapshot_id,NULL::text AS source_revision,NULL::timestamptz AS exported_at
    FROM catalog_groups g
    LEFT JOIN catalog_account_groups ag ON ag.site_id=g.site_id AND ag.group_id=g.id
    LEFT JOIN catalog_upstream_accounts account ON account.site_id=ag.site_id AND account.id=ag.account_id
    WHERE $17 IS NULL AND (account.actor_id IS NULL OR account.actor_id=$11) AND (account.apw_batch IS NULL OR (
      $16 IS NOT NULL AND EXISTS (SELECT FROM catalog_account_directory d WHERE d.id=account.id)
      AND NOT EXISTS (SELECT FROM catalog_apw_receipts r WHERE r.kind='group_rates' AND r.target_id=g.id)))
    UNION ALL
    SELECT 'apw:'||jsonb_build_array(a.source_instance,a.channel_id,a.group_data->>'id')::text,
      'account_group',coalesce(a.site_id,account.site_id),account.id,coalesce(account.display_name,a.channel_data->>'name'),
      a.source_instance,a.channel_id,a.group_id,a.group_data->>'id',a.group_data->>'name',
      NULL::text,a.channel_data,a.group_data,a.snapshot_id,a.source_revision,a.exported_at
    FROM archived a LEFT JOIN catalog_account_directory account
      ON account.source_instance=a.source_instance AND account.channel_id=a.channel_id
    WHERE $17 IS NULL AND (account.actor_id IS NULL OR account.actor_id=$11) AND ($16 IS NULL OR EXISTS (
      SELECT FROM scoped_edges e WHERE e.batch=a.batch AND e.account_id=account.id
        AND e.group_id=a.group_id AND e.upstream_key=a.group_data->>'id'))
    UNION ALL
    SELECT 'public:'||jsonb_build_array(p.site_id,p.group_key)::text,'public_reference',
      p.site_id,NULL::text,NULL::text,NULL::text,NULL::text,NULL::text,p.group_key,p.group_name,p.group_key,
      NULL::jsonb,NULL::jsonb,NULL::text,NULL::text,NULL::timestamptz
    FROM public_groups p
    WHERE $17 IS NULL AND NOT EXISTS (SELECT FROM catalog_groups g WHERE g.site_id=p.site_id AND g.upstream_key=p.group_key)
    UNION ALL
    -- 实时读取只通过账号内明确登记的上游键关联。导入批次的组 ID 只在原归档中有效。
    SELECT 'sync:'||jsonb_build_array(s.site_id,s.account_id,item->>'key')::text,
      'account_group',s.site_id,s.account_id,s.display_name,NULL::text,NULL::text,ag.group_id,
      item->>'key',item->>'name',NULL::text,NULL::jsonb,item,s.snapshot_id::text,'ready',s.success_at
    FROM sync_scope s CROSS JOIN LATERAL jsonb_array_elements(s.items) AS groups(item)
    LEFT JOIN catalog_account_groups ag ON ag.site_id=s.site_id AND ag.account_id=s.account_id
      AND ag.upstream_key=item->>'key' AND NOT EXISTS (
        SELECT FROM catalog_apw_receipts r WHERE r.kind='group_rates' AND r.target_id=ag.group_id)
), candidates AS MATERIALIZED (
    SELECT i.*,s.name AS site_name,s.entry_url,s.authorization_state,
      CASE WHEN s.id IS NULL THEN 'unknown' WHEN s.collected THEN 'collected' ELSE 'uncollected' END AS collection_state
    FROM identities i LEFT JOIN directory_sites s ON s.id=i.site_id
    WHERE ($12::text IS NULL OR i.site_id=$12) AND ($13::text IS NULL OR i.account_id=$13)
), work AS MATERIALIZED (
    -- Only scope/site/account restrictions commute with this early page.
    SELECT c.* FROM candidates c CROSS JOIN options o
    WHERE NOT o.page_first OR $1::text='all' OR c.collection_state=$1
    ORDER BY site_name COLLATE "C" NULLS LAST,source_instance COLLATE "C" NULLS FIRST,
      channel_id COLLATE "C" NULLS FIRST,group_name COLLATE "C",row_key COLLATE "C"
    LIMIT (SELECT CASE WHEN page_first THEN $9::bigint END FROM options)
    OFFSET (SELECT CASE WHEN page_first THEN $10::bigint ELSE 0 END FROM options)
), public_details AS (
    SELECT i.site_id,i.group_key,
      CASE WHEN count(DISTINCT i.raw_multiplier)=1 THEN min(i.raw_multiplier) END AS raw_multiplier,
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
    SELECT w.*,g.version AS group_version,g.category_key,
      CASE WHEN w.record_kind='public_reference' THEN 'not_applicable' ELSE coalesce(cl.state,'needs_review') END AS classification_state,
      cl.source AS classification_source,cl.actor_id AS classification_actor_id,cl.decided_at AS classification_at,
      coalesce(cl.matches,'[]'::jsonb) AS classification_matches,
      ARRAY(SELECT tag_key FROM catalog_group_tags t WHERE t.group_id=w.group_id ORDER BY tag_key COLLATE "C") AS tag_keys,
      CASE WHEN w.source_instance IS NOT NULL THEN w.channel_data->>'platform'
           WHEN w.record_kind<>'public_reference' THEN (SELECT CASE WHEN count(DISTINCT p.platform)=1 THEN min(p.platform) END
             FROM catalog_site_api_grants p WHERE p.site_id=w.site_id AND p.account_id IS NOT DISTINCT FROM w.account_id
               AND p.enabled AND p.expires_at>statement_timestamp()) END AS platform_key,
      coalesce(m.model_keys,ARRAY[]::text[]) AS model_keys,coalesce(m.items,'[]'::jsonb) AS models,
      coalesce(m.vendor_keys,ARRAY[]::text[]) AS vendor_keys,coalesce(m.has_unknown,true) AS has_unknown,
      coalesce(m.assignments,'[]'::jsonb) AS vendor_assignments,coalesce(m.manual_assignments,'[]'::jsonb) AS group_vendor_assignments,
      m.selected_vendor AS vendor_key,coalesce(a.names,ARRAY[]::text[]) AS aliases,
      (SELECT count(*) FROM catalog_lines line WHERE line.group_id=w.group_id AND line.listed) AS listed_line_count,
      CASE WHEN $17 IS NOT NULL THEN w.group_data->>'raw_multiplier'
           WHEN w.source_instance IS NOT NULL THEN av.raw_multiplier ELSE p.raw_multiplier END AS raw_multiplier,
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
    FROM work w LEFT JOIN catalog_groups g ON g.id=w.group_id
    LEFT JOIN archived_values av ON av.source_instance=w.source_instance AND av.channel_id=w.channel_id
      AND av.group_data->>'id'=w.upstream_key AND av.site_id IS NOT DISTINCT FROM w.site_id
    LEFT JOIN LATERAL (SELECT * FROM catalog_group_classification_status c WHERE c.group_id=w.group_id OFFSET 0) cl ON true
    LEFT JOIN models m ON m.row_key=w.row_key LEFT JOIN aliases a ON a.row_key=w.row_key
    LEFT JOIN public_details p ON p.site_id=w.site_id AND p.group_key=w.public_key
    LEFT JOIN catalog_lines l ON w.collection_state='collected' AND l.group_id=w.group_id AND l.model_key=$7
    LEFT JOIN catalog_quotes q ON q.line_id=l.id AND q.id=l.current_quote_id
      AND ($17 IS NULL OR (w.source_revision='ready' AND q.checked_at<=statement_timestamp()
          AND q.nominal_multiplier=(w.group_data->>'raw_multiplier')::numeric))
), classified AS (
    SELECT d.*,CASE WHEN $16 IS NULL THEN NULL
      WHEN cardinality(vendor_keys)>1 THEN 'mixed'
      WHEN cardinality(vendor_keys)=1 AND NOT has_unknown THEN 'vendor:'||vendor_keys[1]
      ELSE 'unknown' END AS section_key
    FROM details d
), sections AS (
    SELECT section_key,CASE section_key WHEN 'mixed' THEN '混合' WHEN 'unknown' THEN '未分类' ELSE v.name END AS label,
      count(*) AS amount
    FROM classified LEFT JOIN catalog_vendors v ON section_key='vendor:'||v.key
    WHERE $16 IS NOT NULL GROUP BY section_key,v.name
), filtered AS MATERIALIZED (
    SELECT r.*,CASE WHEN $8<>'price' THEN 'not_requested'
      WHEN record_kind='public_reference' THEN 'reference_only' WHEN $7 IS NULL THEN 'select_model'
      WHEN category_key IS NULL THEN 'purpose_unknown' WHEN vendor_key IS NULL THEN 'vendor_unknown'
      WHEN quote_state<>'verified' THEN 'quote_unknown' ELSE 'ranked' END AS rank_state
    FROM classified r
    WHERE ($16 IS NULL OR $16='all' OR section_key=$16)
      AND NOT EXISTS (SELECT FROM unnest($2::text[]) terms(term)
        WHERE strpos(lower(CASE WHEN $16 IS NULL THEN coalesce(search_text,'') ELSE group_name END),term)=0)
      AND ($3 IS NULL OR CASE WHEN $7 IS NOT NULL THEN coalesce(vendor_key,'unknown')=$3
                              WHEN $3='unknown' THEN has_unknown ELSE $3=ANY(vendor_keys) END)
      AND ($4 IS NULL OR coalesce(platform_key,'unknown')=$4)
      AND ($5 IS NULL OR category_key=$5) AND ($6 IS NULL OR $6=ANY(tag_keys))
      AND ($7 IS NULL OR $7=ANY(model_keys) OR (record_kind='public_reference' AND $7=ANY(aliases)))
      AND ($15 IS NULL OR classification_state=$15)
), ranks AS (
    SELECT row_key,rank() OVER (PARTITION BY vendor_key,category_key,quote_model_key,currency,billing_unit
      ORDER BY rank_value) AS price_rank FROM filtered WHERE rank_state='ranked'
), stats AS (
    SELECT count(*) FILTER (WHERE $1='all' OR collection_state=$1) AS total,count(*) AS all_count,
      count(*) FILTER (WHERE collection_state='collected') AS collected_count,
      count(*) FILTER (WHERE collection_state='uncollected') AS uncollected_count,
      count(*) FILTER (WHERE collection_state='unknown') AS unknown_count
    FROM (SELECT collection_state FROM candidates,options WHERE page_first
          UNION ALL SELECT collection_state FROM filtered,options WHERE NOT page_first) counted
), section_order AS (
    -- Interleave sections so one large vendor cannot fill the first card view.
    SELECT row_key,row_number() OVER (PARTITION BY section_key ORDER BY group_name COLLATE "C",row_key COLLATE "C") AS position_in_section
    FROM filtered WHERE $16 IS NOT NULL
), paged AS (
    SELECT f.*,r.price_rank FROM filtered f LEFT JOIN ranks r USING(row_key) LEFT JOIN section_order USING(row_key)
    WHERE $1='all' OR collection_state=$1
    ORDER BY price_rank NULLS LAST,position_in_section,section_key COLLATE "C",site_name COLLATE "C" NULLS LAST,source_instance COLLATE "C" NULLS FIRST,
      channel_id COLLATE "C" NULLS FIRST,group_name COLLATE "C",row_key COLLATE "C"
    LIMIT $9 OFFSET (SELECT CASE WHEN page_first THEN 0 ELSE $10 END FROM options)
)
SELECT jsonb_build_object(
  'items',coalesce((SELECT jsonb_agg(jsonb_build_object(
    'row_id',p.row_key,'record_kind',p.record_kind,
    'site_id',p.site_id,'site_name',p.site_name,'entry_url',p.entry_url,
    'collection_state',p.collection_state,'authorization_state',p.authorization_state,
    'account_id',p.account_id,'account_name',p.account_name,
    'account_parent_id',p.channel_data->>'parent_channel_id','account_balance_scale',p.channel_data->>'balance_scale',
    'source_channel_enabled',(p.channel_data->>'enabled')::boolean,'source_group_available',(p.group_data->>'available')::boolean,
    'account_source',p.source_instance,'channel_id',p.channel_id,'vendor',p.vendor_key,'platform',p.platform_key,
    'group_id',p.group_id,'group_version',p.group_version,'upstream_key',p.upstream_key,'group_name',p.group_name,
    'category_key',p.category_key,'tag_keys',p.tag_keys,
    'classification_state',p.classification_state,'classification_source',p.classification_source,
    'classification_actor_id',p.classification_actor_id,'classification_at',p.classification_at,
    'classification_matches',p.classification_matches,
    'models',p.models,'model_keys',p.model_keys,'aliases',p.aliases,
    'vendor_keys',p.vendor_keys,'vendor_assignments',p.vendor_assignments,
    'group_vendor_assignments',p.group_vendor_assignments,
    'line_count',cardinality(p.model_keys),'listed_line_count',p.listed_line_count,
    'raw_multiplier',p.raw_multiplier,'quote_state',p.quote_state,
    'quote_model_key',p.quote_model_key,'quote_model_name',p.quote_model_name,
    'nominal_multiplier',p.nominal_multiplier,'effective_multiplier',p.effective_multiplier,
    'currency',p.currency,'billing_unit',p.billing_unit,'checked_at',p.checked_at,
    'price_rank',p.price_rank,'rank_state',p.rank_state,
    'source_references',CASE WHEN $17 IS NOT NULL THEN jsonb_build_array(jsonb_build_object(
      'source','New API','stable_id',p.upstream_key,'snapshot_id',p.snapshot_id,'url',NULL::text,
      'captured_at',p.exported_at,'review_required',p.source_revision<>'ready','raw_multiplier',p.raw_multiplier))
      WHEN p.source_instance IS NULL THEN p.citations ELSE jsonb_build_array(jsonb_build_object(
      'source',p.source_instance,'stable_id',p.channel_id||'/'||p.upstream_key,'snapshot_id',p.snapshot_id,
      'url',NULL::text,'captured_at',p.exported_at,'review_required',false,'source_revision',p.source_revision,
      'channel_id',p.channel_id,'group_id',p.upstream_key,'raw_multiplier',p.raw_multiplier)) END
  ) || CASE WHEN $16 IS NULL THEN '{}'::jsonb ELSE jsonb_build_object('section_key',p.section_key,'lowest_quote',best.quote) END
    ORDER BY p.price_rank NULLS LAST,p.section_key COLLATE "C",p.site_name COLLATE "C" NULLS LAST,p.source_instance COLLATE "C" NULLS FIRST,
      p.channel_id COLLATE "C" NULLS FIRST,p.group_name COLLATE "C",p.row_key COLLATE "C") FROM paged p
    LEFT JOIN LATERAL (
      SELECT jsonb_build_object('model_key',l.model_key,'checked_at',q.checked_at,'effective_multiplier',q.rank_multiplier::text) AS quote
      FROM catalog_lines l JOIN catalog_quotes q ON q.line_id=l.id AND q.id=l.current_quote_id
      WHERE $16 IS NOT NULL AND p.collection_state='collected' AND l.group_id=p.group_id AND l.model_key=ANY(p.model_keys)
        AND ($17 IS NULL OR (p.source_revision='ready' AND q.nominal_multiplier=p.raw_multiplier::numeric
          AND ($7 IS NULL OR l.model_key=$7)))
        AND q.rank_ready AND q.rank_multiplier IS NOT NULL AND q.checked_at<=statement_timestamp()
        AND q.valid_until>statement_timestamp() AND q.currency='CNY' AND q.billing_unit='token_reference'
      ORDER BY q.rank_multiplier,l.id LIMIT 1
    ) best ON true),'[]'::jsonb),
  'total',stats.total,
  'counts',jsonb_build_object('all',stats.all_count,'collected',stats.collected_count,
      'uncollected',stats.uncollected_count,'unknown',stats.unknown_count),
  'page',$14::bigint,'limit',$9,'sort',$8
) || CASE WHEN $17 IS NULL THEN '{}'::jsonb ELSE jsonb_build_object('sync_revision',(SELECT revision::text FROM sync_scope)) END
  || CASE WHEN $16 IS NULL THEN '{}'::jsonb ELSE jsonb_build_object('sections',coalesce((
  SELECT jsonb_agg(jsonb_build_object('key',section_key,'name',label,'count',amount)
    ORDER BY section_key NOT LIKE 'vendor:%',section_key COLLATE "C") FROM sections),'[]'::jsonb)) END
FROM stats
