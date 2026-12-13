-- A site is a public identity; an account is an explicitly created or archived channel.
CREATE TABLE catalog_upstream_accounts (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    site_id text REFERENCES catalog_sites(id),
    display_name text NOT NULL CHECK (length(display_name) BETWEEN 1 AND 200),
    version bigint NOT NULL DEFAULT 1 CHECK (version BETWEEN 1 AND 9007199254740991),
    apw_batch text REFERENCES catalog_apw_batches(batch),
    channel_id text,
    source_instance text,
    actor_id bigint REFERENCES access_users(id),
    instance_id bigint REFERENCES access_instances(id),
    CHECK ((apw_batch IS NULL) = (channel_id IS NULL)),
    CHECK ((source_instance IS NULL) = (channel_id IS NULL)),
    UNIQUE (apw_batch,channel_id),
    CHECK (apw_batch IS NOT NULL OR site_id IS NOT NULL),
    UNIQUE (site_id,id)
);

ALTER TABLE catalog_upstream_accounts
    ADD CONSTRAINT catalog_account_source_identity CHECK ((apw_batch IS NULL) = (source_instance IS NULL));
UPDATE catalog_upstream_accounts a SET source_instance=b.source_instance,actor_id=b.actor_id,instance_id=b.instance_id
FROM catalog_apw_batches b WHERE b.batch=a.apw_batch AND a.channel_id IS NOT NULL;
CREATE UNIQUE INDEX catalog_account_source_channel ON catalog_upstream_accounts(source_instance,channel_id)
    WHERE source_instance IS NOT NULL;

-- Only a receipt with an exact site target may supply a channel. Never copy a site connection.
CREATE FUNCTION catalog_register_apw_accounts(only_batch text) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO catalog_upstream_accounts(id,site_id,display_name,apw_batch,channel_id,source_instance,actor_id,instance_id)
    SELECT 'apw_'||encode(sha256(convert_to(jsonb_build_array(b.source_instance,f.data->>'id')::text,'UTF8')),'hex'),
      s.id,left(f.data->>'name',200),f.batch,f.data->>'id',b.source_instance,b.actor_id,b.instance_id
    FROM catalog_apw_facts f JOIN catalog_apw_receipts r USING(batch,kind,ordinal)
    JOIN catalog_apw_batches b ON b.batch=f.batch
    LEFT JOIN catalog_sites s ON s.id=r.target_id
    WHERE f.kind='channels' AND (only_batch IS NULL OR f.batch=only_batch)
      AND NOT EXISTS(SELECT FROM catalog_apw_rollbacks rb WHERE rb.batch=f.batch)
      AND (r.target_id IS NULL OR s.id IS NOT NULL)
    ORDER BY b.exported_at,b.batch
    ON CONFLICT(source_instance,channel_id) WHERE source_instance IS NOT NULL DO UPDATE
      SET site_id=COALESCE(catalog_upstream_accounts.site_id,EXCLUDED.site_id)
      WHERE catalog_upstream_accounts.site_id IS NULL OR EXCLUDED.site_id IS NULL
        OR catalog_upstream_accounts.site_id=EXCLUDED.site_id
    ;
    INSERT INTO catalog_account_groups(site_id,account_id,group_id,upstream_key)
    SELECT a.site_id,a.id,gr.target_id,
      g.data->>'id'
    FROM catalog_apw_facts g
    JOIN catalog_apw_receipts gr ON gr.batch=g.batch AND gr.kind=g.kind AND gr.ordinal=g.ordinal
    JOIN catalog_apw_facts c ON c.batch=g.batch AND c.kind='channels' AND c.data->>'id'=g.data->>'channel_id'
    JOIN catalog_apw_batches b ON b.batch=g.batch
    JOIN catalog_upstream_accounts a ON a.source_instance=b.source_instance AND a.channel_id=g.data->>'channel_id'
    WHERE g.kind='group_rates' AND a.site_id IS NOT NULL AND (only_batch IS NULL OR g.batch=only_batch)
      AND gr.target_id IS NOT NULL
    ON CONFLICT(account_id,upstream_key) DO NOTHING;
