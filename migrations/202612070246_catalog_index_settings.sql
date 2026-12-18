-- 全站共用一条规则。升级时以空词表开始，版本 0 也参与乐观锁校验。
CREATE TABLE catalog_index_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    version bigint NOT NULL DEFAULT 0 CHECK (version BETWEEN 0 AND 9007199254740991),
    match_field text NOT NULL DEFAULT 'group' CHECK (match_field IN ('group', 'site', 'both')),
    keywords text[] NOT NULL DEFAULT '{}' CHECK (cardinality(keywords) <= 100)
);
INSERT INTO catalog_index_settings DEFAULT VALUES;

-- 按独立名称做字面子串匹配，避免跨字段拼接误命中。按输入顺序返回原词供预览核对。
CREATE FUNCTION catalog_index_hits(field_name text, terms text[], group_title text, site_title text,
                                   account_title text, channel_title text)
RETURNS text[] LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT ARRAY(
        SELECT word FROM unnest(terms) WITH ORDINALITY AS words(word, position_in_list)
        WHERE word <> '' AND (
            (field_name IN ('group', 'both') AND strpos(lower(group_title COLLATE "C"), lower(word COLLATE "C")) > 0)
            OR (field_name IN ('site', 'both') AND (
                strpos(lower(site_title COLLATE "C"), lower(word COLLATE "C")) > 0
                OR strpos(lower(account_title COLLATE "C"), lower(word COLLATE "C")) > 0
                OR strpos(lower(channel_title COLLATE "C"), lower(word COLLATE "C")) > 0
            ))
        ) ORDER BY position_in_list
    )
$$;
