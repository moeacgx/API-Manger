-- 授权世代不能被撤销再授权复用；记录摘要不把刷新水位当作封窗。
ALTER TABLE finance_ledger_source_fences ADD COLUMN closure_epoch bigint NOT NULL DEFAULT 1 CHECK(closure_epoch>0);
CREATE FUNCTION finance_closure_fence_epoch() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.closure_epoch := OLD.closure_epoch + 1;
    RETURN NEW;
END;
$$;
CREATE TRIGGER finance_closure_fence_epoch BEFORE UPDATE ON finance_ledger_source_fences
    FOR EACH ROW EXECUTE FUNCTION finance_closure_fence_epoch();
-- 不允许删除后重建世代1，从而恢复旧封窗。
CREATE TRIGGER finance_closure_fence_no_delete BEFORE DELETE ON finance_ledger_source_fences
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
-- 注册新增来源与封窗/当前读取共享目标栅栏，防止缺失来源行的幻读。
CREATE FUNCTION finance_closure_source_registration() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM target_key FROM finance_read_targets WHERE target_key=NEW.target_key FOR UPDATE;
    RETURN NEW;
END;
$$;
CREATE TRIGGER finance_closure_source_registration BEFORE INSERT ON finance_read_sources
    FOR EACH ROW EXECUTE FUNCTION finance_closure_source_registration();
-- 摄取的同内容重放是无变化 UPDATE；除此之外事件只能追加，不可追溯替换。
CREATE FUNCTION finance_closure_event_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='UPDATE' AND NEW IS NOT DISTINCT FROM OLD THEN RETURN NEW; END IF;
    RAISE EXCEPTION 'finance ledger records are append only';
END;
$$;
CREATE TRIGGER finance_closure_event_immutable BEFORE UPDATE OR DELETE ON finance_ledger_events
    FOR EACH ROW EXECUTE FUNCTION finance_closure_event_immutable();
CREATE TABLE finance_window_seals (
    target_key text NOT NULL REFERENCES finance_read_targets(target_key),
    seal_key text NOT NULL CHECK(length(seal_key) BETWEEN 1 AND 160),
    snapshot_digest text NOT NULL CHECK(snapshot_digest ~ '^[0-9a-f]{64}$'),
    verifier_id text NOT NULL CHECK(verifier_id ~ '^[a-z][a-z0-9_]{0,63}$'),
    proof jsonb NOT NULL CHECK(octet_length(proof::text)<=16384),
    expires_at bigint NOT NULL,
    sealed_at bigint NOT NULL DEFAULT floor(extract(epoch FROM clock_timestamp()))::bigint,
    actor_id bigint NOT NULL REFERENCES access_users(id),
    PRIMARY KEY(target_key,seal_key)
);
CREATE INDEX finance_window_seal_current ON finance_window_seals(target_key,snapshot_digest,expires_at DESC);
CREATE TRIGGER finance_window_seal_immutable BEFORE UPDATE OR DELETE ON finance_window_seals
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
