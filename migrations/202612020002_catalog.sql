-- 目录独占这些表的写权。来源历史不可覆盖；人工确认与公开建议分表。
CREATE TABLE catalog_sites (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 200),
    entry_url text NOT NULL,
    collected boolean NOT NULL DEFAULT false,
    review_required boolean NOT NULL DEFAULT false,
    authorization_state text NOT NULL DEFAULT 'unconfigured'
        CHECK (authorization_state IN ('unconfigured', 'authorized', 'expired')),
    version bigint NOT NULL DEFAULT 1
);
CREATE TABLE catalog_identities (
    entry_url text PRIMARY KEY,
    site_id text NOT NULL REFERENCES catalog_sites(id),
    confirmed_by text NOT NULL CHECK (confirmed_by IN ('entry', 'administrator'))
);
CREATE TABLE catalog_sources (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    source text NOT NULL,
    stable_id text NOT NULL,
    site_id text NOT NULL REFERENCES catalog_sites(id),
    UNIQUE(source, stable_id)
);
CREATE TABLE catalog_snapshots (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    source_id text NOT NULL REFERENCES catalog_sources(id),
    revision_key text NOT NULL,
    url text NOT NULL,
    captured_at timestamptz NOT NULL,
    payload jsonb NOT NULL,
    review_required boolean NOT NULL,
    UNIQUE(source_id, revision_key)
);
CREATE TABLE catalog_categories (
    key text PRIMARY KEY CHECK (key ~ '^[a-z][a-z0-9_]{0,63}$'),
    name text NOT NULL,
    active boolean NOT NULL DEFAULT true
);
INSERT INTO catalog_categories(key,name) VALUES
    ('codex','Codex'),('claude','Claude'),('deepseek','DeepSeek'),('other','其他 / 待判断');
CREATE TABLE catalog_tags (
    key text PRIMARY KEY CHECK (key ~ '^[a-z][a-z0-9_]{0,63}$'),
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 200),
    category_key text NOT NULL REFERENCES catalog_categories(key),
    active boolean NOT NULL DEFAULT true,
    description text NOT NULL DEFAULT '',
    match_prompt text NOT NULL DEFAULT '',
    exclude_prompt text NOT NULL DEFAULT ''
);
CREATE TABLE catalog_groups (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    site_id text NOT NULL REFERENCES catalog_sites(id),
    upstream_key text NOT NULL,
    name text NOT NULL,
    description text NOT NULL DEFAULT '',
    listed boolean NOT NULL DEFAULT false,
    category_key text REFERENCES catalog_categories(key),
    version bigint NOT NULL DEFAULT 1,
    UNIQUE(site_id, upstream_key)
);
CREATE TABLE catalog_group_tags (
    group_id text NOT NULL REFERENCES catalog_groups(id),
    tag_key text NOT NULL REFERENCES catalog_tags(key),
    PRIMARY KEY(group_id, tag_key)
);
CREATE TABLE catalog_suggestions (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    group_id text NOT NULL REFERENCES catalog_groups(id),
    tag_key text NOT NULL REFERENCES catalog_tags(key),
    verdict text NOT NULL CHECK (verdict IN ('match','no_match','insufficient')),
    confidence smallint NOT NULL CHECK (confidence BETWEEN 0 AND 100),
    reason text NOT NULL,
    evidence text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE catalog_lines (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    group_id text NOT NULL REFERENCES catalog_groups(id),
    model_key text NOT NULL,
    model_name text NOT NULL,
    listed boolean NOT NULL DEFAULT false,
    version bigint NOT NULL DEFAULT 1,
    UNIQUE(group_id, model_key)
);
-- 目录负责报价的候选历史和人工校验；财务以后只能引用这些不可变版本。
CREATE TABLE catalog_quotes (
    id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    line_id text NOT NULL REFERENCES catalog_lines(id),
    nominal_multiplier numeric(24,12),
    paid_cny numeric(24,12),
    credited_usd numeric(24,12),
    already_effective boolean NOT NULL DEFAULT false,
    currency text,
    billing_unit text,
    checked_at timestamptz,
    valid_until timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (nominal_multiplier IS NULL OR nominal_multiplier > 0),
    CHECK (paid_cny IS NULL OR paid_cny > 0),
    CHECK (credited_usd IS NULL OR credited_usd > 0),
    CHECK (valid_until IS NULL OR checked_at IS NULL OR valid_until > checked_at),
    UNIQUE(id, line_id)
);
ALTER TABLE catalog_lines ADD COLUMN current_quote_id text;
ALTER TABLE catalog_lines ADD CONSTRAINT catalog_line_current_quote
    FOREIGN KEY(current_quote_id,id) REFERENCES catalog_quotes(id,line_id);
CREATE INDEX catalog_groups_site ON catalog_groups(site_id);
CREATE INDEX catalog_lines_group ON catalog_lines(group_id);
CREATE INDEX catalog_snapshots_source ON catalog_snapshots(source_id);
CREATE INDEX catalog_suggestions_group ON catalog_suggestions(group_id,created_at DESC,id DESC);
