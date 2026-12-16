-- A history row is one array position in one export, not a live token.
WITH account AS MATERIALIZED (
    SELECT a.* FROM catalog_account_directory a
    WHERE a.site_id=$1 AND a.id=$2 AND (a.actor_id IS NULL OR a.actor_id=$3)
), channel AS MATERIALIZED (
    SELECT b.batch,b.exported_at,a.channel_id
    FROM account a JOIN catalog_apw_batches b ON b.actor_id=a.actor_id
      AND b.instance_id=a.instance_id AND b.source_instance=a.source_instance
    JOIN access_personal_scope ps ON ps.actor_id=b.actor_id AND ps.instance_id=b.instance_id
    JOIN catalog_apw_facts c ON c.batch=b.batch AND c.kind='channels' AND c.data->>'id'=a.channel_id
    JOIN catalog_apw_receipts r ON (r.batch,r.kind,r.ordinal)=(c.batch,c.kind,c.ordinal)
    WHERE NOT EXISTS (SELECT FROM catalog_apw_rollbacks rb WHERE rb.batch=b.batch)
    GROUP BY b.batch,b.exported_at,a.channel_id
    HAVING count(*)=1 AND bool_and(r.target_id IS NOT DISTINCT FROM $1 AND r.disposition IN ('created','reused')
      AND r.digest=encode(sha256(convert_to(c.data::text,'UTF8')),'hex'))
), entries AS MATERIALIZED (
    SELECT c.batch,c.exported_at,t.ordinal,t.data,
      count(*) OVER (PARTITION BY c.batch,t.data->>'id') AS occurrences,
      t.data->>'channel_id'=c.channel_id AND r.disposition='archived' AND r.target_id IS NULL
        AND r.digest=encode(sha256(convert_to(t.data::text,'UTF8')),'hex') AS valid
    FROM channel c JOIN catalog_apw_facts t ON t.batch=c.batch AND t.kind='token_entries'
    JOIN catalog_apw_receipts r ON (r.batch,r.kind,r.ordinal)=(t.batch,t.kind,t.ordinal)
), history AS MATERIALIZED (
    SELECT * FROM entries WHERE valid AND occurrences=1 AND nullif(data->>'id','') IS NOT NULL
      AND jsonb_typeof(data->'enabled')='boolean'
), page AS MATERIALIZED (
    SELECT * FROM history ORDER BY exported_at DESC,batch,ordinal LIMIT $5::bigint OFFSET (($4::bigint-1)*$5)
), linked AS (
    -- Only the explicit import edge can associate a token with a projected
    -- group. token_entries.group_id is source text, not a catalog identity.
    SELECT p.batch,p.ordinal,array_agg(DISTINCT g.data->>'name' ORDER BY g.data->>'name') AS names
    FROM page p JOIN catalog_apw_facts f ON f.batch=p.batch AND f.kind='model_links'
      AND f.data->>'channel_id'=p.data->>'channel_id' AND (f.data->'token_entry_ids') ? (p.data->>'id')
    JOIN catalog_apw_receipts lr ON (lr.batch,lr.kind,lr.ordinal)=(f.batch,f.kind,f.ordinal)
      AND lr.disposition IN ('created','reused') AND lr.digest=encode(sha256(convert_to(f.data::text,'UTF8')),'hex')
    JOIN catalog_lines l ON l.id=lr.target_id AND l.model_key=f.data->>'model_key'
    JOIN catalog_account_groups ag ON ag.group_id=l.group_id AND ag.site_id=$1 AND ag.account_id=$2
      AND ag.upstream_key=f.data->>'group_rate_id'
    JOIN catalog_apw_facts g ON g.batch=p.batch AND g.kind='group_rates'
      AND g.data->>'channel_id'=p.data->>'channel_id' AND g.data->>'id'=ag.upstream_key
    JOIN catalog_apw_receipts gr ON (gr.batch,gr.kind,gr.ordinal)=(g.batch,g.kind,g.ordinal)
      AND gr.target_id=ag.group_id AND gr.disposition IN ('created','reused')
      AND gr.digest=encode(sha256(convert_to(g.data::text,'UTF8')),'hex')
    GROUP BY p.batch,p.ordinal
)
SELECT jsonb_build_object('site_id',a.site_id,'account_id',a.id,'page',$4,'limit',$5,
  'mapped',EXISTS(SELECT FROM channel),'total',(SELECT count(*) FROM history),
  'items',coalesce((SELECT jsonb_agg(jsonb_build_object(
    'exported_at',p.exported_at,'enabled_at_export',p.data->'enabled',
    'recorded_group_name',nullif(p.data->>'group_name',''),
    'linked_groups',coalesce(linked.names,ARRAY[]::text[]),
    'main_model',nullif(p.data->>'main_model',''),
    'selected_models',ARRAY(SELECT DISTINCT m #>> '{}' FROM jsonb_array_elements(p.data->'selected_models') m
      WHERE jsonb_typeof(m)='string' AND m #>> '{}' <> '' ORDER BY 1)
  ) ORDER BY p.exported_at DESC,p.batch,p.ordinal) FROM page p LEFT JOIN linked USING(batch,ordinal)),'[]'::jsonb))
FROM account a
