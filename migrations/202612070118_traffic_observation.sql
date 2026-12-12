-- 只读运营观察独立账本，不提供下游托管身份或保护证据。
CREATE TABLE traffic_observation_fences (
    instance_id text NOT NULL CHECK (octet_length(instance_id) BETWEEN 1 AND 128),
    target_id text NOT NULL CHECK (octet_length(target_id) BETWEEN 1 AND 128),
    revision bigint NOT NULL CHECK (revision > 0),
    generation bigint NOT NULL CHECK (generation > 0),
    scope_hash text NOT NULL CHECK (length(scope_hash) = 64),
    latest_end bigint,
    evicted_through_end bigint,
    PRIMARY KEY (instance_id, target_id)
);

CREATE TABLE traffic_observation_samples (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    instance_id text NOT NULL,
    target_id text NOT NULL,
    scope_hash text NOT NULL CHECK (length(scope_hash) = 64),
    generation bigint NOT NULL CHECK (generation > 0),
    window_start bigint NOT NULL CHECK (window_start > 0),
    window_end bigint NOT NULL CHECK (window_end > window_start),
    received_at bigint NOT NULL CHECK (received_at >= window_end),
    sample_hash text NOT NULL CHECK (length(sample_hash) = 64),
    sample jsonb NOT NULL CHECK (octet_length(sample::text) <= 65536),
    conflicting boolean NOT NULL DEFAULT false,
    late boolean NOT NULL,
    complete boolean NOT NULL DEFAULT false CHECK (complete = false),
    suitability text NOT NULL DEFAULT 'AggregateOnly' CHECK (suitability = 'AggregateOnly'),
    FOREIGN KEY (instance_id, target_id) REFERENCES traffic_observation_fences(instance_id, target_id),
    UNIQUE (instance_id, target_id, scope_hash, window_end, window_start, sample_hash)
);
CREATE INDEX traffic_observation_page ON traffic_observation_samples
    (instance_id, target_id, scope_hash, window_end DESC, window_start DESC, id DESC);
CREATE INDEX traffic_observation_retention ON traffic_observation_samples
    (instance_id, target_id, window_end DESC, window_start DESC, id DESC);