END;
$$;
CREATE VIEW catalog_account_directory AS
    SELECT a.*
    FROM catalog_upstream_accounts a
    WHERE (a.apw_batch IS NULL AND a.actor_id IS NULL)
       OR (a.actor_id IS NOT NULL AND EXISTS(
           SELECT FROM access_personal_scope p WHERE p.actor_id=a.actor_id AND p.instance_id=a.instance_id
       ) AND (a.apw_batch IS NULL OR NOT EXISTS(
           SELECT FROM catalog_apw_rollbacks rb WHERE rb.batch=a.apw_batch
       )));

-- Keep the release's group/line after-images and stable parent keys intact.
ALTER TABLE catalog_groups ADD CONSTRAINT catalog_group_site_pair UNIQUE(site_id,id);
CREATE TABLE catalog_account_groups (
    site_id text NOT NULL,
    account_id text NOT NULL,
    group_id text PRIMARY KEY,
    upstream_key text NOT NULL CHECK (octet_length(upstream_key) BETWEEN 1 AND 200),
    FOREIGN KEY(site_id,account_id) REFERENCES catalog_upstream_accounts(site_id,id),
    FOREIGN KEY(site_id,group_id) REFERENCES catalog_groups(site_id,id),
    UNIQUE(account_id,upstream_key)
);
SELECT catalog_register_apw_accounts(NULL);
CREATE INDEX catalog_apw_group_target ON catalog_apw_receipts(target_id) WHERE kind='group_rates';
CREATE INDEX catalog_apw_fact_by_id ON catalog_apw_facts(batch,kind,(data->>'id'));

-- NULL is the original station-only slot. The old ciphertext and its associated data stay intact.
ALTER TABLE catalog_site_api_connections
    DROP CONSTRAINT catalog_site_api_connections_pkey,
    ADD COLUMN account_id text,
    ADD COLUMN envelope_scope text NOT NULL DEFAULT 'legacy_site' CHECK (envelope_scope IN ('legacy_site','account')),
    ADD FOREIGN KEY(site_id,account_id) REFERENCES catalog_upstream_accounts(site_id,id),
    ADD UNIQUE NULLS NOT DISTINCT(site_id,account_id);
ALTER TABLE catalog_site_api_grants
    DROP CONSTRAINT catalog_site_api_grants_pkey,
    ADD COLUMN account_id text,
    ADD FOREIGN KEY(site_id,account_id) REFERENCES catalog_upstream_accounts(site_id,id),
    ADD UNIQUE NULLS NOT DISTINCT(site_id,account_id,api_base_url,method);
ALTER TABLE catalog_site_api_audit
    ADD COLUMN account_id text,
    ADD FOREIGN KEY(site_id,account_id) REFERENCES catalog_upstream_accounts(site_id,id);

-- Install rows produced by the pre-account API through the test/save protocol. Keep them
-- explicitly pending; never duplicate a sealed envelope or infer its account from a name.
CREATE TABLE catalog_legacy_connection_review (
    site_id text PRIMARY KEY REFERENCES catalog_sites(id),
    connection_version bigint NOT NULL,
    grant_count bigint NOT NULL DEFAULT 0,
    state text NOT NULL DEFAULT 'needs_review' CHECK (state='needs_review'),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    resolved_at timestamptz
);
INSERT INTO catalog_legacy_connection_review(site_id,connection_version,grant_count)
SELECT c.site_id,c.version,(SELECT count(*) FROM catalog_site_api_grants g WHERE g.site_id=c.site_id AND g.account_id IS NULL)
FROM catalog_site_api_connections c WHERE c.account_id IS NULL
ON CONFLICT(site_id) DO NOTHING;

INSERT INTO catalog_legacy_connection_review(site_id,connection_version,grant_count)
SELECT s.site_id,0,count(*) FROM catalog_site_api_grants s
WHERE s.account_id IS NULL AND NOT EXISTS(SELECT FROM catalog_legacy_connection_review r WHERE r.site_id=s.site_id)
GROUP BY s.site_id;

