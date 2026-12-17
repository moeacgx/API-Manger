-- 仅投影当前账号明确绑定的组键，分组页无需接收令牌明细。
WITH current_sync AS MATERIALIZED (
    SELECT * FROM catalog_current_account_sync WHERE site_id=$1 AND account_id=$2
), tokens AS MATERIALIZED (
    SELECT item FROM current_sync t CROSS JOIN LATERAL jsonb_array_elements(t.items) AS entries(item)
    WHERE t.resource='tokens' AND t.snapshot_id IS NOT NULL
), linked_codes AS (
    SELECT jsonb_array_elements_text(item->'linked_group_keys') AS code FROM tokens
), linked_groups AS (
    SELECT g->>'key' AS group_key FROM current_sync c
    CROSS JOIN LATERAL jsonb_array_elements(c.items) AS groups(g)
    WHERE c.resource='catalog' AND c.snapshot_id IS NOT NULL AND (
        g->>'key' IN (SELECT code FROM linked_codes)
        OR g->>'code' IN (SELECT code FROM linked_codes)
    )
)
SELECT jsonb_build_object('site_id',$1::text,'account_id',$2::text,
    'connection_version',c.version,'grant_generation',max(s.grant_generation)::text,
    'can_refresh',$3::boolean,
    'token_group_keys',ARRAY(SELECT group_key FROM linked_groups),
    'resources', jsonb_object_agg(k.resource,jsonb_build_object(
        'phase',CASE WHEN c.version IS NULL THEN 'disconnected'
            WHEN s.resource IS NULL THEN 'blocked' ELSE coalesce(j.phase,'idle') END,
        'attempted_at',j.attempted_at,'success_at',j.success_at,'failure',j.failure,
        'count',jsonb_array_length(j.items),'snapshot_id',j.snapshot_id::text,'revision',j.revision::text,
        'items',CASE WHEN $4::boolean AND k.resource='tokens' THEN j.items END)))
FROM (VALUES ('catalog'),('tokens')) AS k(resource)
LEFT JOIN catalog_site_api_connections c ON c.site_id=$1 AND c.account_id=$2
LEFT JOIN catalog_account_read_scope s ON s.site_id=c.site_id AND s.account_id=c.account_id
    AND s.resource=k.resource
LEFT JOIN current_sync j ON j.site_id=s.site_id AND j.account_id=s.account_id
    AND j.resource=s.resource AND j.grant_generation=s.grant_generation
GROUP BY c.version
