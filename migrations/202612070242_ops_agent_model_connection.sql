-- 安装级唯一连接；令牌仅为 Agent 专用 AEAD 信封，所有修改通过版本 CAS。
CREATE TABLE ops_agent_model_connection (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL CHECK (revision BETWEEN 1 AND 9007199254740991),
    base_url text NOT NULL CHECK (octet_length(base_url) BETWEEN 1 AND 512),
    default_model text NOT NULL CHECK (octet_length(default_model) BETWEEN 1 AND 200),
    key_version integer NOT NULL CHECK (key_version > 0),
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext bytea NOT NULL CHECK (octet_length(ciphertext) BETWEEN 17 AND 4112)
);
ALTER TABLE access_business_audit DROP CONSTRAINT access_business_audit_operation_check;
ALTER TABLE access_business_audit ADD CONSTRAINT access_business_audit_operation_check
CHECK(operation IN ('catalog_write','discovery_import','discovery_fetch','discovery_icon','rule_create','rule_update','rule_delete','rule_preview','rule_enqueue','manual_test','taxonomy_write','favorite_add','favorite_remove','ops_agent_model_connection_saved'));
