-- Only count persisted connections bound to a visible account. An unassigned
-- legacy envelope, a grant or a public/imported record alone cannot qualify.
site_access AS (
    SELECT a.site_id, count(*) AS account_count, count(c.version) AS configured_count
    FROM catalog_account_directory a CROSS JOIN viewer v
    LEFT JOIN catalog_site_api_connections c ON c.site_id=a.site_id AND c.account_id=a.id
    WHERE a.actor_id IS NULL OR a.actor_id=v.actor_id
    GROUP BY a.site_id
), directory_sites AS (
    SELECT s.id,s.name,s.entry_url,s.version,s.review_required,s.authorization_state,
           coalesce(a.account_count,0) AS account_count,
           coalesce(a.configured_count,0) AS configured_count,
           coalesce(a.configured_count,0)>0 AS collected
    FROM catalog_sites s LEFT JOIN site_access a ON a.site_id=s.id
)
