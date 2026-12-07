-- 历史审计保留原义；新命令记录稳定资源引用、提交版本和固定结果，不存正文。
ALTER TABLE access_business_audit ADD COLUMN resource_ref text CHECK(length(resource_ref) BETWEEN 1 AND 200);
ALTER TABLE access_business_audit ADD COLUMN resource_version bigint CHECK(resource_version>0);
ALTER TABLE access_business_audit ADD COLUMN result_code text CHECK(result_code IN ('committed','observed','replayed'));
ALTER TABLE access_business_audit ADD CONSTRAINT audit_resource_complete CHECK (
    (resource_ref IS NULL AND resource_version IS NULL AND result_code IS NULL)
    OR (resource_ref IS NOT NULL AND resource_version IS NOT NULL AND result_code IS NOT NULL));
