-- 目录拥有创建事务标记；后续更新不改变它，入库可固定创建时可见的完整线路集合。
ALTER TABLE catalog_lines ADD COLUMN intake_created_xid xid8 NOT NULL DEFAULT pg_current_xact_id();
CREATE INDEX catalog_lines_intake_cursor ON catalog_lines(group_id COLLATE "C",id COLLATE "C");
