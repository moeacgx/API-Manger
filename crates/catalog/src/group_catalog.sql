, ranks AS (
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
), paged AS MATERIALIZED (
    SELECT f.*,r.price_rank FROM filtered f LEFT JOIN ranks r USING(row_key) LEFT JOIN section_order USING(row_key)
    WHERE $1='all' OR collection_state=$1
    ORDER BY price_rank NULLS LAST,sort_multiplier NULLS LAST,position_in_section,section_key COLLATE "C",site_name COLLATE "C" NULLS LAST,source_instance COLLATE "C" NULLS FIRST,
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
    'category_key',p.category_key,'tag_keys',labels.confirmed,'matched_tag',labels.inferred,
    'tag_pending',labels.pending,'group_description',p.group_description,
    'classification_state',CASE WHEN p.record_kind='public_reference' THEN 'not_applicable' ELSE coalesce(cl.state,'needs_review') END,
    'classification_source',cl.source,'classification_actor_id',cl.actor_id,'classification_at',cl.decided_at,
    'classification_matches',coalesce(cl.matches,'[]'::jsonb)
  ) || jsonb_build_object(
    'models',p.models,'model_keys',p.model_keys,'aliases',p.aliases,
    'vendor_keys',p.vendor_keys,'vendor_assignments',p.vendor_assignments,
    'group_vendor_assignments',p.group_vendor_assignments,
    'line_count',cardinality(p.model_keys),'listed_line_count',(SELECT count(*) FROM catalog_lines line WHERE line.group_id=p.group_id AND line.listed),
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
  ) || jsonb_build_object('has_token',CASE WHEN (SELECT can_read_tokens FROM viewer) AND p.account_id IS NOT NULL
      AND p.source_instance IS NULL THEN EXISTS (
        SELECT FROM catalog_current_account_sync sync
        JOIN catalog_account_directory account ON account.site_id=sync.site_id AND account.id=sync.account_id
        CROSS JOIN LATERAL jsonb_array_elements(sync.items) t
        WHERE sync.resource='tokens' AND sync.snapshot_id IS NOT NULL
          AND sync.site_id=p.site_id AND sync.account_id=p.account_id
          AND (account.actor_id IS NULL OR account.actor_id=$11)
          AND ((t->'linked_group_keys') ? p.upstream_key OR (t->'linked_group_keys') ? (p.group_data->>'code'))
      ) ELSE false END)
    || CASE WHEN $16 IS NULL THEN '{}'::jsonb ELSE jsonb_build_object('section_key',p.section_key,'lowest_quote',best.quote) END
    ORDER BY p.price_rank NULLS LAST,p.sort_multiplier NULLS LAST,p.section_key COLLATE "C",p.site_name COLLATE "C" NULLS LAST,p.source_instance COLLATE "C" NULLS FIRST,
      p.channel_id COLLATE "C" NULLS FIRST,p.group_name COLLATE "C",p.row_key COLLATE "C") FROM paged p
    CROSS JOIN LATERAL catalog_group_labels(p.group_id,p.group_name,p.group_description,p.category_key,(SELECT rules FROM tag_rules)) labels
    LEFT JOIN LATERAL (SELECT * FROM catalog_group_classification_status c WHERE c.group_id=p.group_id OFFSET 0) cl ON true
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
  'vendors',(SELECT coalesce(jsonb_agg(jsonb_build_object('key',key,'name',label) ORDER BY label),'[]'::jsonb)
    FROM directory_vendors),
  'total',stats.total,
  'counts',jsonb_build_object('all',stats.all_count,'collected',stats.collected_count,
      'uncollected',stats.uncollected_count,'unknown',stats.unknown_count),
  'page',$14::bigint,'limit',$9,'sort',$8
) || CASE WHEN $17 IS NULL THEN '{}'::jsonb ELSE jsonb_build_object('sync_revision',(SELECT revision::text FROM sync_scope)) END
  || CASE WHEN $16 IS NULL THEN '{}'::jsonb ELSE jsonb_build_object('sections',coalesce((
  SELECT jsonb_agg(jsonb_build_object('key',section_key,'name',label,'count',amount)
    ORDER BY section_key NOT LIKE 'vendor:%',section_key COLLATE "C") FROM sections),'[]'::jsonb)) END
FROM stats
