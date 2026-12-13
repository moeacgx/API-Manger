ALTER TABLE intake_trials
    ADD COLUMN stage text NOT NULL DEFAULT 'testing' CHECK(stage IN ('testing','observing','pending_review','blocked','failed','stopped')),
    ADD COLUMN stage_reason text NOT NULL DEFAULT 'awaiting_quality',
    ADD COLUMN observation_start timestamptz,
    ADD COLUMN observation_end timestamptz,
    ADD COLUMN evidence_ids jsonb,
    ADD COLUMN reviewed_at timestamptz,
    ADD COLUMN next_check timestamptz NOT NULL DEFAULT clock_timestamp();
UPDATE intake_trials SET stage='stopped',stage_reason='manual_stop',reviewed_at=stopped_at WHERE stopped_at IS NOT NULL;
CREATE INDEX intake_review_due ON intake_trials(next_check,job_id)
    WHERE stopped_at IS NULL AND stage IN ('testing','observing','pending_review');
CREATE INDEX intake_review_page ON intake_trials(actor_id,stage,created_at DESC,job_id DESC);