CREATE FUNCTION catalog_preserve_legacy_connection() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.site_id IS DISTINCT FROM OLD.site_id OR NEW.account_id IS DISTINCT FROM OLD.account_id
       OR NEW.envelope_scope IS DISTINCT FROM OLD.envelope_scope
       OR NEW.version IS DISTINCT FROM OLD.version OR NEW.api_base_url IS DISTINCT FROM OLD.api_base_url
       OR NEW.method IS DISTINCT FROM OLD.method OR NEW.verified_at IS DISTINCT FROM OLD.verified_at
       OR NEW.sealed IS DISTINCT FROM OLD.sealed THEN
        IF OLD.account_id IS NULL AND NEW.account_id IS NOT NULL
           AND NEW.envelope_scope='legacy_site' AND NEW.version=OLD.version AND NEW.api_base_url=OLD.api_base_url
           AND NEW.method=OLD.method AND NEW.verified_at=OLD.verified_at AND NEW.sealed=OLD.sealed
            AND EXISTS(SELECT FROM catalog_legacy_connection_review r WHERE r.site_id=OLD.site_id
                       AND r.connection_version=OLD.version AND r.resolved_at IS NOT NULL
                       AND (SELECT count(*) FROM catalog_site_api_grants current
                            WHERE current.site_id=OLD.site_id AND current.account_id IS NULL)=r.grant_count)
           AND EXISTS(SELECT FROM catalog_upstream_accounts a WHERE a.id=NEW.account_id AND a.site_id=OLD.site_id) THEN
            RETURN NEW;
        END IF;
        RAISE EXCEPTION 'legacy site connection requires explicit account review' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER catalog_legacy_connection_guard BEFORE UPDATE ON catalog_site_api_connections
    FOR EACH ROW WHEN (OLD.account_id IS NULL)
    EXECUTE FUNCTION catalog_preserve_legacy_connection();

CREATE FUNCTION catalog_legacy_grant_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.account_id IS NULL AND (
        NEW.site_id IS DISTINCT FROM OLD.site_id OR NEW.api_base_url IS DISTINCT FROM OLD.api_base_url
        OR NEW.platform IS DISTINCT FROM OLD.platform OR NEW.method IS DISTINCT FROM OLD.method
        OR NEW.expected_user_id IS DISTINCT FROM OLD.expected_user_id
        OR NEW.proof_token_id IS DISTINCT FROM OLD.proof_token_id
        OR NEW.permission_reference IS DISTINCT FROM OLD.permission_reference
        OR NEW.expires_at IS DISTINCT FROM OLD.expires_at OR NEW.enabled IS DISTINCT FROM OLD.enabled
    ) THEN
        IF NEW.account_id IS NOT NULL AND ROW(NEW.site_id,NEW.api_base_url,NEW.platform,NEW.method,
           NEW.expected_user_id,NEW.proof_token_id,NEW.permission_reference,NEW.expires_at,NEW.enabled)
          IS NOT DISTINCT FROM ROW(OLD.site_id,OLD.api_base_url,OLD.platform,OLD.method,
           OLD.expected_user_id,OLD.proof_token_id,OLD.permission_reference,OLD.expires_at,OLD.enabled)
            AND EXISTS(SELECT FROM catalog_legacy_connection_review r WHERE r.site_id=OLD.site_id
                       AND r.grant_count>0 AND r.resolved_at IS NOT NULL
                       AND (SELECT count(*) FROM catalog_site_api_grants current
                            WHERE current.site_id=OLD.site_id AND current.account_id IS NULL)=r.grant_count)
           AND EXISTS(SELECT FROM catalog_upstream_accounts a WHERE a.id=NEW.account_id AND a.site_id=OLD.site_id) THEN
            RETURN NEW;
        END IF;
        RAISE EXCEPTION 'legacy site grant requires explicit account review' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER catalog_legacy_grant_guard BEFORE UPDATE ON catalog_site_api_grants
    FOR EACH ROW WHEN (OLD.account_id IS NULL)
    EXECUTE FUNCTION catalog_legacy_grant_guard();
