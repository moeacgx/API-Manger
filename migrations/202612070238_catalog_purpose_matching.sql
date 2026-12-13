-- Deterministic local-purpose terms are additional evidence rules, independent from
-- vendor attribution and upstream platform facts.
CREATE FUNCTION catalog_valid_taxonomy_keywords(value jsonb) RETURNS boolean
LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE
    item jsonb;
    keyword text;
    seen text[] := ARRAY[]::text[];
BEGIN
    IF jsonb_typeof(value) <> 'array' OR jsonb_array_length(value) > 20 THEN
        RETURN false;
    END IF;
    FOR item IN SELECT jsonb_array_elements(value) LOOP
        IF jsonb_typeof(item) <> 'string' THEN RETURN false; END IF;
        keyword := item #>> '{}';
        IF length(btrim(keyword)) NOT BETWEEN 1 AND 200 OR keyword <> btrim(keyword)
           OR keyword ~ '[[:cntrl:]]' OR lower(keyword) = ANY(seen) THEN
            RETURN false;
        END IF;
        seen := array_append(seen,lower(keyword));
    END LOOP;
    RETURN true;
END;
$$;

ALTER TABLE catalog_categories
    ADD COLUMN include_keywords jsonb NOT NULL DEFAULT '[]'::jsonb
        CHECK (catalog_valid_taxonomy_keywords(include_keywords)),
    ADD COLUMN exclude_keywords jsonb NOT NULL DEFAULT '[]'::jsonb
        CHECK (catalog_valid_taxonomy_keywords(exclude_keywords));
ALTER TABLE catalog_tags
    ADD COLUMN include_keywords jsonb NOT NULL DEFAULT '[]'::jsonb
        CHECK (catalog_valid_taxonomy_keywords(include_keywords)),
    ADD COLUMN exclude_keywords jsonb NOT NULL DEFAULT '[]'::jsonb
        CHECK (catalog_valid_taxonomy_keywords(exclude_keywords));

-- Each deterministic result is immutable and tied to the exact account-group ID and
-- taxonomy/group versions used. It stores evidence, never a confidence score.
CREATE TABLE catalog_group_rule_matches (
    group_id text NOT NULL REFERENCES catalog_groups(id),
    rule_kind text NOT NULL CHECK (rule_kind IN ('category','tag')),
    rule_key text NOT NULL REFERENCES catalog_taxonomy_keys(key),
    group_version bigint NOT NULL CHECK (group_version > 0),
    policy_version bigint NOT NULL CHECK (policy_version > 0),
    rule_version bigint NOT NULL CHECK (rule_version > 0),
    input_digest text NOT NULL CHECK (input_digest ~ '^[0-9a-f]{32}$'),
    verdict text NOT NULL CHECK (verdict IN ('match','no_match','insufficient')),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 1000),
    evidence jsonb NOT NULL CHECK (jsonb_typeof(evidence)='array' AND jsonb_array_length(evidence)<=256),
    actor_id bigint REFERENCES access_users(id),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(group_id,rule_kind,rule_key,group_version,policy_version,rule_version,input_digest)
);
CREATE INDEX catalog_group_rule_matches_current
    ON catalog_group_rule_matches(group_id,group_version,policy_version,recorded_at DESC);

CREATE FUNCTION catalog_purpose_facts(gid text) RETURNS jsonb LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object('site',s.name,'group',COALESCE(original.data->>'name',g.name),
        'alias',COALESCE(original.data->>'code',ag.upstream_key,g.upstream_key))
    FROM catalog_groups g JOIN catalog_sites s ON s.id=g.site_id
    LEFT JOIN catalog_account_groups ag ON ag.group_id=g.id AND ag.site_id=g.site_id
    LEFT JOIN LATERAL (
        SELECT f.data FROM catalog_apw_receipts r JOIN catalog_apw_facts f USING(batch,kind,ordinal)
        JOIN catalog_apw_batches b USING(batch)
        JOIN catalog_account_directory a ON a.id=ag.account_id AND a.source_instance=b.source_instance
          AND a.channel_id=f.data->>'channel_id' AND a.actor_id=b.actor_id AND a.instance_id=b.instance_id
        WHERE r.kind='group_rates' AND r.target_id=g.id AND f.data->>'id'=ag.upstream_key
          AND NOT EXISTS(SELECT FROM catalog_apw_rollbacks rb WHERE rb.batch=r.batch)
        ORDER BY b.exported_at DESC,b.applied_at DESC,b.batch DESC LIMIT 1
    ) original ON true WHERE g.id=gid
