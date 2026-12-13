WITH owned AS (
    SELECT batch,kind,target_id FROM catalog_apw_receipts
    WHERE batch=$1 AND disposition='created'
)
SELECT o.batch,'site' AS kind,o.target_id,jsonb_build_array(to_jsonb(s),
    (SELECT jsonb_agg(to_jsonb(i) ORDER BY i.entry_url COLLATE "C") FROM catalog_identities i WHERE i.site_id=s.id)) AS after_image
FROM owned o JOIN catalog_sites s ON s.id=o.target_id WHERE o.kind='channels'
UNION ALL
SELECT o.batch,'grp',o.target_id,jsonb_build_array(to_jsonb(g),
    (SELECT jsonb_agg(t.tag_key ORDER BY t.tag_key COLLATE "C") FROM catalog_group_tags t WHERE t.group_id=g.id))
FROM owned o JOIN catalog_groups g ON g.id=o.target_id WHERE o.kind='group_rates'
UNION ALL
SELECT o.batch,'line',o.target_id,to_jsonb(l)
FROM owned o JOIN catalog_lines l ON l.id=o.target_id WHERE o.kind='model_links'
UNION ALL
SELECT o.batch,'quote',o.target_id,to_jsonb(q)
FROM owned o JOIN catalog_quotes q ON q.id=o.target_id WHERE o.kind='quote_reviews'
