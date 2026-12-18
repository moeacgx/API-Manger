-- 模型维度先聚合再分页，按可见站点和分组去重。
, model_entries AS (
    SELECT f.row_key, f.site_id, f.sort_multiplier, q.rank_multiplier, coalesce(m.model_key,m.model_name) AS key,
      coalesce(m.model_name,m.model_key) AS name,
      coalesce(m.vendor_name,CASE WHEN cardinality(f.vendor_hints)=1 THEN inferred.label END) AS vendor
    FROM filtered f JOIN attributed m USING(row_key)
    LEFT JOIN directory_vendors inferred ON inferred.key=f.vendor_hints[1]
    LEFT JOIN catalog_lines l ON l.id=m.line_id AND l.group_id=f.group_id AND l.model_key=m.model_key
      AND f.collection_state='collected' AND l.listed AND $17 IS NULL AND f.raw_multiplier IS NULL
    LEFT JOIN catalog_quotes q ON q.line_id=l.id AND q.id=l.current_quote_id AND q.rank_ready
      AND q.checked_at<=statement_timestamp() AND q.valid_until>statement_timestamp()
      AND q.currency='CNY' AND q.billing_unit='token_reference'
    WHERE ($1='all' OR f.collection_state=$1)
      AND coalesce(m.model_key,m.model_name) IS NOT NULL
      AND ($3 IS NULL OR CASE WHEN m.vendor_key IS NOT NULL THEN m.vendor_key=$3
        WHEN $3='unknown' THEN coalesce(cardinality(f.vendor_hints),0)=0 ELSE $3=ANY(f.vendor_hints) END)
      AND NOT EXISTS (SELECT FROM unnest($2::text[]) terms(term)
        WHERE strpos(lower(concat_ws(' ',f.site_name,f.group_name,m.model_key,m.model_name)),term)=0)
), models_by_key AS (
    SELECT key,min(name) AS name,count(DISTINCT site_id) AS sites,count(DISTINCT row_key) AS groups,
      CASE WHEN count(DISTINCT vendor)>1 THEN '混合' ELSE min(vendor) END AS vendor,
      -- 仅在模型没有分组原始倍率时使用有效折算报价，避免两种口径直接比价。
      min(sort_multiplier) AS minimum, CASE WHEN min(sort_multiplier) IS NULL THEN min(rank_multiplier) END AS effective_minimum
    FROM model_entries GROUP BY key
), displayed AS (
    SELECT * FROM models_by_key ORDER BY
      CASE WHEN $8='multiplier_desc' THEN -minimum ELSE minimum END NULLS LAST,key COLLATE "C"
    LIMIT $9 OFFSET $10
)
SELECT jsonb_build_object(
  'items',coalesce((SELECT jsonb_agg(jsonb_build_object('key',key,'name',name,'sites',sites,
     'groups',groups,'vendor',vendor,'minimum',minimum::text,'effective_minimum',effective_minimum::text)
     ORDER BY CASE WHEN $8='multiplier_desc' THEN -minimum ELSE minimum END NULLS LAST,key COLLATE "C")
     FROM displayed),'[]'::jsonb),
  'vendors',(SELECT coalesce(jsonb_agg(jsonb_build_object('key',key,'name',label) ORDER BY label),'[]'::jsonb)
    FROM directory_vendors),
  'total',(SELECT count(*) FROM models_by_key),'page',$14::bigint,'limit',$9::bigint
)
