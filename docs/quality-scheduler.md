# 正式逐模型质量任务（#17 第二片）

本模块在 `202612070017` 追加持久化计划、预算、排程和证据，独立于 M1 确定性模拟入库。质量执行器取自 #25 `9b689d323eebd3f5e9f4f58d86622512af4990d1`，会话与凭据边界使用 #29 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c`。本片不批准、不写下游、不自动同步。

## 已连接与待配置

已连接：正式 Cookie 同源 API → PostgreSQL 不可变计划 → 独立质量队列 → 逐请求持久预算 → 真实 HTTP 可用性、糖果和缓存测项 → 分页逐轮证据。CI 用合成账号、实例和受信回环上游走完整链路，始终保存 `protocol_fixture`，不能生成实测候选。

正式 Worker 默认装配 `Unconfigured`。生产验证器、受信目标登记流程以及后台目的限定凭据委托尚未开通，因此真实上游能力不对外开放。未登记返回 `target_not_registered`，未配置验证器返回 `not_configured`，不把这些端口算作生产验收。`CommandTargetPort` 仅是服务端即时命令的凭据桥：在端口内部调用 #29 `Credentials::read_for_command`，同时匹配实例、上游内部 ID、凭据 ID/版本和 `ModelTest` 用途；不把 Cookie 写进任务以冒充后台委托。

`lm-detector` 固定提交及离线许可契约见 [质量执行器](model-quality.md)。模型验真、Veridrop、HTML 绘画和生图仍为 `not_configured`；能力不存在时为 `not_applicable`。多候选排名不视作身份。作品端口仅定义受限引用，不提供后台同源 HTML 执行接口。

## 计划与范围

管理员以稳定 `key` 保存方案，新建 `expected_version=0`，之后每次启停、改版使用当前预期版本。每版内容不可修改；修改产生新版本，并立即废止旧排队/领取。计划预算累计在稳定键上，改版不会清零；线路预算同样跨操作键累计。浏览器仅选择目录 `line_id` 与其 `group_id`，不能填写 URL、密钥、来源、实例作用域、执行器或历史结论。

`quality_plan_scopes` 从受信线路登记的内部实例推导并冻结。事务内重新锁定 #29 会话、管理员身份和每个关联实例的 configure/read 授权；无登记线路可以保存，但只能得到阻断回执。登记出现新实例或改变分组时，原计划按 `scope_changed` 拒绝，必须显式改版；不按站点名称或 URL 猜范围。

受信登记的 `TargetSnapshot` 固定线路、稳定组、请求名→标准模型及映射版本、目录/分类版本、授权版本、报价引用、计费上界版本、来源和到期时间。登记表无 URL、密钥和响应正文，并由不可变版本表与当前版本指针组成。登记器必须验证目录和凭据接口的权威事实；本片没有浏览器登记接口，也没有把目录的旧测试授权接口提升为正式授权。

## 同源接口 v1

所有路径均以 `/api/v1/quality` 开头，使用 #29 Cookie；写请求要求配置的精确 Origin。未登录 401，角色/范围不足 403，预期版本冲突 409，输入不合法 422。未知 JSON 字段拒绝，正文上限 64 KiB。

| 方法与路径 | 请求 / 回执 |
| --- | --- |
| `GET /plans?after=key` | 稳定键游标，最多 100 条，各项独立过滤无权范围 |
| `GET /plans/{key}` | 当前不可变版本、spec 和累计保守预留 |
| `PUT /plans/{key}` | `{expected_version,spec}`，启停也创建新版本 |
| `POST /plans/{key}/executions` | `{expected_version,operation_key}`，同键同版本返回原执行；不同版本冲突 |
| `GET /executions/{id}` | `type=formal_quality`，最多 32 条逐线路回执 |
| `GET /jobs/{id}` | 状态、原因、当前轮、栅栏、冻结快照和预留 |
| `POST /jobs/{id}/cancel` | `{expected_fence}`，取消后旧领取失效 |
| `GET /plans/{key}/evidence` | `after` 数字游标、`limit` 1–100、可选 `from/until/source`，时间窗口左闭右开 |
| `GET /jobs/{id}/candidate` | 即时重验的单线路候选证明，或明确不足原因；永远 `automatic_sync=false` |

`spec` 示例（所有测项版本由服务端确定）：

