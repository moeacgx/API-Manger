-- 历史缺少真实提交顺序，只按已有审计时间回填；不以操作号伪造时间先后。
ALTER TABLE discovery_operations ADD COLUMN import_order bigint;
WITH historical AS (
    SELECT source_id, operation_id, row_number() OVER (ORDER BY recorded_at) AS position
    FROM discovery_operations
)
UPDATE discovery_operations AS operations SET import_order = historical.position
FROM historical WHERE operations.source_id = historical.source_id
    AND operations.operation_id = historical.operation_id;

CREATE SEQUENCE discovery_import_order_seq OWNED BY discovery_operations.import_order;
SELECT setval('discovery_import_order_seq', coalesce(max(import_order), 0) + 1, false)
FROM discovery_operations;
ALTER TABLE discovery_operations
    ALTER COLUMN import_order SET DEFAULT nextval('discovery_import_order_seq'),
    ALTER COLUMN import_order SET NOT NULL,
    ALTER COLUMN recorded_at SET DEFAULT clock_timestamp();
CREATE UNIQUE INDEX discovery_operations_order_unique ON discovery_operations(import_order);
CREATE INDEX discovery_operations_source_order ON discovery_operations(source_id, import_order DESC);
CREATE INDEX discovery_operations_success_order ON discovery_operations(source_id, import_order DESC)
    WHERE status = 'success';
