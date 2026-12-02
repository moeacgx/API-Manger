CREATE TABLE ops_knowledge_grants (
    actor_id bigint NOT NULL REFERENCES access_users(id),
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    channel_id text NOT NULL,
    group_id text NOT NULL,
    model_id text NOT NULL,
    action text NOT NULL CHECK(action IN ('read','edit','confirm','invalidate','rollback')),
    expires_at timestamptz NOT NULL,
    enabled boolean NOT NULL DEFAULT false,
    PRIMARY KEY(actor_id,instance_id,channel_id,group_id,model_id,action)
);
CREATE TABLE ops_knowledge_entries (
    id text PRIMARY KEY CHECK(id ~ '^[a-zA-Z0-9_:-]{1,96}$'),
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    channel_id text NOT NULL CHECK(length(channel_id) BETWEEN 1 AND 96),
    group_id text NOT NULL CHECK(length(group_id) BETWEEN 1 AND 96),
    model_id text NOT NULL CHECK(length(model_id) BETWEEN 1 AND 96),
    head bigint NOT NULL DEFAULT 0 CHECK(head >= 0)
);
CREATE TABLE ops_knowledge_revisions (
    entry_id text NOT NULL REFERENCES ops_knowledge_entries(id),
    version bigint NOT NULL CHECK(version > 0),
    business_version bigint NOT NULL CHECK(business_version > 0),
    evidence_version bigint NOT NULL CHECK(evidence_version > 0),
    revision jsonb NOT NULL CHECK(jsonb_typeof(revision)='object' AND octet_length(revision::text)<=65536),
    qualified_refs jsonb NOT NULL CHECK(jsonb_typeof(qualified_refs)='array' AND jsonb_array_length(qualified_refs)<=32),
    rollback_of bigint,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(entry_id,version),
    FOREIGN KEY(entry_id,rollback_of) REFERENCES ops_knowledge_revisions(entry_id,version),
    CHECK(rollback_of IS NULL OR rollback_of < version)
);
CREATE TABLE ops_knowledge_audit (
    entry_id text NOT NULL,
    version bigint NOT NULL,
    principal_kind text NOT NULL CHECK(principal_kind IN ('human','registered_agent')),
    principal_ref text NOT NULL CHECK(principal_ref ~ '^[a-zA-Z0-9_:-]{1,96}$'),
    operation text NOT NULL CHECK(operation IN ('hypothesis','edit','confirm','check','invalidate','rollback')),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(entry_id,version),
    FOREIGN KEY(entry_id,version) REFERENCES ops_knowledge_revisions(entry_id,version)
);
CREATE FUNCTION ops_knowledge_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN RAISE EXCEPTION 'immutable knowledge history'; END; $$;
CREATE TRIGGER ops_revision_immutable BEFORE UPDATE OR DELETE ON ops_knowledge_revisions FOR EACH ROW EXECUTE FUNCTION ops_knowledge_immutable();
CREATE TRIGGER ops_audit_immutable BEFORE UPDATE OR DELETE ON ops_knowledge_audit FOR EACH ROW EXECUTE FUNCTION ops_knowledge_immutable();
CREATE FUNCTION ops_knowledge_head_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN RAISE EXCEPTION 'immutable knowledge identity'; END IF;
    IF (NEW.id,NEW.instance_id,NEW.channel_id,NEW.group_id,NEW.model_id) IS DISTINCT FROM (OLD.id,OLD.instance_id,OLD.channel_id,OLD.group_id,OLD.model_id) OR NEW.head<>OLD.head+1 THEN
        RAISE EXCEPTION 'invalid knowledge head';
    END IF;
    RETURN NEW;
END; $$;
CREATE TRIGGER ops_entry_guard BEFORE UPDATE OR DELETE ON ops_knowledge_entries FOR EACH ROW EXECUTE FUNCTION ops_knowledge_head_guard();
CREATE FUNCTION ops_knowledge_complete_head() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NOT EXISTS(SELECT 1 FROM ops_knowledge_entries e JOIN ops_knowledge_revisions r ON r.entry_id=e.id AND r.version=e.head JOIN ops_knowledge_audit a USING(entry_id,version) WHERE e.id=NEW.id) THEN
        RAISE EXCEPTION 'incomplete knowledge revision';
    END IF;
    RETURN NULL;
END; $$;
CREATE CONSTRAINT TRIGGER ops_complete_head AFTER INSERT OR UPDATE ON ops_knowledge_entries DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION ops_knowledge_complete_head();
