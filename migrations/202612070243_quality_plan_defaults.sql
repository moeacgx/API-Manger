-- New plan drafts only. Existing plan versions and scheduled jobs are immutable here.
CREATE TABLE quality_plan_defaults (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision BETWEEN 1 AND 9007199254740991),
    rounds integer NOT NULL CHECK (rounds BETWEEN 1 AND 20),
    interval_seconds integer NOT NULL CHECK (interval_seconds BETWEEN 1 AND 86400),
    minimum_observation_seconds integer NOT NULL CHECK (minimum_observation_seconds BETWEEN 0 AND 604800),
    updated_by bigint REFERENCES access_users(id),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
INSERT INTO quality_plan_defaults(rounds,interval_seconds,minimum_observation_seconds) VALUES (3,60,120);
CREATE TABLE quality_plan_defaults_audit (
    revision bigint PRIMARY KEY CHECK (revision > 0),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    rounds integer NOT NULL,
    interval_seconds integer NOT NULL,
    minimum_observation_seconds integer NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
