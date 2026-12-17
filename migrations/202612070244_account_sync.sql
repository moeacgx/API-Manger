-- 接入测试许可与后台只读许可分别登记。旧许可默认不触发读取。
ALTER TABLE catalog_site_api_grants
    ADD COLUMN read_catalog boolean NOT NULL DEFAULT false,
    ADD COLUMN read_tokens boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT catalog_account_read_protocol CHECK (
        NOT (read_catalog OR read_tokens) OR
        (account_id IS NOT NULL AND platform='new_api' AND method='authorized')
    );

CREATE SEQUENCE catalog_account_sync_revision;

-- 每个资源只保留一份最新成功快照。重新入队和超时接管都要更换执行代次。
CREATE TABLE catalog_account_sync (
    site_id text NOT NULL,
    account_id text NOT NULL,
    resource text NOT NULL CHECK (resource IN ('catalog','tokens')),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    connection_version bigint NOT NULL,
    grant_generation bigint NOT NULL,
    revision bigint NOT NULL DEFAULT nextval('catalog_account_sync_revision'),
    phase text NOT NULL DEFAULT 'queued' CHECK (phase IN ('queued','running','ready','failed')),
    requested_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    attempted_at timestamptz,
    lease_until timestamptz,
    failure text CHECK (failure IN ('timeout','rejected','limited','incomplete','unavailable')),
    success_at timestamptz,
    snapshot_id bigint,
    items jsonb CHECK (
        jsonb_typeof(items)='array' AND octet_length(items::text)<=8388608
    ),
    PRIMARY KEY (site_id,account_id,resource),
    FOREIGN KEY (site_id,account_id) REFERENCES catalog_upstream_accounts(site_id,id),
    CHECK ((phase='running') = (lease_until IS NOT NULL)),
    CHECK ((phase='failed') = (failure IS NOT NULL)),
    CHECK ((items IS NULL) = (success_at IS NULL) AND (items IS NULL) = (snapshot_id IS NULL)),
    CHECK (phase<>'ready' OR items IS NOT NULL)
);
CREATE INDEX catalog_account_sync_pending ON catalog_account_sync(requested_at)
    WHERE phase IN ('queued','running');

-- 读页面、领取任务、每次出站以及写回共同使用当前授权，旧代次不再可见。
CREATE VIEW catalog_account_read_scope AS
    SELECT c.site_id,c.account_id,c.version AS connection_version,c.api_base_url,
           g.generation AS grant_generation,g.expected_user_id,a.actor_id AS owner_id,r.resource
    FROM catalog_site_api_connections c
    JOIN catalog_account_directory a ON a.site_id=c.site_id AND a.id=c.account_id
    JOIN catalog_site_api_grants g ON g.site_id=c.site_id AND g.account_id=c.account_id
        AND g.method=c.method AND g.api_base_url=c.api_base_url
    CROSS JOIN LATERAL (VALUES ('catalog',g.read_catalog),('tokens',g.read_tokens)) r(resource,allowed)
    WHERE r.allowed AND c.envelope_scope='account' AND c.method='authorized' AND g.platform='new_api'
        AND g.enabled AND g.expires_at>clock_timestamp();

CREATE VIEW catalog_current_account_sync AS
    SELECT j.*,s.api_base_url,s.expected_user_id
    FROM catalog_account_sync j
    JOIN catalog_account_read_scope s USING(site_id,account_id,resource,connection_version,grant_generation)
    JOIN access_users u ON u.id=j.actor_id AND u.enabled AND u.role='administrator'
    WHERE s.owner_id IS NULL OR s.owner_id=j.actor_id;
