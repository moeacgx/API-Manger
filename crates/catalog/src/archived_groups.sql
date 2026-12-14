-- The caller supplies viewer(actor_id,site_id). Keep the same authority order in every
-- read: latest non-rolled-back fact per source/channel/original group, then
-- validate its exact receipt and account edge. Never fall back to an older rate.
batches AS MATERIALIZED (
    SELECT b.batch,b.source_instance,b.source_revision,b.snapshot_id,b.exported_at,b.applied_at
    FROM catalog_apw_batches b JOIN access_personal_scope ps
      ON ps.actor_id=b.actor_id AND ps.instance_id=b.instance_id
    JOIN viewer v ON v.actor_id=ps.actor_id
    WHERE NOT EXISTS (SELECT FROM catalog_apw_rollbacks rb WHERE rb.batch=b.batch)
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
      AND ((SELECT site_id FROM viewer) IS NULL OR EXISTS (
        SELECT FROM catalog_account_directory account
        JOIN catalog_account_groups ag ON ag.account_id=account.id AND ag.site_id=account.site_id
        JOIN viewer v ON v.actor_id=account.actor_id AND v.site_id=account.site_id
        WHERE account.source_instance=b.source_instance AND account.channel_id=c.channel_id
          AND ag.upstream_key=f.data->>'id'
      ))
    ORDER BY b.source_instance,c.channel_id,f.data->>'id',b.exported_at DESC,b.applied_at DESC,b.batch DESC
), archived_values AS NOT MATERIALIZED (
    SELECT a.*,
      CASE WHEN (a.group_id IS NULL OR EXISTS (
        SELECT FROM catalog_account_directory account
        JOIN catalog_account_groups ag ON ag.account_id=account.id AND ag.site_id=account.site_id
        JOIN viewer v ON v.actor_id=account.actor_id
        WHERE account.source_instance=a.source_instance AND account.channel_id=a.channel_id
          AND account.site_id=a.site_id AND ag.group_id=a.group_id AND ag.upstream_key=a.group_data->>'id'
      )) AND jsonb_typeof(a.group_data->'rate') IN ('string','number')
        AND length(a.group_data->>'rate')<=80 AND a.group_data->>'rate' ~ '^-?[0-9]+(\.[0-9]+)?$'
      THEN a.group_data->>'rate' END AS raw_multiplier
    FROM archived a
)
