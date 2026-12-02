# M1 入库与模拟试测接口

本接口基于 Issue #3 共享契约。所有 `/api/v1/intake/` 路由复用目录的管理员 Bearer 校验（读取也需要鉴权），无令牌返回 401。本阶段没有真实模型调用、自动同步或 NewAPI-Mao 写入；所有证据明确为模拟。目标实例/分组是稳定身份字符串，仅用于分类和冲突检查。

## 规则

`GET /api/v1/intake/rules` 返回 `{ "items": [Rule] }`；`GET /api/v1/intake/rules/{id}` 返回单条。Rule 为以下规则字段加 `id`、`version`、`deleted`。稳定标签键直接引用目录；前端通过目录标签获取名称与分类，显示过滤不作为后端执行参数。

`POST /api/v1/intake/rules` 返回 201，新建必须停用（省略 enabled 默认 false；传 true 返回 422）。规则示例：

```json
{
  "name": "Codex 低价模拟试测",
  "enabled": false,
  "tag_keys": ["codex_plus"],
  "match_mode": "any",
  "allow_suggested_tags": false,
  "max_multiplier": "0.25",
  "plan": {
    "key": "m1_simulation",
    "version": 1,
    "executor": "deterministic_simulation",
    "rounds": 3,
    "checks": ["availability", "text_authenticity"]
  },
  "target": { "instance_id": "demo-instance", "group_id": "low-price" }
}
```

- 匹配方式为 `any` / `all`。最多 32 个不重复的标签键，停用或无法解析的键不会匹配。默认只使用已确认且启用标签；显式 `allow_suggested_tags=true` 才使用每标签最新一条 `match` 且有非空证据的建议，旧建议不能覆盖新否定。建议从不授权同步。
- 倍率为精确十进制字符串，必须大于零、最多 12 位小数。与目录资格接口共用收录、授权、上架、报价时效及上限判断。
- 方案 `key/version` 不可变；同版本修改内容返回 409，须增加方案版本。轮数为 1–20；测项为 `availability`、`text_authenticity`、`image`，不得重复。绘画测项本期明确不适用。
- `PUT /api/v1/intake/rules/{id}` 接受 `{ "expected_version": 1, "rule": {完整规则字段} }`，返回新 Rule，每次修改只递增该规则版本。启停同样走 PUT；停用不会改写已完成任务或下游线路。
- `DELETE /api/v1/intake/rules/{id}?expected_version=2` 返回 204，只新增删除版本并隐藏列表项，历史和任务保留。错误版本返回 409，不覆盖当前规则。
- 同一模型命中多个已启用规则且目标不同，记录 `target_conflict` 及冲突规则 ID，并阻止规则入队。保守地将不同实例/分组都视为目标差异；同目标无冲突。冲突判断不受前端分类、筛选或折叠影响。

## 预览与入队

`POST /api/v1/intake/rules/{id}/preview` 无请求体，无任何数据库写入，返回：

```json
{
  "rule_id": "稳定 ID",
  "rule_version": 2,
  "matched_groups": 1,
  "eligible_models": 2,
  "blocked_models": 0,
  "simulated": true,
  "items": [{
    "candidate": { "line_id": "线路 ID", "site_id": "站点 ID", "group_id": "分组 ID", "model_key": "simulation/pass" },
    "matched": true,
    "eligible": true,
    "reasons": [],
    "conflicts": [],
    "effective_multiplier": "0.2",
    "suggested_only": false
  }]
}
```

示例中的 candidate 仅展示身份字段；实际还包含站点/分组名称、上架与授权状态、站点/分组/线路版本、报价 ID/输入快照和启用的确认/建议标签。每条模型线路都给出原因；`matched_groups` 为标签命中的去重分组数，`blocked_models` 为全部不可入队模型数（包括标签不匹配）。停用规则仍可看匹配，但每条均带 `rule_disabled`。

`POST /api/v1/intake/rules/{id}/enqueue` 接受 `{ "expected_version": 2 }`。后端重新计算所有模型，不接受客户端预览结论。返回 `{ "items": [{ "job": Job, "created": true }], "excluded": [{ "line_id": "...", "reasons": ["..."], "conflicts": [] }] }`；重复提交返回原任务、`created=false`。同规则版本、线路与完整方案最多一条任务；改规则版本才会生成新任务。

