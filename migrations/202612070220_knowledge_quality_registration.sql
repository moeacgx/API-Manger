-- 只由受信安装/登记进程写入；没有用户 grant 或登记 HTTP 接口。
-- 此处是目录试测作用域，不是下游渠道映射。
CREATE TABLE ops_knowledge_catalog_targets (
    selector uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    instance_id bigint NOT NULL REFERENCES access_instances(id),
    access_target text NOT NULL,
    site_id text NOT NULL REFERENCES catalog_sites(id),
    group_id text NOT NULL REFERENCES catalog_groups(id),
    line_id text NOT NULL REFERENCES catalog_lines(id),
    site_version bigint NOT NULL CHECK(site_version>0),
    group_version bigint NOT NULL CHECK(group_version>0),
    line_version bigint NOT NULL CHECK(line_version>0),
    request_model text NOT NULL CHECK(length(request_model) BETWEEN 1 AND 200),
    expected_model text NOT NULL CHECK(length(expected_model) BETWEEN 1 AND 200),
    mapping_version text NOT NULL CHECK(length(mapping_version) BETWEEN 1 AND 200),
    target_version bigint NOT NULL CHECK(target_version>0),
    plan_key text NOT NULL,
    plan_version bigint NOT NULL CHECK(plan_version>0),
    job_id text NOT NULL UNIQUE REFERENCES quality_jobs(id),
    FOREIGN KEY(access_target,instance_id) REFERENCES access_instance_targets(stable_key,instance_id),
    FOREIGN KEY(line_id,target_version) REFERENCES quality_target_versions(line_id,version),
    FOREIGN KEY(plan_key,plan_version) REFERENCES quality_plan_versions(plan_key,version)
);
CREATE TRIGGER ops_catalog_target_immutable BEFORE UPDATE OR DELETE ON ops_knowledge_catalog_targets
    FOR EACH ROW EXECUTE FUNCTION access_reject_scope_change();
CREATE TABLE ops_knowledge_catalog_activation (
    selector uuid PRIMARY KEY REFERENCES ops_knowledge_catalog_targets(selector),
    enabled boolean NOT NULL DEFAULT false,
    expires_at timestamptz NOT NULL
);
-- 知识动作与来源使用/披露独立；Read/confirm 等既有动作许可仍然必需。
CREATE TABLE ops_knowledge_quality_grants (
    selector uuid NOT NULL REFERENCES ops_knowledge_catalog_targets(selector),
    actor_id bigint NOT NULL REFERENCES access_users(id),
    purpose text NOT NULL CHECK(purpose IN ('use','disclose','rollback')),
    enabled boolean NOT NULL DEFAULT false,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY(selector,actor_id,purpose)
);
