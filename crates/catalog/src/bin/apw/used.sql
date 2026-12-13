WITH owned AS (SELECT kind,target_id FROM catalog_apw_created WHERE batch=$1),
s AS (SELECT target_id AS id FROM owned WHERE kind='site'),
g AS (SELECT target_id AS id FROM owned WHERE kind='grp'),
l AS (SELECT target_id AS id FROM owned WHERE kind='line')
SELECT EXISTS (
    SELECT FROM catalog_groups WHERE site_id IN (TABLE s) AND id NOT IN (TABLE g)
    UNION ALL SELECT FROM catalog_lines WHERE group_id IN (TABLE g) AND id NOT IN (TABLE l)
    UNION ALL SELECT FROM catalog_quotes WHERE line_id IN (TABLE l) AND id NOT IN (SELECT target_id FROM owned WHERE kind='quote')
    UNION ALL SELECT FROM catalog_sources WHERE site_id IN (TABLE s)
    UNION ALL SELECT FROM catalog_favorites WHERE site_id IN (TABLE s)
    UNION ALL SELECT FROM catalog_site_icons WHERE site_id IN (TABLE s)
    UNION ALL SELECT FROM catalog_manual_icons WHERE site_id IN (TABLE s)
    UNION ALL SELECT FROM catalog_site_api_connections WHERE site_id IN (TABLE s)
    UNION ALL SELECT FROM catalog_upstream_accounts a WHERE a.site_id IN (TABLE s) AND a.apw_batch IS DISTINCT FROM $1
    UNION ALL SELECT FROM catalog_upstream_accounts a WHERE a.apw_batch=$1 AND (
        a.version<>1 OR EXISTS(SELECT FROM catalog_account_groups x WHERE x.account_id=a.id
          AND NOT EXISTS(SELECT FROM catalog_apw_created c WHERE c.batch=$1 AND c.kind='grp' AND c.target_id=x.group_id))
        OR EXISTS(SELECT FROM catalog_site_api_connections x WHERE x.account_id=a.id)
        OR EXISTS(SELECT FROM catalog_site_api_grants x WHERE x.account_id=a.id)
        OR EXISTS(SELECT FROM catalog_site_api_audit x WHERE x.account_id=a.id))
    UNION ALL SELECT FROM catalog_group_model_vendors WHERE group_id IN (TABLE g)
    UNION ALL SELECT FROM catalog_site_api_grants WHERE site_id IN (TABLE s)
    UNION ALL SELECT FROM catalog_site_api_audit WHERE site_id IN (TABLE s)
    UNION ALL SELECT FROM ops_knowledge_catalog_targets WHERE site_id IN (TABLE s) OR group_id IN (TABLE g) OR line_id IN (TABLE l)
    UNION ALL SELECT FROM catalog_admin_evidence WHERE group_id IN (TABLE g)
    UNION ALL SELECT FROM catalog_suggestions WHERE group_id IN (TABLE g)
    UNION ALL SELECT FROM catalog_analyses WHERE group_id IN (TABLE g) OR site_id IN (TABLE s)
    UNION ALL SELECT FROM catalog_publication_sources WHERE group_id IN (TABLE g)
    UNION ALL SELECT FROM catalog_publication_source_history WHERE group_id IN (TABLE g)
    UNION ALL SELECT FROM intake_jobs WHERE line_id IN (TABLE l) OR site_id IN (TABLE s)
    UNION ALL SELECT FROM intake_execution_items WHERE line_id IN (TABLE l)
    UNION ALL SELECT FROM intake_executions WHERE cursor_group IN (TABLE g) OR cursor_line IN (TABLE l)
    UNION ALL SELECT FROM quality_targets WHERE line_id IN (TABLE l)
    UNION ALL SELECT FROM quality_plan_scopes WHERE line_id IN (TABLE l)
    UNION ALL SELECT FROM quality_line_budgets WHERE line_id IN (TABLE l)
    UNION ALL SELECT FROM quality_jobs WHERE line_id IN (TABLE l)
    UNION ALL SELECT FROM quality_artifacts WHERE line_id IN (TABLE l)
    UNION ALL SELECT FROM quality_model_test_authorities WHERE line_id IN (TABLE l)
    UNION ALL SELECT FROM ops_knowledge_agent_authorities WHERE group_id IN (TABLE g) OR line_id IN (TABLE l)
    UNION ALL SELECT FROM ops_knowledge_entries WHERE group_id IN (TABLE g)
    UNION ALL SELECT FROM ops_knowledge_grants WHERE group_id IN (TABLE g)
    UNION ALL SELECT FROM catalog_apw_receipts r WHERE r.batch<>$1 AND r.kind='channels' AND r.target_id IN (TABLE s)
        AND NOT EXISTS (SELECT FROM catalog_apw_rollbacks b WHERE b.batch=r.batch)
    UNION ALL SELECT FROM catalog_apw_receipts r JOIN catalog_apw_facts f USING(batch,kind,ordinal)
        JOIN catalog_apw_batches b USING(batch) JOIN catalog_upstream_accounts a
          ON a.source_instance=b.source_instance AND a.channel_id=f.data->>'id'
        WHERE r.batch<>$1 AND r.kind='channels' AND a.apw_batch=$1
          AND NOT EXISTS (SELECT FROM catalog_apw_rollbacks rb WHERE rb.batch=r.batch)
)
