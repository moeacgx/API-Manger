-- 排序键由 Rust Decimal 在报价写入/迁移回填时计算，数据库不重算报价口径。
ALTER TABLE catalog_quotes
    ADD COLUMN rank_multiplier numeric,
    ADD COLUMN rank_ready boolean NOT NULL DEFAULT false;

ALTER TABLE catalog_quotes
    ADD CONSTRAINT catalog_quote_rank_positive
        CHECK (rank_multiplier IS NULL OR rank_multiplier > 0);
