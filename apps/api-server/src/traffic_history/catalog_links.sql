-- 实例、渠道、下游组、请求模型与上游线路必须同时吻合。排除模拟下发。
SELECT t.target_key AS target, min(l.id) AS line_id,
       ceil(extract(epoch FROM max(b.updated_at)))::bigint AS since
FROM traffic_history_targets t
JOIN access_instance_targets registered ON registered.stable_key=t.target_key AND registered.instance_id=t.instance_id
JOIN downstream_binding_intents b ON b.remote_channel_id=t.channel_id::text
  AND b.key_snapshot->>'target_group'=t.group_code AND b.key_snapshot->>'model_id'=t.requested_model
  AND b.state IN ('confirmed','unchanged') AND b.result->'simulated'='false'::jsonb
JOIN access_instance_targets a ON a.instance_id=t.instance_id AND a.stable_key=b.key_snapshot->>'downstream_instance'
JOIN catalog_lines l ON l.id=b.key_snapshot->>'upstream_line_id' AND l.model_key=t.upstream_model
JOIN catalog_groups g ON g.id=l.group_id
JOIN catalog_sites site ON site.id=g.site_id AND site.collected
LEFT JOIN catalog_account_groups ag ON ag.group_id=l.group_id
LEFT JOIN catalog_account_directory u ON u.id=ag.account_id AND u.site_id=ag.site_id
WHERE t.enabled AND (
    ($5::text IS NULL AND t.instance_id=ANY($2::bigint[]))
    OR t.target_key=$5
)
  AND ($4::text IS NULL OR l.model_key=$4)
GROUP BY t.target_key
HAVING count(DISTINCT l.id)=1 AND bool_and(ag.account_id IS NULL OR (u.id IS NOT NULL AND (u.actor_id IS NULL OR u.actor_id=$1)))
   AND ($5 IS NOT NULL OR min(l.group_id)=ANY($3::text[]))
ORDER BY t.target_key
