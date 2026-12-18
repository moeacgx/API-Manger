-- 只返回管理员当前可见的命中分组和来源名称，省去模型展开、报价与令牌信息。
, preview_page AS (
    SELECT * FROM candidates
    ORDER BY site_name COLLATE "C" NULLS LAST, group_name COLLATE "C", row_key COLLATE "C"
    LIMIT $9 OFFSET $10
)
SELECT jsonb_build_object(
    'total', (SELECT count(*) FROM candidates), 'page', $14::bigint, 'limit', $9::bigint,
    'items', coalesce(jsonb_agg(jsonb_build_object(
        'row_id', row_key, 'site_id', site_id, 'site_name', site_name, 'group_name', group_name,
        'account_name', account_name, 'channel_name', channel_data->>'name', 'channel_id', channel_id,
        'record_kind', record_kind, 'source_instance', source_instance, 'upstream_key', upstream_key,
        'matched_keywords', index_hits, 'raw_multiplier', raw_multiplier
    ) ORDER BY site_name COLLATE "C" NULLS LAST, group_name COLLATE "C", row_key COLLATE "C"), '[]'::jsonb)
) FROM preview_page
