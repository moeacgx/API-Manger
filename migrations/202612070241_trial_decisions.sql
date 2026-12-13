ALTER TABLE intake_trials ADD COLUMN review_version bigint NOT NULL DEFAULT 1;
CREATE FUNCTION intake_trial_revision() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF (to_jsonb(NEW) - ARRAY['next_check','reviewed_at','review_version']) IS DISTINCT FROM
       (to_jsonb(OLD) - ARRAY['next_check','reviewed_at','review_version']) THEN
        NEW.review_version := OLD.review_version + 1;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER intake_trial_revision BEFORE UPDATE ON intake_trials
    FOR EACH ROW EXECUTE FUNCTION intake_trial_revision();

-- Immutable local decision. No binding task or external execution authority.
CREATE TABLE intake_trial_decisions (
    job_id text PRIMARY KEY REFERENCES intake_trials(job_id),
    review_version bigint NOT NULL CHECK(review_version>0),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    decision text NOT NULL CHECK(decision IN ('approve','reject')),
    reason text NOT NULL CHECK(octet_length(reason)<=1000 AND (decision='approve' OR btrim(reason)<>'')),
    decided_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    snapshot jsonb NOT NULL
);
CREATE TRIGGER intake_trial_decisions_immutable BEFORE UPDATE OR DELETE ON intake_trial_decisions
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