$$;

CREATE FUNCTION catalog_taxonomy_input_digest(gid text, sid text)
RETURNS text LANGUAGE sql STABLE AS $$
    SELECT md5(jsonb_build_array(s.version,g.version,g.name,g.description,g.category_key,
      catalog_purpose_facts(gid),catalog_taxonomy_models(gid),
      COALESCE((SELECT jsonb_agg(tag_key ORDER BY tag_key) FROM catalog_group_tags WHERE group_id=gid),'[]'::jsonb),
      g.site_id)::text)
    FROM catalog_groups g JOIN catalog_sites s ON s.id=g.site_id
    WHERE g.id=gid AND s.id=sid
$$;

CREATE VIEW catalog_current_group_rule_matches AS
SELECT m.group_id,m.rule_kind,m.rule_key,m.group_version,m.policy_version,m.rule_version,
       m.verdict,m.reason,m.evidence,m.actor_id,m.recorded_at,
       CASE WHEN m.rule_kind='category' THEN m.rule_key ELSE tag.category_key END AS category_key
FROM catalog_group_rule_matches m
JOIN catalog_groups g ON g.id=m.group_id AND g.version=m.group_version
JOIN catalog_taxonomy_policy policy ON policy.singleton AND policy.version=m.policy_version
LEFT JOIN catalog_categories category
  ON m.rule_kind='category' AND category.key=m.rule_key
LEFT JOIN catalog_tags tag
  ON m.rule_kind='tag' AND tag.key=m.rule_key
LEFT JOIN catalog_categories parent ON parent.key=tag.category_key
WHERE ((m.rule_kind='category' AND category.active AND category.version=m.rule_version)
    OR (m.rule_kind='tag' AND tag.active AND parent.active AND tag.version=m.rule_version))
  AND m.input_digest=catalog_taxonomy_input_digest(m.group_id,(SELECT site_id FROM catalog_groups WHERE id=m.group_id));

-- Existing category_key/group_tags remain the classification values. This sidecar
-- records the latest explicit human decision without conflating it with suggestions.
CREATE TABLE catalog_group_classification_reviews (
    group_id text PRIMARY KEY REFERENCES catalog_groups(id),
    state text NOT NULL CHECK (state IN ('confirmed','needs_review')),
    source text NOT NULL CHECK (source IN ('administrator','legacy')),
    actor_id bigint REFERENCES access_users(id),
    decided_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

CREATE VIEW catalog_group_classification_status AS
SELECT g.id AS group_id,
  CASE
    WHEN review.state IS NOT NULL THEN review.state
    WHEN (g.category_key IS NOT NULL AND g.category_key<>'other')
      OR EXISTS(SELECT FROM catalog_group_tags confirmed WHERE confirmed.group_id=g.id)
      THEN 'confirmed'
    WHEN count(matches.rule_key)=0 THEN 'needs_review'
    WHEN count(*) FILTER (WHERE matches.verdict IN ('match','insufficient'))>0 THEN 'needs_review'
    ELSE 'uncategorized'
  END AS state,
  COALESCE(review.source,
    CASE WHEN (g.category_key IS NOT NULL AND g.category_key<>'other')
           OR EXISTS(SELECT FROM catalog_group_tags confirmed WHERE confirmed.group_id=g.id)
         THEN 'legacy_catalog'
         WHEN count(matches.rule_key)>0 THEN 'deterministic_keywords' END) AS source,
  review.actor_id,review.decided_at,
  COALESCE(jsonb_agg(jsonb_build_object(
    'kind',matches.rule_kind,'key',matches.rule_key,'category_key',matches.category_key,
    'rule_version',matches.rule_version,'verdict',matches.verdict,'reason',matches.reason,
    'evidence',matches.evidence,'recorded_at',matches.recorded_at
  ) ORDER BY matches.rule_kind,matches.rule_key) FILTER (WHERE matches.rule_key IS NOT NULL),'[]'::jsonb) AS matches
FROM catalog_groups g
LEFT JOIN catalog_group_classification_reviews review ON review.group_id=g.id
LEFT JOIN catalog_current_group_rule_matches matches ON matches.group_id=g.id
GROUP BY g.id,g.category_key,review.state,review.source,review.actor_id,review.decided_at;
