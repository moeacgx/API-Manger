-- The caller supplies viewer(actor_id,site_id). Keep the same authority order in every
-- read: latest non-rolled-back fact per source/channel/original group, then
-- validate its exact receipt and account edge. Never fall back to an older rate.
batches AS MATERIALIZED (
    SELECT b.batch,b.source_instance,b.source_revision,b.snapshot_id,b.exported_at,b.applied_at
    FROM catalog_apw_batches b JOIN access_personal_scope ps
      ON ps.actor_id=b.actor_id AND ps.instance_id=b.instance_id
    JOIN viewer v ON v.actor_id=ps.actor_id
    WHERE NOT EXISTS (SELECT FROM catalog_apw_rollbacks rb WHERE rb.batch=b.batch)
), archive_accounts AS MATERIALIZED (
    -- 个人范围和撤销状态只解析一次。保留账号所有者，后续仍按查看者和精确分组边校验。
    SELECT id,site_id,actor_id,source_instance,channel_id,display_name
    FROM catalog_account_directory WHERE source_instance IS NOT NULL
), channels AS MATERIALIZED (
    SELECT f.batch,f.data->>'id' AS channel_id,f.data,r.target_id AS site_id
    FROM batches b JOIN catalog_apw_facts f USING(batch)
    JOIN catalog_apw_receipts r USING(batch,kind,ordinal)
    WHERE f.kind='channels'
), archived AS MATERIALIZED (
    SELECT DISTINCT ON (b.source_instance,c.channel_id,f.data->>'id')
      b.source_instance,c.channel_id,c.site_id,c.data AS channel_data,f.data AS group_data,
      r.target_id AS group_id,b.snapshot_id,b.source_revision,b.exported_at,b.batch
    FROM batches b JOIN catalog_apw_facts f USING(batch)
    JOIN catalog_apw_receipts r USING(batch,kind,ordinal)
    JOIN channels c ON c.batch=b.batch AND c.channel_id=f.data->>'channel_id'
    WHERE f.kind='group_rates'
      AND ((SELECT site_id FROM viewer) IS NULL OR (b.source_instance,c.channel_id,f.data->>'id') IN (
        SELECT account.source_instance,account.channel_id,ag.upstream_key FROM archive_accounts account
        JOIN catalog_account_groups ag ON ag.account_id=account.id AND ag.site_id=account.site_id
        JOIN viewer v ON v.actor_id=account.actor_id AND v.site_id=account.site_id
      ))
    ORDER BY b.source_instance,c.channel_id,f.data->>'id',b.exported_at DESC,b.applied_at DESC,b.batch DESC
), archived_values AS NOT MATERIALIZED (
    SELECT a.*,account.id AS account_id,account.display_name AS account_name,
      account.site_id AS account_site_id,account.actor_id,
      CASE WHEN (a.group_id IS NULL OR ag.group_id IS NOT NULL)
        AND jsonb_typeof(a.group_data->'rate') IN ('string','number')
        AND length(a.group_data->>'rate')<=80 AND a.group_data->>'rate' ~ '^-?[0-9]+(\.[0-9]+)?$'
      THEN a.group_data->>'rate' END AS raw_multiplier
    FROM archived a
    LEFT JOIN archive_accounts account
      ON account.source_instance=a.source_instance AND account.channel_id=a.channel_id
    LEFT JOIN catalog_account_groups ag ON ag.group_id=a.group_id AND ag.site_id=a.site_id
      AND ag.account_id=account.id AND account.site_id=a.site_id AND ag.upstream_key=a.group_data->>'id'
      AND account.actor_id=(SELECT actor_id FROM viewer)
)