`POST /api/v1/intake/jobs/manual` 接受 `{ "line_ids": ["线路 ID"], "max_multiplier": "0.25", "plan": {完整方案} }`，最多 100 条线路，重复 ID 去重。返回同上。手动模式无规则标签和下游目标，但仍执行相同目录资格校验；缺失线路列入 excluded。幂等身份为线路、方案完整版本及倍率上限；重试已终结任务须使用新方案版本。手动任务永不获得目标同步权限。

## 队列与证据

`GET /api/v1/intake/jobs` 支持 `rule_id`、`site_id`、`status`、`source=rule|manual`、`page`（默认 1）、`limit`（默认 25，最多 100），返回 `{items,total,page,limit}`。未知筛选字段返回 400。`GET /api/v1/intake/jobs/{id}` 返回 Job：

- `id`、`source`、`rule_id`、`rule_version`、`rule_snapshot`、`candidate`（包括报价 ID）、`max_multiplier`、`effective_multiplier`、`plan`、`created_at`。
- `status`：`queued`、`running`、`passed_pending_confirmation`、`failed`、`blocked`、`not_applicable`。
- `completed_rounds`、`reasons`、`conflicts`；`simulated=true`、中文模拟提示 `label`。
- `evidence`：每测项每轮的 `round`、`check`、`status`、`reason`、`simulated=true`、`executor`、`plan_version`、`recorded_at`。单测项通过的 status 为 `passed_pending_confirmation`，不代表整体提前通过；任务整体必须连续完成全部轮数。

确定性模拟只识别 `simulation/pass` 和 `simulation/fail`：同组前者全部适用测项通过；后者第 2 轮（单轮方案则第 1 轮）失败。其他型号为 `simulation_fixture_unmapped`，绘画为 `simulation_image_not_supported`；全无适用测项则任务 `not_applicable`，混合方案保留不适用证据并按适用测项判定。

典型原因：`site_uncollected`、`site_unauthorized`、`group_unlisted`、`line_unlisted`、`quote_unverified`、`quote_stale`、`quote_incomparable`、`multiplier_exceeded`、`tags_not_matched`、`rule_disabled`、`target_conflict`。排队后变化额外记录 `rule_version_changed`、`plan_changed`、`quote_changed`、`site_or_authorization_changed`、`line_changed`、`tags_or_group_changed`、`rule_deleted`。所有通过结果只到待人工确认。

## 事务、恢复与升级

新增迁移 `202612030001_intake.sql` 由安装/升级负责人显式运行；旧迁移不改写。`intake_rules`、不可变的 `intake_rule_versions`/`intake_plans`、`intake_jobs` 由入库模块独占写权；不回写目录或下游。删除为逻辑删除，无自动清理历史。回滚应用前必须考虑新表仍有排队任务；本期不提供降级 SQL。

预览用只读可重复读事务。编辑、入队及每轮提交按固定顺序锁入库规则、目录输入、任务行，目录通过公开应用方法提供投影和短事务 SHARE 锁。这样目录写入不能插入“复核通过”与“本轮结果提交”之间；本期牺牲部分写并发换取清楚的正确性边界，后续扩容需替换为版本化锁协议。语句 5 秒、锁等待 2 秒超时，冲突回滚后由管理员重试。

Worker 使用 `FOR UPDATE SKIP LOCKED` 原子领取，30 秒租约和每次领取的新令牌隔离旧 Worker。逐轮事务内重新核对规则版本、方案、当前报价 ID、收录授权、上架、标签及所有规则目标冲突；每轮提交与续租原子完成。租约过期后继续已保存轮次，不重写旧证据。关闭信号中断等待，尽力在 2 秒内释放持有任务；响应丢失或进程崩溃依靠租约恢复。可用性故障每秒退避，不打印数据库错误或凭据。

数据库集成测试仅在 CI 一次性 PostgreSQL 18 运行。日常本机执行纯领域、模拟执行器、HTTP 解析鉴权及 Worker 生命周期测试，不启动 Docker/WSL，不读取秘密或连接共享数据库。
