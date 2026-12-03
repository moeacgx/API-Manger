-- 本地目录状态链不是首发证明；外部发布证明由独立、默认拒绝的服务端验真端口追加。
-- 不回填历史。无目录外键，允许既有隔离迁移回滚删除目录，同时保留审计历史。
CREATE TABLE catalog_publication_events (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    site_id text NOT NULL,
    group_id text NOT NULL,
    sequence bigint NOT NULL CHECK(sequence > 0),
    generation bigint NOT NULL CHECK(generation >= 0),
    predecessor text REFERENCES catalog_publication_events(id),
    group_version bigint NOT NULL,
    before_listed boolean,
    after_listed boolean NOT NULL,
    kind text NOT NULL CHECK(kind IN ('tracking_started','legacy_state','listed','unlisted')),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(group_id,sequence),
    UNIQUE(id,site_id,group_id),
    CHECK ((kind IN ('tracking_started','legacy_state') AND before_listed IS NULL)
        OR (kind IN ('listed','unlisted') AND before_listed IS NOT NULL AND before_listed <> after_listed))
);
CREATE INDEX catalog_publication_group_head ON catalog_publication_events(group_id,sequence DESC);
CREATE TRIGGER catalog_publication_event_immutable BEFORE UPDATE OR DELETE ON catalog_publication_events
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();

CREATE FUNCTION catalog_capture_publication_state() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE prior catalog_publication_events%ROWTYPE;
BEGIN
    IF TG_OP='UPDATE' AND NEW.listed IS NOT DISTINCT FROM OLD.listed THEN RETURN NEW; END IF;
    -- 原目录 INSERT/UPDATE 已持有该分组写锁，同行事件串行；无额外全局锁。
    SELECT * INTO prior FROM catalog_publication_events WHERE group_id=NEW.id ORDER BY sequence DESC LIMIT 1;
    IF TG_OP='INSERT' THEN
        INSERT INTO catalog_publication_events(site_id,group_id,sequence,generation,predecessor,group_version,before_listed,after_listed,kind)
        VALUES(NEW.site_id,NEW.id,COALESCE(prior.sequence,0)+1,COALESCE(prior.generation,0),prior.id,NEW.version,NULL,NEW.listed,
            CASE WHEN prior.id IS NULL AND NOT NEW.listed THEN 'tracking_started' ELSE 'legacy_state' END);
        RETURN NEW;
    END IF;
    IF prior.id IS NULL THEN
        INSERT INTO catalog_publication_events(site_id,group_id,sequence,generation,group_version,before_listed,after_listed,kind)
        VALUES(OLD.site_id,OLD.id,1,0,OLD.version,NULL,OLD.listed,'legacy_state') RETURNING * INTO prior;
    END IF;
    INSERT INTO catalog_publication_events(site_id,group_id,sequence,generation,predecessor,group_version,before_listed,after_listed,kind)
    VALUES(NEW.site_id,NEW.id,prior.sequence+1,prior.generation+CASE WHEN NEW.listed THEN 1 ELSE 0 END,
        prior.id,NEW.version,OLD.listed,NEW.listed,CASE WHEN NEW.listed THEN 'listed' ELSE 'unlisted' END);
    RETURN NEW;
END;
$$;
CREATE TRIGGER catalog_publication_state AFTER INSERT OR UPDATE OF listed ON catalog_groups
    FOR EACH ROW EXECUTE FUNCTION catalog_capture_publication_state();

CREATE TABLE catalog_publication_sources (
    group_id text PRIMARY KEY,
    site_id text NOT NULL,
    source_namespace text NOT NULL CHECK(source_namespace ~ '^[a-z][a-z0-9_]{0,63}$'),
    version bigint NOT NULL CHECK(version>0),
    authorized boolean NOT NULL DEFAULT false,
    authority_digest text NOT NULL CHECK(authority_digest ~ '^[0-9a-f]{64}$'),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE catalog_publication_proofs (
    event_id text PRIMARY KEY,
    site_id text NOT NULL,
    group_id text NOT NULL,
    source_namespace text NOT NULL,
    source_version bigint NOT NULL CHECK(source_version>0),
    operation_digest text NOT NULL CHECK(operation_digest ~ '^[0-9a-f]{64}$'),
    evidence_digest text NOT NULL CHECK(evidence_digest ~ '^[0-9a-f]{64}$'),
    occurred_at timestamptz NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    complete_from_origin boolean NOT NULL,
    classification text NOT NULL CHECK(classification IN ('first_publication','verified_publication','relist')),
    actor_id bigint NOT NULL,
    FOREIGN KEY(event_id,site_id,group_id) REFERENCES catalog_publication_events(id,site_id,group_id),
    UNIQUE(source_namespace,operation_digest)
);
CREATE INDEX catalog_publication_recent ON catalog_publication_proofs(group_id,occurred_at DESC,event_id);
CREATE TRIGGER catalog_publication_proof_immutable BEFORE UPDATE OR DELETE ON catalog_publication_proofs
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();

CREATE TABLE catalog_publication_source_history (
    group_id text NOT NULL,
    site_id text NOT NULL,
    source_namespace text NOT NULL,
    version bigint NOT NULL,
    authorized boolean NOT NULL,
    authority_digest text NOT NULL,
    actor_id bigint NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(group_id,version)
);
CREATE TRIGGER catalog_publication_source_history_immutable BEFORE UPDATE OR DELETE ON catalog_publication_source_history
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