```json
{
  "name": "文本可用性与糖果缓存",
  "enabled": true,
  "selections": [{
    "line_id": "目录线路ID", "group_id": "目录稳定组ID",
    "checks": [
      {"kind":"availability","required":true,"samples":1,"minimum_samples":1},
      {"kind":"candy","required":true,"samples":3,"minimum_samples":3},
      {"kind":"cache_stability","required":true,"samples":3,"minimum_samples":3}
    ]
  }],
  "rounds": 3,
  "interval_seconds": 60,
  "minimum_observation_seconds": 120,
  "sample_observation_ms": 500,
  "periodic_seconds": null,
  "maximum_concurrency": 2,
  "round_requests": 8,
  "round_timeout_seconds": 10,
  "request_timeout_seconds": 3,
  "line_budget": {"requests":30,"tokens":122880,"cost_micros_cny":300000},
  "plan_budget": {"requests":300,"tokens":1228800,"cost_micros_cny":3000000},
  "cache_policy": {"minimum_hits":1,"maximum_latency_ms":2000}
}
```

最多 32 条线路，每线最多 7 类测项，1–20 轮；一轮、一条线路同时最多一个请求/轮任务，计划并发 1–8，进程并发不超过 8。轮请求 1–128、轮超时最多 55 秒、请求超时最多 10 秒；全计划与每线均设请求、令牌和人民币微元上限。周期 60–604800 秒，必须另有受信登记的周期范围许可。计划字段不能自行授予周期调用权限。

## 预算、栅栏与故障

领取在短事务内完成，65 秒租约。HTTP 与等待均在事务外。每个样本在获得并发许可后重取授权与目的限定凭据，然后事务内重验当前计划、角色、实例授权、登记、目录和报价，按 `(job_id,round,sample_key)` 原子预留请求数、令牌上界和费用上界。提交请求意图后才发送；已提交意图是取消/撤权的调用线性化边界，不能承诺撤销已发出去的计费请求。

计费上界必须为正且有受信口径版本；令牌上界至少覆盖固定提示和最大输出。当前不做退款或按不完整 usage 降额，所有提交意图均保守占用上界。真实供应商计费上界和后台凭据委托未验证前，生产 Worker 保持关闭。

未知/超时/断连不自动重发；同计划同线路存在 `unknown` 时，新操作也返回 `prior_unknown`，周期不能绕过。此版本尚不提供未知计费结果人工对账解除接口。重启仅重新领取尚未提交任何请求意图的一轮；已提交意图的一轮为 `restart_unknown`。计划改版、取消、租约回收增加栅栏，旧结果无法写回。预算不足为 `budget_exhausted`，禁止调用为 `blocked`，旧方案为 `superseded`；快照过期原因 `authorization_expired`。

部分样本执行后被撤权/取消或失去栅栏时，请求预留仍可审计，迟到的整轮结果不入正式证据，不伪装为完整测量。成功返回的逐轮证据保存测项/样本版本、时间起止、请求时点、覆盖、封闭原因码、延迟、缓存计数和响应摘要；不保存密钥、第三方原始错误或客户原文。读取每页有上限，趋势由相同日期和来源筛选的分页证据构建，不能混合夹具与真实测量。

## #4 交接契约

`QualityJobs::candidate(job_id)` 是需要真实 RequestIdentity 的服务端只读接口。只有 `authorized_trial`、当前版本仍有效、适用必要项全部 passed、同一线路同一冻结快照至少两轮、连续轮号且达到方案观察窗，才返回 `pending_confirmation` 和 candidate。

证明包含 job/line、计划键/版本、规则 `quality-candidate-v1`、不可变证据 ID 列表、报价/分类/授权/映射/凭据/登记版本及有效期。测试、模拟和不足证据没有 candidate；各线路独立，不能把同组另一模型的成功挪用。#4 在审批事务中必须按这些版本重新核对，不能把 API 的过去响应当永久授权；后续自动同步也必须另有管理员批准与目的限定下游接口。本片没有写下游的调用。

## 验证边界

CI `postgres-integration` 测试在独立 schema 覆盖空库、旧组合候选升级、重复迁移/执行、预算争用、Cookie 身份的事务授权、取消和撤权后零请求、未知响应不重复发、重启栅栏、同组两模型不同结果、回环多轮和分页已登记轨迹。测试使用实际 SQLx 事务与 HTTP，不是另一套内存调度器。

本地只编译和运行无需数据库的测试，不启动 PostgreSQL、Docker、WSL、浏览器或网页作业。Backend CI 既有编译步骤与执行超时分开；单次测试执行最多 55 秒。继承的 M1 Bearer 网页流程不适用于本 Cookie 候选，由协调者统一处理，不把其结果算作本片正式验收。
