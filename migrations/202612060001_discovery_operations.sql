-- 仅保存许可配置摘要、结构化回执和摘要指纹，不保存请求/响应原文。
CREATE TABLE discovery_operations (
    source_id text NOT NULL,
    operation_id text NOT NULL,
    request_hash text NOT NULL,
    status text NOT NULL CHECK (status IN ('success','forbidden','rate_limited','missing_permission','disabled','invalid_data','failed')),
    receipt jsonb NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(source_id, operation_id)
);
CREATE INDEX discovery_operations_latest ON discovery_operations(source_id, recorded_at DESC);
