-- 管理员图标与发现缓存分离；稳定站点键唯一，固定槽位严格限定全库容量。
CREATE TABLE catalog_manual_icons (
    site_id text PRIMARY KEY REFERENCES catalog_sites(id),
    slot integer NOT NULL UNIQUE CHECK (slot BETWEEN 1 AND 128),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    bytes bytea NOT NULL CHECK (octet_length(bytes) BETWEEN 8 AND 262144 AND substring(bytes FROM 1 FOR 8)=decode('89504e470d0a1a0a','hex')),
    width integer NOT NULL CHECK (width BETWEEN 1 AND 512),
    height integer NOT NULL CHECK (height BETWEEN 1 AND 512)
);
