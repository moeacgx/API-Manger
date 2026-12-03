-- 受限作品内容与质量回执分离，绑定不可变，正文只允许首次写入和到期擦除。
CREATE TABLE quality_artifact_instances (
    instance_id bigint PRIMARY KEY REFERENCES access_instances(id)
);
CREATE TABLE quality_artifacts (
    job_id text NOT NULL REFERENCES quality_jobs(id),
    round integer NOT NULL CHECK(round BETWEEN 1 AND 20),
    sample_key text NOT NULL CHECK(length(sample_key) BETWEEN 1 AND 128),
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    plan_key text NOT NULL,
    plan_version bigint NOT NULL,
    line_id text NOT NULL REFERENCES catalog_lines(id),
    binding jsonb NOT NULL,
    fence bigint NOT NULL,
    reserved_bytes bigint NOT NULL CHECK(reserved_bytes BETWEEN 1 AND 4194304),
    state text NOT NULL CHECK(state IN ('reserved','stored','expired')),
    reference text CHECK(reference ~ '^qa-[0-9a-f]{64}$'),
    sha256 text CHECK(sha256 ~ '^[0-9a-f]{64}$'),
    media_type text CHECK(media_type IN ('text/html','image/png')),
    content bytea CHECK(octet_length(content) BETWEEN 1 AND 4194304),
    metadata jsonb,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    expires_at timestamptz NOT NULL,
    PRIMARY KEY(job_id,round,sample_key),
    UNIQUE(job_id,reference),
    FOREIGN KEY(plan_key,plan_version) REFERENCES quality_plan_versions(plan_key,version),
    CHECK(expires_at>created_at),
    CHECK(content IS NULL OR octet_length(content)<=reserved_bytes),
    CHECK((state='stored' AND content IS NOT NULL AND reference IS NOT NULL AND sha256 IS NOT NULL AND metadata IS NOT NULL AND media_type IS NOT NULL)
       OR (state IN ('reserved','expired') AND content IS NULL))
);
CREATE INDEX quality_artifact_expiry ON quality_artifacts(expires_at) WHERE state<>'expired';
CREATE INDEX quality_artifact_instance_budget ON quality_artifacts(instance_id,expires_at);
-- 受限作品内容与质量回执分离，绑定不可变，正文只允许首次写入和到期擦除。
CREATE FUNCTION quality_artifact_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF ROW(NEW.job_id,NEW.round,NEW.sample_key,NEW.instance_id,NEW.plan_key,NEW.plan_version,NEW.line_id,NEW.binding,NEW.fence,NEW.reserved_bytes,NEW.created_at,NEW.expires_at)
       IS DISTINCT FROM ROW(OLD.job_id,OLD.round,OLD.sample_key,OLD.instance_id,OLD.plan_key,OLD.plan_version,OLD.line_id,OLD.binding,OLD.fence,OLD.reserved_bytes,OLD.created_at,OLD.expires_at) THEN
        RAISE EXCEPTION 'immutable artifact binding';
    END IF;
    IF OLD.state='reserved' AND NEW.state='stored' AND OLD.expires_at>clock_timestamp() THEN RETURN NEW; END IF;
    IF OLD.state<>'expired' AND NEW.state='expired' AND NEW.content IS NULL AND OLD.expires_at<=clock_timestamp()
       AND ROW(NEW.reference,NEW.sha256,NEW.media_type,NEW.metadata) IS NOT DISTINCT FROM ROW(OLD.reference,OLD.sha256,OLD.media_type,OLD.metadata) THEN RETURN NEW; END IF;
    RAISE EXCEPTION 'immutable artifact content';
END $$;
CREATE TRIGGER quality_artifact_immutable BEFORE UPDATE ON quality_artifacts FOR EACH ROW EXECUTE FUNCTION quality_artifact_guard();
