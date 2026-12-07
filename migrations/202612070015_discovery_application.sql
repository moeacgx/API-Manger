-- 公开来源刷新只记录操作键、授权版本及脱敏状态，不保留请求或响应原文。
CREATE TABLE discovery_fetch_operations (
    source_id text NOT NULL CHECK(length(source_id) BETWEEN 1 AND 64),
    operation_id text NOT NULL CHECK(operation_id ~ '^[a-z][a-z0-9_]{0,63}$'),
    config_version text NOT NULL CHECK(config_version ~ '^[0-9a-f]{64}$'),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    version bigint NOT NULL DEFAULT 1 CHECK(version>0),
    state text NOT NULL CHECK(state IN ('reserved','unknown','succeeded','failed','disabled','missing_permission','rate_limited','blocked_unknown')),
    failure_code text CHECK(failure_code IS NULL OR failure_code IN ('configuration','disabled','missing_permission','not_configured','busy','destination','timeout','network','redirect','forbidden','rate_limited','http','content_type','too_large','invalid_data','invalid_image','unknown')),
    started_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    finished_at timestamptz,
    PRIMARY KEY(source_id,operation_id),
    CHECK ((state IN ('reserved','unknown') AND finished_at IS NULL) OR (state NOT IN ('reserved','unknown') AND finished_at IS NOT NULL))
);
CREATE INDEX discovery_fetch_operations_source_latest ON discovery_fetch_operations(source_id,started_at DESC);
CREATE TABLE discovery_source_authorizations (
    source_id text PRIMARY KEY CHECK(length(source_id) BETWEEN 1 AND 64),
    config_version text NOT NULL CHECK(config_version ~ '^[0-9a-f]{64}$'),
    enabled boolean NOT NULL,
    permission_valid boolean NOT NULL,
    icon_valid boolean NOT NULL DEFAULT false,
    activated_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

-- 来源历史按串行写入顺序分页；操作导入锁保证 order 最大值是已提交前缀。
CREATE SEQUENCE catalog_snapshot_order_seq;
ALTER TABLE catalog_snapshots ADD COLUMN snapshot_order bigint;
WITH ordered AS (
    SELECT id,row_number() OVER(ORDER BY captured_at,id) AS position
    FROM catalog_snapshots
)
UPDATE catalog_snapshots s SET snapshot_order=ordered.position
FROM ordered WHERE ordered.id=s.id;
SELECT setval('catalog_snapshot_order_seq',coalesce(max(snapshot_order),0)+1,false)
FROM catalog_snapshots;
ALTER TABLE catalog_snapshots ALTER COLUMN snapshot_order SET DEFAULT nextval('catalog_snapshot_order_seq');
ALTER TABLE catalog_snapshots ALTER COLUMN snapshot_order SET NOT NULL;
ALTER SEQUENCE catalog_snapshot_order_seq OWNED BY catalog_snapshots.snapshot_order;
CREATE UNIQUE INDEX catalog_snapshots_snapshot_order ON catalog_snapshots(snapshot_order);
CREATE INDEX catalog_snapshots_site_order ON catalog_snapshots(snapshot_order DESC,id DESC);

-- PNG 仅存安全重编码结果；site link 绑定来源配置版本以便撤权后失效。
CREATE TABLE discovery_icon_cache (
    sha256 text PRIMARY KEY CHECK(sha256 ~ '^[0-9a-f]{64}$'),
    content_type text NOT NULL DEFAULT 'image/png' CHECK(content_type='image/png'),
    bytes bytea NOT NULL CHECK(octet_length(bytes) BETWEEN 8 AND 262144 AND substring(bytes from 1 for 8)=decode('89504e470d0a1a0a','hex')),
    width integer NOT NULL CHECK(width BETWEEN 1 AND 512),
    height integer NOT NULL CHECK(height BETWEEN 1 AND 512),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE catalog_site_icons (
    site_id text PRIMARY KEY REFERENCES catalog_sites(id) ON DELETE CASCADE,
    source_id text NOT NULL,
    stable_id text NOT NULL,
    config_version text NOT NULL CHECK(config_version ~ '^[0-9a-f]{64}$'),
    sha256 text NOT NULL REFERENCES discovery_icon_cache(sha256),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX catalog_site_icons_source ON catalog_site_icons(source_id,stable_id);

ALTER TABLE access_business_audit DROP CONSTRAINT access_business_audit_operation_check;
ALTER TABLE access_business_audit ADD CONSTRAINT access_business_audit_operation_check
    CHECK(operation IN ('catalog_write','discovery_import','discovery_fetch','discovery_icon','rule_create','rule_update','rule_delete','rule_preview','rule_enqueue','manual_test'));
