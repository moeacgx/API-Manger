-- 仅临时合成 schema 使用；不属于产品迁移，不提供注册或映射 HTTP。
-- 下游分组标识与目录分组标识属于不同命名空间，必须明确关联。
CREATE TABLE legacy_migration_fixture_groups (
    instance_id bigint NOT NULL,
    target_key text NOT NULL,
    group_key text NOT NULL,
    catalog_group_id text NOT NULL REFERENCES catalog_groups(id),
    origin text NOT NULL,
    PRIMARY KEY(instance_id,target_key,group_key),
    FOREIGN KEY(target_key,instance_id)
        REFERENCES access_instance_targets(stable_key,instance_id),
    FOREIGN KEY(instance_id,group_key)
        REFERENCES downstream_simulation_targets(instance_id,group_id)
);
INSERT INTO access_grants(actor_id,instance_id,permission)
    SELECT actor_id,instance_id,'read' FROM access_grants WHERE permission='configure';
INSERT INTO access_instance_targets(stable_key,instance_id)
    SELECT 'target_fixture',instance_id FROM legacy_migration_controls;
INSERT INTO downstream_simulation_targets(instance_id,stable_key,group_id,version,enabled,allow_bind)
    SELECT instance_id,'target_fixture','registered_group',1,true,false
    FROM legacy_migration_controls;
INSERT INTO catalog_sites(id,name,entry_url)
    VALUES('review_site','人工目录哨兵','https://review.invalid');
INSERT INTO catalog_groups(id,site_id,upstream_key,name,category_key)
    VALUES('confirmed_group','review_site','exact_group','已确认分组','codex');
INSERT INTO catalog_tags(key,name,category_key) VALUES('migration_codex','Codex','codex');
INSERT INTO catalog_group_tags VALUES('confirmed_group','migration_codex');
INSERT INTO legacy_migration_fixture_groups
    SELECT instance_id,'target_fixture','registered_group','confirmed_group','https://target.invalid'
    FROM legacy_migration_controls;
