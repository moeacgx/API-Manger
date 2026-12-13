WITH apw_group_latest AS (
    SELECT DISTINCT ON (
        b.source_instance,
        gf.data->>'channel_id',
        gf.data->>'id'
    )
        b.batch,
        b.source_instance,
        b.source_revision,
        b.snapshot_id,
        b.exported_at,
        gf.data AS group_data,
        gr.target_id AS group_id,
        cf.data AS channel_data,
        cr.target_id AS site_id
    FROM catalog_apw_batches b
    JOIN access_personal_scope ps
      ON ps.actor_id=b.actor_id AND ps.instance_id=b.instance_id AND ps.actor_id=$11
    JOIN catalog_apw_facts gf ON gf.batch=b.batch AND gf.kind='group_rates'
    JOIN catalog_apw_receipts gr
      ON gr.batch=gf.batch AND gr.kind=gf.kind AND gr.ordinal=gf.ordinal
    JOIN catalog_apw_facts cf
      ON cf.batch=b.batch AND cf.kind='channels'
     AND cf.data->>'id'=gf.data->>'channel_id'
    JOIN catalog_apw_receipts cr
      ON cr.batch=cf.batch AND cr.kind=cf.kind AND cr.ordinal=cf.ordinal
    WHERE NOT EXISTS (SELECT FROM catalog_apw_rollbacks rb WHERE rb.batch=b.batch)
    ORDER BY b.source_instance,gf.data->>'channel_id',gf.data->>'id',
             b.exported_at DESC,b.applied_at DESC,b.batch DESC
),
public_snapshot_latest AS (
    SELECT DISTINCT ON (c.id)
        c.id AS source_id,c.site_id,c.source,c.stable_id,
        s.id AS snapshot_id,s.url,s.captured_at,s.review_required,s.payload
    FROM catalog_sources c
    JOIN catalog_snapshots s ON s.source_id=c.id
    ORDER BY c.id,s.snapshot_order DESC,s.id COLLATE "C" DESC
),
public_group_items AS (
    SELECT p.site_id,p.source,p.stable_id,p.snapshot_id,p.url,p.captured_at,p.review_required,
           gd.value->>'key' AS group_key,gd.value->>'name' AS group_name,
           gd.value->>'multiplier' AS raw_multiplier,
           COALESCE(member_models.model_names,ARRAY[]::text[]) AS model_names,
           jsonb_build_object('source',p.source,'stable_id',p.stable_id,
             'snapshot_id',p.snapshot_id,'url',p.url,'captured_at',p.captured_at,
             'review_required',p.review_required,'raw_multiplier',gd.value->>'multiplier') AS citation
    FROM public_snapshot_latest p
    CROSS JOIN LATERAL jsonb_array_elements(
      CASE WHEN p.payload->'groups'->>'state'='reported'
                AND jsonb_typeof(p.payload->'groups'->'value')='array'
           THEN p.payload->'groups'->'value' ELSE '[]'::jsonb END
    ) AS gd(value)
    LEFT JOIN LATERAL (
      SELECT array_agg(DISTINCT m.value->>'name' ORDER BY m.value->>'name') AS model_names
      FROM jsonb_array_elements(
        CASE WHEN p.payload->'declared_models'->>'state'='reported'
                  AND jsonb_typeof(p.payload->'declared_models'->'value')='array'
             THEN p.payload->'declared_models'->'value' ELSE '[]'::jsonb END
      ) AS m(value)
      WHERE jsonb_typeof(m.value->'groups')='array'
        AND m.value->'groups' ? (gd.value->>'key')
    ) member_models ON true
    WHERE NULLIF(gd.value->>'key','') IS NOT NULL
      AND NULLIF(gd.value->>'name','') IS NOT NULL
),
public_groups AS (
    SELECT p.site_id,p.group_key,
      (array_agg(p.group_name ORDER BY p.captured_at DESC,p.source,p.stable_id))[1] AS group_name,
      CASE WHEN count(DISTINCT p.raw_multiplier) FILTER (WHERE p.raw_multiplier IS NOT NULL)=1
           THEN min(p.raw_multiplier) FILTER (WHERE p.raw_multiplier IS NOT NULL) END AS raw_multiplier,
      COALESCE(array_agg(DISTINCT member.model_name ORDER BY member.model_name)
        FILTER (WHERE member.model_name IS NOT NULL),ARRAY[]::text[]) AS model_names,
      COALESCE(jsonb_agg(p.citation ORDER BY p.source,p.stable_id),'[]'::jsonb) AS citations,
      string_agg(DISTINCT p.source||' '||p.stable_id,' ') AS source_aliases
    FROM public_group_items p
    LEFT JOIN LATERAL unnest(p.model_names) AS member(model_name) ON true
    GROUP BY p.site_id,p.group_key
),
normal_rows AS (
    SELECT
      'catalog:'||s.id||':'||g.id AS row_key,'catalog_group'::text AS record_kind,
      s.id AS site_id,s.name AS site_name,s.entry_url,
      CASE WHEN s.collected THEN 'collected' ELSE 'uncollected' END AS collection_state,
      s.authorization_state,
      NULL::text AS account_id,NULL::text AS account_name,NULL::text AS account_parent_id,
      NULL::text AS account_balance_scale,
      NULL::boolean AS source_channel_enabled,NULL::boolean AS source_group_available,
      NULL::text AS source_instance,NULL::text AS channel_id,
      NULL::text AS vendor_key,
       (SELECT CASE WHEN count(DISTINCT gnt.platform)=1 THEN min(gnt.platform) END
        FROM catalog_site_api_grants gnt
        WHERE gnt.site_id=s.id AND gnt.enabled AND gnt.expires_at>statement_timestamp()) AS platform_key,
      g.id AS group_id,g.upstream_key,g.name AS group_name,g.category_key,
      COALESCE((SELECT array_agg(t.tag_key ORDER BY t.tag_key COLLATE "C")
                FROM catalog_group_tags t WHERE t.group_id=g.id),ARRAY[]::text[]) AS tag_keys,
      COALESCE(models.model_keys,ARRAY[]::text[]) AS model_keys,
      COALESCE(models.models,'[]'::jsonb) AS models,
      COALESCE(models.aliases,ARRAY[]::text[]) AS aliases,
      COALESCE(models.line_count,0)::bigint AS line_count,
      COALESCE(models.listed_line_count,0)::bigint AS listed_line_count,
      pg.raw_multiplier,
      CASE WHEN $7::text IS NULL THEN 'select_model'
           WHEN quote.model_key IS NULL THEN 'model_not_linked'
           ELSE quote.quote_state END AS quote_state,
      quote.model_key AS quote_model_key,quote.model_name AS quote_model_name,
      quote.nominal_multiplier,quote.effective_multiplier,quote.currency,quote.billing_unit,quote.checked_at,
      quote.rank_multiplier AS rank_value,
      COALESCE(pg.citations,'[]'::jsonb) AS source_references,
      concat_ws(' ',s.name,s.entry_url,
        (SELECT string_agg(i.entry_url,' ') FROM catalog_identities i WHERE i.site_id=s.id),
        g.name,g.upstream_key,array_to_string(COALESCE(models.model_keys,ARRAY[]::text[]),' '),
        array_to_string(COALESCE(models.aliases,ARRAY[]::text[]),' ')) AS search_text
    FROM catalog_groups g
    JOIN catalog_sites s ON s.id=g.site_id
    LEFT JOIN public_groups pg ON pg.site_id=s.id AND pg.group_key=g.upstream_key
    LEFT JOIN LATERAL (
      SELECT count(*) AS line_count,count(*) FILTER (WHERE l.listed) AS listed_line_count,
        array_agg(l.model_key ORDER BY l.model_key COLLATE "C") AS model_keys,
        jsonb_agg(jsonb_build_object('line_id',l.id,'key',l.model_key,'name',l.model_name,'listed',l.listed)
          ORDER BY l.model_key COLLATE "C") AS models,
        array_agg(DISTINCT line_alias.alias ORDER BY line_alias.alias) FILTER (WHERE line_alias.alias IS NOT NULL) AS aliases
      FROM catalog_lines l
      LEFT JOIN LATERAL (SELECT l.model_name AS alias UNION ALL SELECT l.model_key) line_alias ON true
      WHERE l.group_id=g.id
    ) models ON true
    LEFT JOIN LATERAL (
      SELECT l.model_key,l.model_name,q.nominal_multiplier::text AS nominal_multiplier,
        q.rank_multiplier::text AS effective_multiplier,q.rank_multiplier,q.currency,q.billing_unit,q.checked_at,
        CASE WHEN q.id IS NULL THEN 'unknown'
             WHEN q.checked_at IS NULL OR NOT q.rank_ready THEN 'unverified'
             WHEN q.valid_until IS NULL OR q.valid_until<=statement_timestamp() THEN 'stale'
             WHEN q.rank_multiplier IS NULL THEN 'unknown'
             WHEN q.currency IS DISTINCT FROM 'CNY' OR q.billing_unit IS DISTINCT FROM 'token_reference' THEN 'incomparable'
             ELSE 'verified' END AS quote_state
      FROM catalog_lines l LEFT JOIN catalog_quotes q ON q.id=l.current_quote_id AND q.line_id=l.id
      WHERE s.collected AND l.group_id=g.id AND $7::text IS NOT NULL AND l.model_key=$7
      ORDER BY l.id COLLATE "C" LIMIT 1
    ) quote ON true
      WHERE NOT EXISTS(
        SELECT FROM catalog_apw_receipts ar
        JOIN catalog_apw_batches ab USING(batch)
        WHERE ar.kind='group_rates' AND ar.target_id=g.id
          AND NOT EXISTS(SELECT FROM catalog_apw_rollbacks rb WHERE rb.batch=ar.batch)
      )
),
apw_rows AS (
    SELECT
        'apw:'||jsonb_build_array(a.source_instance,a.group_data->>'channel_id',a.group_data->>'id')::text AS row_key,
      'account_group'::text AS record_kind,a.site_id,s.name AS site_name,s.entry_url,
      CASE WHEN s.id IS NULL THEN 'unknown' WHEN s.collected THEN 'collected' ELSE 'uncollected' END AS collection_state,
      s.authorization_state,
      'apw:'||jsonb_build_array(a.source_instance,a.group_data->>'channel_id')::text AS account_id,
      a.channel_data->>'name' AS account_name,
      a.channel_data->>'parent_channel_id' AS account_parent_id,
      a.channel_data->>'balance_scale' AS account_balance_scale,
      (a.channel_data->>'enabled')::boolean AS source_channel_enabled,
      (a.group_data->>'available')::boolean AS source_group_available,
      a.source_instance,a.group_data->>'channel_id' AS channel_id,
      NULL::text AS vendor_key,a.channel_data->>'platform' AS platform_key,
       a.group_id,COALESCE(a.group_data->>'upstream_id',a.group_data->>'code',a.group_data->>'id') AS upstream_key,
      a.group_data->>'name' AS group_name,g.category_key,
      COALESCE((SELECT array_agg(t.tag_key ORDER BY t.tag_key COLLATE "C")
                FROM catalog_group_tags t WHERE t.group_id=g.id),ARRAY[]::text[]) AS tag_keys,
      COALESCE(models.model_keys,ARRAY[]::text[]) AS model_keys,
      COALESCE(models.models,'[]'::jsonb) AS models,
      COALESCE(models.aliases,ARRAY[]::text[]) AS aliases,
       cardinality(COALESCE(models.model_keys,ARRAY[]::text[]))::bigint AS line_count,
      COALESCE(lines.listed_line_count,0)::bigint AS listed_line_count,
      a.group_data->>'rate' AS raw_multiplier,
      CASE WHEN $7::text IS NULL THEN 'select_model'
           WHEN quote.model_key IS NULL THEN 'model_not_linked'
           ELSE quote.quote_state END AS quote_state,
      quote.model_key AS quote_model_key,quote.model_name AS quote_model_name,
      quote.nominal_multiplier,quote.effective_multiplier,quote.currency,quote.billing_unit,quote.checked_at,
       quote.rank_multiplier AS rank_value,
       jsonb_build_array(jsonb_build_object(
         'source',a.source_instance,
         'stable_id',(a.group_data->>'channel_id')||'/'||(a.group_data->>'id'),
         'snapshot_id',a.snapshot_id,'url',NULL::text,
         'captured_at',a.exported_at,'review_required',false,
         'source_revision',a.source_revision,
         'channel_id',a.group_data->>'channel_id','group_id',a.group_data->>'id',
         'raw_multiplier',a.group_data->>'rate'
       )) AS source_references,
      concat_ws(' ',s.name,s.entry_url,a.source_instance,a.group_data->>'channel_id',
        a.channel_data->>'name',a.channel_data->>'parent_channel_id',a.channel_data->>'platform',
        a.group_data->>'id',a.group_data->>'name',a.group_data->>'code',a.group_data->>'upstream_id',
        array_to_string(COALESCE(models.model_keys,ARRAY[]::text[]),' '),
        array_to_string(COALESCE(models.aliases,ARRAY[]::text[]),' '),
        (SELECT string_agg(i.entry_url,' ') FROM catalog_identities i WHERE i.site_id=a.site_id)
      ) AS search_text
    FROM apw_group_latest a
    LEFT JOIN catalog_sites s ON s.id=a.site_id
    LEFT JOIN catalog_groups g ON g.id=a.group_id
    LEFT JOIN LATERAL (
      SELECT count(*) AS line_count,count(*) FILTER (WHERE l.listed) AS listed_line_count
      FROM catalog_lines l WHERE l.group_id=a.group_id
    ) lines ON true
    LEFT JOIN LATERAL (
      SELECT
        array_agg(DISTINCT l.data->>'model_key' ORDER BY l.data->>'model_key') AS model_keys,
        jsonb_agg(DISTINCT jsonb_build_object('line_id',c.id,'key',l.data->>'model_key',
          'name',COALESCE(c.model_name,l.data->>'model_key'),'listed',c.listed)) AS models,
        array_agg(DISTINCT alias.value ORDER BY alias.value) FILTER (WHERE alias.value IS NOT NULL) AS aliases
      FROM catalog_apw_facts l
      LEFT JOIN catalog_lines c ON c.group_id=a.group_id AND c.model_key=l.data->>'model_key'
      LEFT JOIN LATERAL (
        SELECT l.data->>'model_key' AS value
        UNION ALL SELECT a.group_data->>'code'
        UNION ALL SELECT a.group_data->>'upstream_id'
        UNION ALL SELECT a.group_data->>'id'
        UNION ALL SELECT t.data->>'group_name'
        FROM jsonb_array_elements_text(l.data->'token_entry_ids') AS linked(token_id)
        JOIN catalog_apw_facts t ON t.batch=l.batch AND t.kind='token_entries'
          AND t.data->>'id'=linked.token_id
        UNION ALL SELECT t.data->>'main_model'
        FROM jsonb_array_elements_text(l.data->'token_entry_ids') AS linked(token_id)
        JOIN catalog_apw_facts t ON t.batch=l.batch AND t.kind='token_entries'
          AND t.data->>'id'=linked.token_id
        UNION ALL SELECT selected.model_alias
        FROM jsonb_array_elements_text(l.data->'token_entry_ids') AS linked(token_id)
        JOIN catalog_apw_facts t ON t.batch=l.batch AND t.kind='token_entries'
          AND t.data->>'id'=linked.token_id
        CROSS JOIN LATERAL jsonb_array_elements_text(t.data->'selected_models') AS selected(model_alias)
      ) alias ON true
      WHERE l.batch=a.batch AND l.kind='model_links'
        AND l.data->>'channel_id'=a.group_data->>'channel_id'
        AND l.data->>'group_rate_id'=a.group_data->>'id'
    ) models ON true
    LEFT JOIN LATERAL (
      SELECT l.model_key,l.model_name,q.nominal_multiplier::text AS nominal_multiplier,
        q.rank_multiplier::text AS effective_multiplier,q.rank_multiplier,q.currency,q.billing_unit,q.checked_at,
        CASE WHEN q.id IS NULL THEN 'unknown'
             WHEN q.checked_at IS NULL OR NOT q.rank_ready THEN 'unverified'
             WHEN q.valid_until IS NULL OR q.valid_until<=statement_timestamp() THEN 'stale'
             WHEN q.rank_multiplier IS NULL THEN 'unknown'
             WHEN q.currency IS DISTINCT FROM 'CNY' OR q.billing_unit IS DISTINCT FROM 'token_reference' THEN 'incomparable'
             ELSE 'verified' END AS quote_state
      FROM catalog_lines l LEFT JOIN catalog_quotes q ON q.id=l.current_quote_id AND q.line_id=l.id
      WHERE s.collected AND l.group_id=a.group_id AND $7::text IS NOT NULL AND l.model_key=$7
      ORDER BY l.id COLLATE "C" LIMIT 1
    ) quote ON true
),
public_rows AS (
    SELECT 'public:'||jsonb_build_array(p.site_id,p.group_key)::text AS row_key,
      'public_reference'::text AS record_kind,p.site_id,s.name AS site_name,s.entry_url,
      CASE WHEN s.collected THEN 'collected' ELSE 'uncollected' END AS collection_state,
      s.authorization_state,
      NULL::text AS account_id,NULL::text AS account_name,NULL::text AS account_parent_id,
      NULL::text AS account_balance_scale,
      NULL::boolean AS source_channel_enabled,NULL::boolean AS source_group_available,
      NULL::text AS source_instance,NULL::text AS channel_id,NULL::text AS vendor_key,NULL::text AS platform_key,
      NULL::text AS group_id,p.group_key AS upstream_key,p.group_name,NULL::text AS category_key,
      ARRAY[]::text[] AS tag_keys,ARRAY[]::text[] AS model_keys,
       (SELECT COALESCE(jsonb_agg(jsonb_build_object('key',NULL::text,'name',member.model_name,'listed',NULL::boolean)
            ORDER BY member.model_name COLLATE "C"), '[]'::jsonb)
       FROM unnest(p.model_names) AS member(model_name)) AS models,
      p.model_names AS aliases,0::bigint AS line_count,0::bigint AS listed_line_count,
      p.raw_multiplier,'public_reference'::text AS quote_state,
      NULL::text AS quote_model_key,NULL::text AS quote_model_name,
      NULL::text AS nominal_multiplier,NULL::text AS effective_multiplier,
      NULL::text AS currency,NULL::text AS billing_unit,NULL::timestamptz AS checked_at,
      NULL::numeric AS rank_value,p.citations AS source_references,
      concat_ws(' ',s.name,s.entry_url,p.group_name,p.group_key,p.source_aliases,
        array_to_string(p.model_names,' '),
        (SELECT string_agg(i.entry_url,' ') FROM catalog_identities i WHERE i.site_id=p.site_id)
      ) AS search_text
    FROM public_groups p JOIN catalog_sites s ON s.id=p.site_id
    WHERE NOT EXISTS(SELECT FROM catalog_groups g WHERE g.site_id=p.site_id AND g.upstream_key=p.group_key)
),
group_rows AS (
    SELECT * FROM normal_rows
    UNION ALL SELECT * FROM apw_rows
    UNION ALL SELECT * FROM public_rows
),
filtered AS (
    SELECT r.*,
      CASE
        WHEN $8<>'price' THEN 'not_requested'
        WHEN r.record_kind='public_reference' THEN 'reference_only'
        WHEN $7::text IS NULL THEN 'select_model'
        WHEN r.category_key IS NULL THEN 'purpose_unknown'
        WHEN r.vendor_key IS NULL THEN 'vendor_unknown'
        WHEN r.quote_state<>'verified' THEN 'quote_unknown'
        ELSE 'ranked'
      END AS rank_state
    FROM group_rows r
    WHERE ($2::text[] IS NULL OR cardinality($2::text[])=0 OR NOT EXISTS(
        SELECT FROM unnest($2::text[]) AS terms(term)
        WHERE strpos(lower(COALESCE(r.search_text,'')),term)=0
    ))
      AND ($3::text IS NULL OR ($3='unknown' AND r.vendor_key IS NULL) OR r.vendor_key=$3)
      AND ($4::text IS NULL OR ($4='unknown' AND r.platform_key IS NULL) OR r.platform_key=$4)
      AND ($5::text IS NULL OR r.category_key=$5)
      AND ($6::text IS NULL OR r.tag_keys @> ARRAY[$6]::text[])
      AND ($7::text IS NULL OR r.model_keys @> ARRAY[$7]::text[]
           OR (r.record_kind='public_reference' AND EXISTS(
               SELECT FROM jsonb_array_elements(r.models) m(value)
               WHERE m.value->>'name'=$7
           )))
),
ranked AS (
    SELECT f.*,
      CASE WHEN f.rank_state='ranked' THEN
        rank() OVER (PARTITION BY f.vendor_key,f.category_key,f.quote_model_key,f.currency,f.billing_unit
                     ORDER BY f.rank_value ASC)
      END AS price_rank
    FROM filtered f
),
scoped AS (
    SELECT * FROM ranked
    WHERE $1='all'
       OR ($1='collected' AND collection_state='collected')
       OR ($1='uncollected' AND collection_state='uncollected')
),
stats AS (
    SELECT
      (SELECT count(*) FROM scoped) AS total,
      (SELECT count(*) FROM filtered) AS all_count,
      (SELECT count(*) FROM filtered WHERE collection_state='collected') AS collected_count,
      (SELECT count(*) FROM filtered WHERE collection_state='uncollected') AS uncollected_count,
      (SELECT count(*) FROM filtered WHERE collection_state='unknown') AS unknown_count
),
paged AS (
    SELECT * FROM scoped
    ORDER BY CASE WHEN $8='price' AND price_rank IS NOT NULL THEN 0 ELSE 1 END,
      price_rank ASC NULLS LAST,site_name COLLATE "C" NULLS LAST,
      source_instance COLLATE "C" NULLS FIRST,channel_id COLLATE "C" NULLS FIRST,
      group_name COLLATE "C",row_key COLLATE "C"
    LIMIT $9 OFFSET $10
)
SELECT jsonb_build_object(
  'items',COALESCE((SELECT jsonb_agg(jsonb_build_object(
    'row_id',p.row_key,'record_kind',p.record_kind,
    'site_id',p.site_id,'site_name',p.site_name,'entry_url',p.entry_url,
    'collection_state',p.collection_state,'authorization_state',p.authorization_state,
    'account_id',p.account_id,'account_name',p.account_name,
    'account_parent_id',p.account_parent_id,'account_balance_scale',p.account_balance_scale,
    'source_channel_enabled',p.source_channel_enabled,
    'source_group_available',p.source_group_available,
    'account_source',p.source_instance,
    'channel_id',p.channel_id,'vendor',p.vendor_key,'platform',p.platform_key,
    'group_id',p.group_id,'upstream_key',p.upstream_key,'group_name',p.group_name,
    'category_key',p.category_key,'tag_keys',p.tag_keys,
    'models',p.models,'model_keys',p.model_keys,'aliases',p.aliases,
    'line_count',p.line_count,'listed_line_count',p.listed_line_count,
    'raw_multiplier',p.raw_multiplier,'quote_state',p.quote_state,
    'quote_model_key',p.quote_model_key,'quote_model_name',p.quote_model_name,
    'nominal_multiplier',p.nominal_multiplier,'effective_multiplier',p.effective_multiplier,
    'currency',p.currency,'billing_unit',p.billing_unit,'checked_at',p.checked_at,
    'price_rank',p.price_rank,'rank_state',p.rank_state,
    'source_references',p.source_references
  ) ORDER BY CASE WHEN $8='price' AND p.price_rank IS NOT NULL THEN 0 ELSE 1 END,
      p.price_rank ASC NULLS LAST,p.site_name COLLATE "C" NULLS LAST,
      p.source_instance COLLATE "C" NULLS FIRST,p.channel_id COLLATE "C" NULLS FIRST,
      p.group_name COLLATE "C",p.row_key COLLATE "C") FROM paged p),'[]'::jsonb),
  'total',stats.total,
  'counts',jsonb_build_object('all',stats.all_count,'collected',stats.collected_count,
      'uncollected',stats.uncollected_count,'unknown',stats.unknown_count),
  'page',$12,'limit',$9,'sort', $8
)
FROM stats
