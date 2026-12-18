-- 先核对站点、线路、计划版本及全计划授权，再展开真实试测样本。
WITH rounds AS (
    SELECT g.site_id, g.id AS group_id, l.id AS line_id, r.recorded_at, r.evidence
    FROM catalog_groups g
    JOIN catalog_sites site ON site.id = g.site_id AND site.collected
    JOIN catalog_lines l ON l.group_id = g.id
    JOIN catalog_account_groups ag ON ag.group_id = g.id AND ag.site_id = g.site_id
    JOIN catalog_account_directory u ON u.id = ag.account_id AND u.site_id = ag.site_id
    JOIN quality_jobs j ON j.line_id = l.id
    JOIN quality_rounds r ON r.job_id = j.id
    JOIN quality_plan_scopes sc ON sc.plan_key = j.plan_key AND sc.version = j.plan_version AND sc.line_id = l.id
    JOIN quality_plan_versions plan ON plan.plan_key = sc.plan_key AND plan.version = sc.version
    JOIN quality_target_versions target ON target.line_id = l.id AND target.version = j.target_version
    WHERE g.id = ANY($1::text[]) AND ($2::text IS NULL OR l.model_key = $2)
      AND (u.actor_id IS NULL OR u.actor_id = $3)
      AND r.recorded_at >= statement_timestamp() - interval '7 days' AND r.recorded_at < statement_timestamp()
      AND r.source = 'authorized_trial' AND r.snapshot->>'source' = 'authorized_trial'
      AND r.snapshot = target.snapshot AND target.instance_id IS NOT DISTINCT FROM sc.instance_id
      AND r.snapshot->'instance_id' = coalesce(to_jsonb(sc.instance_id), 'null'::jsonb)
      AND r.snapshot->>'site_id' = g.site_id
      AND r.snapshot->'binding'->>'line_id' = l.id AND r.snapshot->'binding'->>'group_id' = g.id
      AND r.snapshot->'binding'->>'expected_model' = l.model_key
      AND plan.spec->'selections' @> jsonb_build_array(jsonb_build_object('line_id',l.id,'group_id',g.id))
      AND NOT EXISTS (
          SELECT FROM quality_plan_scopes other
          WHERE other.plan_key = sc.plan_key AND other.version = sc.version
            AND other.instance_id IS NOT NULL AND NOT (other.instance_id = ANY($4::bigint[]))
      )
      AND EXISTS (
          SELECT FROM catalog_current_account_sync sync
          CROSS JOIN LATERAL jsonb_array_elements(sync.items) token
          WHERE sync.resource = 'tokens' AND sync.snapshot_id IS NOT NULL
            AND sync.site_id = ag.site_id AND sync.account_id = ag.account_id
            AND ((token->'linked_group_keys') ? ag.upstream_key OR EXISTS (
                SELECT FROM catalog_current_account_sync catalog
                CROSS JOIN LATERAL jsonb_array_elements(catalog.items) entry
                WHERE catalog.resource = 'catalog' AND catalog.snapshot_id IS NOT NULL
                  AND catalog.site_id = ag.site_id AND catalog.account_id = ag.account_id
                  AND entry->>'key' = ag.upstream_key
                  AND (token->'linked_group_keys') ? (entry->>'code')
            ))
      )
), samples AS (
    SELECT r.site_id, r.group_id, r.line_id, r.recorded_at, sample->>'outcome' AS outcome,
           CASE WHEN sample->>'outcome' = 'passed' AND sample->>'latency_ms' ~ '^[0-9]{1,12}$'
                THEN (sample->>'latency_ms')::bigint END AS latency
    FROM rounds r
    CROSS JOIN LATERAL jsonb_array_elements(
        CASE WHEN jsonb_typeof(r.evidence->'checks') = 'array' THEN r.evidence->'checks' ELSE '[]'::jsonb END
    ) c
    CROSS JOIN LATERAL jsonb_array_elements(
        CASE WHEN jsonb_typeof(c->'samples') = 'array' THEN c->'samples' ELSE '[]'::jsonb END
    ) sample
    WHERE c->>'kind' = 'availability' AND sample->'request_attempted' = 'true'::jsonb
      AND sample->>'outcome' IN ('passed','failed')
), readings AS (
    SELECT DISTINCT ON (group_id) site_id, group_id, line_id, max(recorded_at) AS recorded_at,
           count(*) AS samples, count(*) FILTER (WHERE outcome = 'passed') AS passed,
           percentile_disc(0.95) WITHIN GROUP (ORDER BY latency) FILTER (WHERE latency > 0) AS p95_ms
    FROM samples GROUP BY site_id, group_id, line_id
    ORDER BY group_id, max(recorded_at) DESC, line_id
)
SELECT coalesce(jsonb_agg(to_jsonb(readings)), '[]'::jsonb) FROM readings
