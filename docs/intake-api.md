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

`POST /api/v1/intake/rules/{id}/preview?page=1&limit=25` 无请求体，无任何数据库写入。page 默认 1，limit 默认 25、最大 100（超出返回 422），未知 query 返回 400。按分组 ID、线路 ID 的 C 排序稳定分页；返回：

```json
{
  "rule_id": "稳定 ID",
  "rule_version": 2,
  "total": 2,
  "page": 1,
  "limit": 25,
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

每次预览在同一个只读可重复读快照里按键集分段读取最多100条，只保留当前页和计数器；全局 `total/matched_groups/eligible_models/blocked_models` 覆盖完整目录，不是当前页或前100条。总耗时上限15秒；超时返回503，不返回部分统计或伪装完成。不同请求是新快照，目录变化时统计可变化，刷新时应回到第一页。

### 规则执行

`POST /api/v1/intake/rules/{id}/enqueue` 接受 `{ "expected_version": 2, "request_key": "本次操作的唯一键" }`，返回 **202** `{ "execution": Execution, "replayed": false }`。request_key 可省略，此时每次请求创建新执行；带键时最多128字节、不得为空，同键同规则/版本重试返回原执行、`replayed=true`，同键不同规则或版本返回409。响应丢失重试应复用键；管理员要求重新复核时必须使用新键，重放的 completed 回执仅代表历史结果。

Execution 字段如下，HTTP 不返回全量任务或排除列表：

```json
{
  "id": "执行 ID",
  "rule_id": "稳定规则 ID",
  "rule_version": 2,
  "status": "queued",
  "total": 200,
  "processed": 0,
  "created": 0,
  "reused": 0,
  "excluded": 0,
  "reasons": [],
  "attempts": 0,
  "created_at": "2026-12-03T00:00:00Z",
  "updated_at": "2026-12-03T00:00:00Z"
}
```

- `GET /api/v1/intake/executions/{id}` 返回 Execution。状态为 `queued`、`running`、`completed`、`blocked`；`created+reused+excluded=processed`，只有完整处理创建时的目录范围才为 completed，completed 不代表全部模型通过。paused 规则或跨批改版使执行 blocked，记录 `rule_disabled` / `rule_version_changed` / `rule_deleted`，保留已提交结果和未完成进度。规则调整后用新键发起执行。
- `GET /api/v1/intake/executions/{id}/items?page=1&limit=25` 返回 `{items,total,page,limit}`，上限100，total 为当前已经处理的线路数，按提交序号稳定分页。Item 为 `{line_id,outcome,job_id,created,reasons,conflicts}`；outcome 是 `created`、`reused` 或 `excluded`，excluded 的 job_id 为 null。reused 仅说明沿用任务身份，实际试测状态仍查 Job。
- Worker 自动处理执行，单步最多25条，每条独立短事务提交任务、逐线路结论、游标、计数和续租。每条都复核当前规则版本、目录资格和所有目标冲突，不沿用预览结论；客户端不需要不停调用 enqueue 续跑。租约与游标允许关闭/崩溃后自动恢复，不重做已提交线路。
- 执行范围固定为创建执行时已经提交的全部目录线路：目录保存不可变创建事务 ID，执行记录 PostgreSQL 可见性快照。之后新建线路明确留给下一次执行，不因随机 UUID 落在已扫描区间而漏算或使执行无限增长；原范围的报价、授权、标签、上架状态仍按处理时当前值复核。若范围内线路异常消失导致计数不符，则 blocked / `catalog_scope_changed`，不会截断后宣称完成。
- 同规则版本、线路、完整方案仍最多一个 Job。新执行即使遇到旧 passed/failed/blocked 任务，也先比较旧快照与当前事实；报价 ID、授权版本等变化会在本次执行记录 excluded 和具体原因，不把旧达标状态冒充新结果，也不改写历史 Job。需要新试测时增加规则或方案版本。

### 手动试测

`POST /api/v1/intake/jobs/manual` 接受 `{ "line_ids": ["线路 ID"], "max_multiplier": "0.25", "plan": {完整方案} }`，最多100条，重复 ID 去重。保留原同步响应 `{ "items": [{"job": Job,"created": true}], "excluded": [{"line_id":"...","reasons":["..."],"conflicts":[]}] }`，每条线路独立短事务；中途依赖失败可用同请求安全重试，之前成功提交的任务会幂等重用。手动模式无规则标签和下游目标，但仍执行同一目录资格校验；缺失线路列入 excluded，重用旧任务前同样核对快照。幂等身份为线路、方案完整版本及倍率上限；重新测试终结任务须使用新方案版本。手动任务不获得目标同步权限。

## 队列与证据

`GET /api/v1/intake/jobs` 支持 `rule_id`、`site_id`、`status`、`source=rule|manual`、`page`（默认 1）、`limit`（默认 25，最多 100），返回 `{items,total,page,limit}`。未知筛选字段返回 400。`GET /api/v1/intake/jobs/{id}` 返回 Job：

- `id`、`source`、`rule_id`、`rule_version`、`rule_snapshot`、`candidate`（包括报价 ID）、`max_multiplier`、`effective_multiplier`、`plan`、`created_at`。
- `status`：`queued`、`running`、`passed_pending_confirmation`、`failed`、`blocked`、`not_applicable`。
- `completed_rounds`、`reasons`、`conflicts`；`simulated=true`、中文模拟提示 `label`。
- `evidence`：每测项每轮的 `round`、`check`、`status`、`reason`、`simulated=true`、`executor`、`plan_version`、`recorded_at`。单测项通过的 status 为 `passed_pending_confirmation`，不代表整体提前通过；任务整体必须连续完成全部轮数。

确定性模拟只识别 `simulation/pass` 和 `simulation/fail`：同组前者全部适用测项通过；后者第 2 轮（单轮方案则第 1 轮）失败。其他型号为 `simulation_fixture_unmapped`，绘画为 `simulation_image_not_supported`；全无适用测项则任务 `not_applicable`，混合方案保留不适用证据并按适用测项判定。

典型原因：`site_uncollected`、`site_unauthorized`、`group_unlisted`、`line_unlisted`、`quote_unverified`、`quote_stale`、`quote_incomparable`、`multiplier_exceeded`、`tags_not_matched`、`rule_disabled`、`target_conflict`。排队后变化额外记录 `rule_version_changed`、`plan_changed`、`quote_changed`、`site_or_authorization_changed`、`line_changed`、`tags_or_group_changed`、`rule_deleted`。所有通过结果只到待人工确认。

## 事务、恢复与升级

迁移唯一顺序：`202612030001_catalog_quote_sort_key.sql`（PR #7）、`202612030002_catalog_intake_scope.sql`（目录拥有线路创建事务标记与扫描索引）、`202612030003_intake.sql`（入库拥有规则、方案、Job、执行与逐线路结论）。原入库 202612030001 尚未部署，仅用于可销毁 CI 夹具，本次重排；不能在曾应用旧实验迁移的数据库直接复用校验历史，CI 库重新创建。目录正式旧迁移不改写；从空库、仅目录旧版升级并重复运行均有隔离测试。目录新增创建事务列需要迁移窗口，安装负责人显式执行，不在服务启动时隐式迁移。

入库不回写目录或下游，目录创建事务列由目录写入维护。规则逻辑删除，历史不自动清理；本期不提供降级 SQL。执行只持久化快照描述，不长期持有 PostgreSQL 会话快照或长事务，不会因离线等待租约而固定 MVCC 清理边界。

规则编辑使用规则集合的排他 advisory 锁；复核使用共享锁，避免新增冲突规则穿透。当前线路只锁其站点、分组、线路和关联标签，不再锁整个目录表；建议写入和人工分类通过目录应用层先锁对应分组，防止标签集合幻读。无关站点授权、无关线路报价可以并行写入。每条线路的锁只保持到本条事务提交；语句5秒、锁等待2秒，Worker整次步进5秒超时，超时仅回滚尚未提交的线路，已提交进度可恢复。

Worker 对执行和模型任务都使用 `FOR UPDATE SKIP LOCKED`、30秒租约与每次领取的新令牌，旧领取者不能提交。执行游标和逐线路结果原子提交；模型任务仍逐轮提交证据与复核，达到条件仅进入 `passed_pending_confirmation`，Job 身份字段和状态枚举不变。关闭中断等待并尽力在2秒内释放持有领取；响应丢失或进程崩溃依靠租约恢复，不打印数据库错误或凭据。

数据库集成测试仅在 CI 一次性 PostgreSQL 18 运行。日常本机执行纯领域、模拟执行器、HTTP 解析鉴权及 Worker 生命周期测试，不启动 Docker/WSL，不读取秘密或连接共享数据库。
