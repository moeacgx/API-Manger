-- 精确四段范围内的正版本条目按字节序分页；不索引来源或历史材料。
CREATE INDEX ops_knowledge_entry_scope_index
    ON ops_knowledge_entries(instance_id, channel_id, group_id, model_id, id COLLATE "C")
    WHERE head > 0;
