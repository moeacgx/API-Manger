-- 仅受信安装方登记；无默认许可，不借用质量披露、来源使用或知识动作授权。
CREATE TABLE ops_knowledge_quality_operation_grants (
    selector uuid NOT NULL REFERENCES ops_knowledge_catalog_targets(selector),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    purpose text NOT NULL CHECK(purpose = 'disclose_quality_operations'),
    enabled boolean NOT NULL DEFAULT false,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY(selector, actor_id, purpose)
);
-- 精确资源及时间窗有界读取；不改历史审计或生产写入语义。
CREATE INDEX quality_audit_exact_operation_window
    ON quality_audit(plan_key, version, operation, resource_id, occurred_at, id);
