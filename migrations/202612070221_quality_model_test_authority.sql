-- 只保存受信安装元数据和域分隔摘要；不保存会话、密钥、URL 或供应商正文。
-- 不关联可删除的任务外键：撤销墓碑必须跨任务清理保留，旧租约不得重新发放。
CREATE TABLE quality_model_test_authorities (
    id bigserial PRIMARY KEY,
    job_id text NOT NULL,
    round integer NOT NULL CHECK (round > 0),
    fence bigint NOT NULL CHECK (fence > 0),
    actor_id bigint NOT NULL CHECK (actor_id > 0),
    instance_id bigint NOT NULL CHECK (instance_id > 0),
    target_id bigint NOT NULL CHECK (target_id > 0),
    credential_id bigint NOT NULL CHECK (credential_id > 0),
    credential_version bigint NOT NULL CHECK (credential_version > 0),
    management_version bigint NOT NULL,
    instance_version bigint NOT NULL,
    target_version bigint NOT NULL,
    plan_key text NOT NULL,
    plan_version bigint NOT NULL CHECK (plan_version > 0),
    line_id text NOT NULL,
    registration_version bigint NOT NULL CHECK (registration_version > 0),
    claim_digest bytea NOT NULL CHECK (octet_length(claim_digest)=32),
    endpoint_digest bytea NOT NULL CHECK (octet_length(endpoint_digest)=32),
    issued_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    expires_at timestamptz NOT NULL,
    allow_periodic boolean NOT NULL,
    revoked_at timestamptz,
    UNIQUE (job_id, round, fence),
    CHECK (expires_at > issued_at AND expires_at <= issued_at + interval '1 hour')
);

-- 安装接口只允许单向撤销；防止误更新/删除重新激活旧句柄。
CREATE FUNCTION quality_model_test_authority_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'quality authority tombstone is immutable';
    END IF;
    IF (to_jsonb(NEW) - 'revoked_at') IS DISTINCT FROM (to_jsonb(OLD) - 'revoked_at')
        OR NEW.revoked_at IS NULL
        OR (OLD.revoked_at IS NOT NULL AND NEW.revoked_at IS DISTINCT FROM OLD.revoked_at) THEN
        RAISE EXCEPTION 'quality authority only permits irreversible revocation';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER quality_model_test_authority_immutable
    BEFORE UPDATE OR DELETE ON quality_model_test_authorities
    FOR EACH ROW EXECUTE FUNCTION quality_model_test_authority_immutable();
