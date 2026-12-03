-- 安装专用许可：无密钥、目录名称或浏览器授权声明。
-- 全局非循环序列保证删除、重发和撤销后旧代次不能复活。
CREATE SEQUENCE access_pat_install_generation AS bigint NO CYCLE;
CREATE TABLE access_pat_installations (
    instance_id bigint NOT NULL,
    target_id bigint NOT NULL,
    generation bigint NOT NULL UNIQUE DEFAULT nextval('access_pat_install_generation'),
    origin text NOT NULL CHECK (length(origin) BETWEEN 10 AND 300),
    protocol text NOT NULL CHECK (protocol = 'newapi-mao-16e54faa-pat-v1'),
    config_revision text NOT NULL CHECK (length(config_revision) BETWEEN 1 AND 128),
    expected_user_id bigint NOT NULL CHECK (expected_user_id > 0),
    proof_token_id bigint NOT NULL CHECK (proof_token_id > 0),
    expires_unix bigint NOT NULL CHECK (expires_unix > 0),
    instance_version bigint NOT NULL,
    target_version bigint NOT NULL,
    enabled boolean NOT NULL,
    PRIMARY KEY (instance_id, target_id),
    FOREIGN KEY (target_id, instance_id) REFERENCES access_credential_targets(id, instance_id)
);
-- 所有写入（含原位更新）均分配新代次，不接受调用者复用旧代次。
CREATE FUNCTION access_pat_install_bump() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.generation := nextval('access_pat_install_generation');
    RETURN NEW;
END
$$;
CREATE TRIGGER access_pat_install_generation
BEFORE INSERT OR UPDATE ON access_pat_installations
FOR EACH ROW EXECUTE FUNCTION access_pat_install_bump();
