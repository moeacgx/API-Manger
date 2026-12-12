# 正式逐模型质量任务（#17 第二片）

本模块在 `202612070017` 追加持久化计划、预算、排程和证据，独立于 M1 确定性模拟入库。质量执行器取自 #25 `9b689d323eebd3f5e9f4f58d86622512af4990d1`，会话与凭据边界使用 #29 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c`。本片不批准、不写下游、不自动同步。

## 已连接与待配置

已连接：正式 Cookie 同源 API → PostgreSQL 不可变计划 → 独立质量队列 → 逐请求持久预算 → 真实 HTTP 可用性、糖果和缓存测项 → 分页逐轮证据。CI 用合成账号、实例和受信回环上游走完整链路，始终保存 `protocol_fixture`，不能生成实测候选。

正式 Worker 默认装配 `Unconfigured`。Linux 安装可按下文「正式 Worker 的可选受保护安装」显式引入包外登记与密钥文件，并继续复核既有 ModelTest 凭据、当前持久许可、目标、端点和预算。缺省不打开这些文件；配置本身不发放许可、不创建或轮换凭据，也不表示真实服务方或正式 TLS 已验收。未登记返回 `target_not_registered`，未配置验证器返回 `not_configured`，不把这些端口算作生产验收。`CommandTargetPort` 仅是服务端即时命令的凭据桥：在端口内部调用 #29 `Credentials::read_for_command`，同时匹配实例、上游内部 ID、凭据 ID/版本和 `ModelTest` 用途；不把 Cookie 写进任务以冒充后台委托。

`lm-detector` 固定提交及离线许可契约见 [质量执行器](model-quality.md)。未登记相应参考库、适配器或作品端口时，模型验真、HTML 绘画和生图保持 `not_configured`；能力不存在时为 `not_applicable`。Veridrop 尚无获准协议端点，仍为 `not_configured`。多候选排名不视作身份。作品端口仅定义受限引用，不提供后台同源 HTML 执行接口。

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

定时 `schedule` 通过原计划 owner 和原调度键创建新操作时，在同一事务中写入作业、
一条 `quality_audit(operation='enqueue')` 及原有 `next_due_at` 更新。审计绑定真实
operation ID 和精确计划/版本；同操作键复用、无到期任务、同步写入或提交失败不追加审计。
失败回滚操作、作业、审计及到期更新，不从旧周期标记、状态、计数或时间回填历史。
手动排队及其重放仍沿用原审计，取消仍只审计成功状态变更，调度键、锁和周期不变。

排队命令审计只表示命令及其作业记录已提交，包含被阻断的作业回执，不证明人为发起、
实际出站、运行、完成或质量通过。助手仍需独立披露许可和精确单作业关联核验，
仅窗口内可靠 enqueue 审计且未超原读取上限时可显示 available；旧窗或缺审计保持
partial / no_matching_events 的既有边界。默认 Worker 与运行前许可、预算栅栏不变。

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


## 受限作品存储

追加迁移 `202612070117`，不修改既有迁移。Worker 通过原域端口调用
`run_round_with_artifacts`；发送前仍持久化请求意图并重验授权、版本、租约和未知结果。
作品正文只在 `quality_artifacts.content` 中保存，不进入轮次证据、审计或日志。

普通兼容 Worker 的既有合成/集成构造仍可显式使用 `ArtifactPolicy::bounded` 与
`with_artifact_storage`；默认 Worker 仍无作品存储配置。持久 ModelTest 委托必须由
受信安装方在 `RegisteredEndpoint` 上调用 `register_artifacts`，把闭合的
`ArtifactAdapters` 与 `ArtifactPolicy::bounded` 一并绑定，再将这一登记对象交给
`TrustedInstallation::issue`。只允许 HTML `ChatCompletionsV1` 和图片
`ImagesGenerateBase64PngV1`，两者可按服务端登记独立选择；空适配器集拒绝。普通计划、
任务 DTO、Provider 和浏览器不接收作品权限。未经 `register_artifacts` 的持久委托即使
之后调用通用 `with_artifact_storage` 也不能升级；已登记委托的通用方法调用保持原有
许可策略，不能替换它。

授权摘要的域版本覆盖端点精确字节、每种封闭适配器及单件上限、任务/实例预算和 TTL；
许可仍绑定完整 ModelTest 凭据用途、scope、凭据版本、线路登记版本和 claim。没有附加
作品许可时，端点维持文本能力与原关闭状态，作品存储及外部作品请求不启用。登记了单一
媒介时只启用该适配器与相同 MIME 的作品请求/预留，不扩展到另一媒介或目标。

受限作品写事务沿用主体/实例/目标/凭据锁后、计划/任务和预算锁前的顺序，以 `FOR SHARE`
重验同一不可变委托 ID、claim/endpoint 摘要、scope、撤销状态和数据库有效期，并持锁到
事务提交。取得后还要在作品写入前和提交前再次按数据库时钟检查许可期限。撤销或等锁跨
过期后不写作品正文、摘要、媒体类型、元数据或可用引用；已提交的发送意图、请求和空间
预留仍按既有保守会计保留。未绑定正确媒介或许可的请求不会提交作品发送意图。

正式 Worker 仍用 `Unconfigured`；未接真实供应商、凭据、渲染器或人工复核器。合成
PostgreSQL 回归只使用隔离 schema 与本机 loopback 夹具，来源仍为 `protocol_fixture`；
浏览器不能提交实例、作品正文或存储策略。该片不改管理端 Vue。

每份作品按服务端任务快照绑定实例、精确线路/模型映射、计划版本、任务、轮次和租约。
发送栅栏在同一事务预留作品最大体积：HTML 至多 64 KiB，静态 PNG 至多 4 MiB。
策略限制单份体积、任务累计预算（最多 64 MiB/128 份）、实例保留窗口预算
（最多 1 GiB/4096 份）及 1 秒到 7 天保留期。失败不返还预留，已消费轮次不重试；
同键同摘要/引用幂等，冲突不覆盖。存储失败或超时终止该轮后续请求，不签发假引用。
实例预算串行锁覆盖多个计划及 Worker，任务预算不会因内容到期而复位。

HTTP 接口沿用 Cookie 会话和当前实例 Read 授权，另重验任务原始执行授权、当前计划
及精确目标登记。暂停、改版、取消、撤权、跨实例重登记后不可继续读取旧作品。

列表和附件下载在读完受限元数据/正文后、同一读取事务（持必要行锁）提交前再次按数据库时钟核验
Cookie 会话及 Read 角色；此复查不刷新会话活动时间。会话在初始授权后因等待计划/任务锁
自然过期时返回原未登录错误，不提交部分列表或正文；既有初始会话锁及锁序保持不变。

| 接口 | 返回 |
| --- | --- |
| `GET /api/v1/quality/jobs/{id}/artifacts` | 最多 128 份授权元数据：任务/轮次/样本、安全状态、保留期、摘要、引用、媒体类型及固定版本/尺寸白名单 |
| `GET /api/v1/quality/jobs/{id}/artifacts/{reference}` | 只读附件，`application/octet-stream`、`attachment`、`nosniff`、`no-store`、CSP sandbox 和禁网 |

引用只在任务路径内解析，不能用公开 URL 代替，也不能当作授权。轮次历史继续使用原来的
安全白名单，不直接透传作品引用；管理端下一片通过上述授权接口取得作品元数据。
HTML 不解析、不执行、不取外链、不同源内联渲染。PNG 必须通过协议层的静态子集校验。
过期正文立即不可读；周期清理每批最多擦除 64 份正文，保留过期短状态与摘要供核对。
无受信独立复核证据时作品仍待人工/证据不足，包含作品检查的计划不得签发入库资格。

合成协议测试覆盖 HTML/PNG 持久化、默认关闭、预算耗尽、同键重放、冲突、旧租约、
跨实例、暂停/改版/撤权、会话失效和到期擦除；原排程未知结果、公平领取及作用域回归保留。
所有 PostgreSQL 测试使用正常 Backend CI 的独立服务和逐用例隔离 schema。


## 后台 ModelTest 委托边界（显式产品特性）

`quality-jobs/trusted-model-test` 提供 `RegisteredEndpoint`、`TrustedInstallation`、
`AuthorityId` 与 `BackgroundTrial`，仅启用 access/trusted-model-test，不依赖数据库测试特性。默认构建没有后台读取
入口，正式 Worker 仍用 `Unconfigured`。没有 HTTP 授权接口、部署配置、启动时自动
发放或真实供应商接线。用户的计划/DTO 不能成为安装激活指令。

受信安装方显式创建 `TrustedInstallation`，从自己的登记数据提供内部实例/上游目标、
完整线路模型映射、登记版本和 endpoint，再对排程器已领取的 Claim 调用 `issue`。
这些对象不实现 Deserialize。缺少精确映射或独立批准的目标证据时必须拒绝安装。
`RegisteredEndpoint` 验证协议：正式特性只接受 AuthorizedTrial 的 HTTPS，拒绝数字回环、
localhost及其子域、未指定地址、HTTP、用户信息、查询与fragment；额外开启
postgres-integration才允许明确的ProtocolFixture数字回环HTTP。
这项静态验证本身不证明主机可信。真实安装方和获批主机尚未提供，不能据此启用生产。

迁移 `202612070221` 追加 `quality_model_test_authorities`。保留此前 29 份 SQL，固定
迁移应用合同同步为 30 份。授权行只含身份/版本、有限期限、周期许可和域分隔 SHA-256
摘要：完整 Claim（计划、快照、所有模型映射、预算口径）、凭据 id/version、权限版本
及 endpoint 摘要。无原始 endpoint、Cookie、密钥、信封副本或供应商正文；信封和 AAD
继续使用原 access vault。摘要覆盖精确 endpoint 字节，等价 URL 拼写也不能偷换句柄。

每份授权唯一绑定 `(job_id,round,fence)`，固定 actor、实例、内部目标、线路、登记、
模型映射、计划版本及凭据代次。发放时验证启用的管理员、实例 configure 权限和
ModelTest 用途授权，固定 management_version、实例及目标 version。有效期按数据库
时钟判断，最长一小时且不超过快照期限；周期任务还需显式 allow_periodic。
授权行不允许替换/删除，仅允许单向撤销，过期和撤销墓碑保留。相同租约不能再次发放，
重新授予权限、换 endpoint 或重新创建安装器都不能重置它。`AuthorityId` 只用于安装
侧撤销定位，不是 bearer 授权，也没有按 ID 读取/恢复执行句柄的入口。

重启默认生成未配置 Worker，不能恢复旧句柄；已发放的旧 Claim 不能再次安装。
安全恢复需排程器先按既有逻辑取得新的活租约栅栏，再经安装方显式发放。如果旧轮已有
请求意图，既有 `restart_unknown`/`prior_unknown` 门禁仍阻止恢复和重复花费。
权限、登记、凭据改版后旧句柄拒绝；不能把旧 Claim 拼上新权限版本重新激活。

短事务的锁顺序是用户 → 实例 → 目标/用途授权/凭据 → **持久委托行** → 计划 →
任务/操作 → 既有登记和预算。安装发放先按这个顺序插入唯一授权行，再进入原 gate；
失败整笔回滚。每次 vault 解密前，`TrustedModelTestJob` 在同一连接复验活任务及
授权行，`FOR SHARE` 保持到短事务提交；读取信封后、实际解密前再次复验期限。
每个样本的 `quality_requests` 和预算预留也在同一短事务重新取权威共享锁，保留所有
计划/登记/授权/凭据/活租约检查。实际 intent INSERT 及事务结束前重新检查数据库
时钟的租约和委托截止时间，锁等待跨过截止时间则整笔回滚。

`TrustedInstallation::revoke` 可以使用独立连接池或进程，只更新精确授权行，不倒序
获取用户/计划锁。它等待先持共享锁的短事务；撤销提交后新解密或新意图都拒绝。若
意图先提交，撤销不撤销已承诺请求、不退款、不把未知结果改为已完成；这条计费边界
保持原合同。所有锁在调用网络之前释放。后台端口绑定存储的 RegisteredEndpoint，
不把密钥、原始目标或可以混接的 AuthorizedTargetPort 暴露给调用者。

正式 `authorized_trial` 的轮次结束事务重新走同一授权顺序：先以无锁快照确认返回仍
属于当前活 claim，再共享锁住当前人员/实例/ModelTest 目标授权与凭据、持久委托行，
随后锁计划和任务/操作，最后锁目录线路/站点/报价。任务、source 快照、线路映射/
目标登记版本、凭据与权限代次、计划版本/启用状态、轮次/fence/租约和委托/目录期限
均按锁后数据库时钟复核；共享锁
保持到证据与状态同事务提交。若任一授权在最后响应期间撤销、过期或换代，已提交意图
和预算保留，轮证据不写入，任务仅在确认仍是本 claim 的活租约后转为 unknown（无意图
时沿用 blocked 拒绝）。证据写入及报价复核结束后，使用数据库实际时钟再次严格比较
本事务锁定且完整匹配的原任务行 `lease_until`；等于截止时间、缺失或已过期均回滚，
不从已推进并清空租约的任务行推断权限，也不续租。此时保留原状态、fence、round、
意图和预算，由既有 `claim_on` 恢复过期领取（有意图时为 `restart_unknown`），旧 claim
不得再次改状态。若仅委托、快照或报价期限失效而原租约仍有效，继续回滚后用精确
claim 栅栏短事务标记 unknown/blocked。这一保证止于最后数据库判定点，不承诺此后
任意 COMMIT 或调度间隙仍在期限内。迟到结果不能推进轮次或成为候选事实。没有持久许可的
通用 Worker、旧夹具和不拥有当前 fence 的迟到完成调用均不能写正式
authorized_trial 证据或终止他人的活 claim；失去正式权限但仍拥有本 claim 的委托仅能将
已发意图结为unknown。非当前或租约已过期的claim在取得计划锁前即返回。

旧 `delegate_background_trial`/`Withdrawal` 内存路径仅编入 postgres-integration，保留显式隔离 ProtocolFixture
用例，创建时拒绝 AuthorizedTrial，每次访问也拒绝把无持久行的真实试运行当成权威。
夹具始终保留 `protocol_fixture`，不产生入库资格。跨进程撤销证明只来自持久路径，
不来自 RwLock。生产 Worker 组合、真实安装方、真实密钥/供应商均未启用。

新增 PostgreSQL 回归覆盖独立池先撤销后解密、预算事务先持共享锁与撤销先提交两个
顺序、权限重授/登记/凭据/租约改版、期限、相同 Claim 的 endpoint 替换、周期许可、
拒绝后零意图/预算、重复意图仍 unknown、同库不相关目标不受撤销影响。锁顺序回归
观察具体后端的 `pg_blocking_pids`，不靠业务重试或禁用并发。当前本地只编译和列出
数据库测试，未执行数据库用例；真实锁排序与迁移执行证据仍需独立 CI 提供。

### 委托轮次对账与端口限制

轮次完成必须逐项核对 quality_requests 的任务/轮次/栅栏及 sample_key，而不是仅凭
quality_rounds 存在就认定结清。每份意图需要唯一同名、实际 attempted、有起止时刻和
HTTP 观察的样本，未知响应原因仍不能结清。持久化意图提交回执不确定、样本缺失或未
attempted 时，任务保持 unknown 和原预留计费；同轮其它已观察样本不能替它背书。
历史未对账轮记录也不会因为短状态被改为 completed 就解除 prior_unknown。
全部意图都有已知结局以及确无意图的轮次，继续原来的完成/恢复行为。
对正式持久委托，即使所有上游结果均已观察到，也必须在轮证据提交时再次确认原授权仍
有效；成功控制逐轮释放其许可，已提交的历史证据保留，不以释放许可抹除过去轮次。

对于显式委托路径，跨计划检查范围固定为不可变登记主键 `(line_id,target_version)`；
该版本已经服务端固定实例、内部目标、线路模型映射，不用 URL、名称或整个实例扩大范围。
发放委托和每次发送栅栏都检查同登记其它任务的 unknown/未对账意图；同登记委托发送
以短事务 advisory lock 串行，换计划 key 无法逃避，另一线路不受影响。旧非委托夹具
继续保留计划内范围；不提供跨计划查询接口，不扩大任何 HTTP 证据投影。

委托 QualityJobs 的公开通用 execute 一律在调用端口前拒绝，仅 BackgroundTrial 的
内部装配路径可以执行存储的 RegisteredEndpoint。普通未装配委托的 Worker execute
行为保留；既防止把受信端口交给普通排程器，也防止把任意同来源端口塞进委托排程器。
本地针对性无数据库测试与 PG 回归编译分别核对，PG 未运行时不声称完成数据库验收。


### 产品构建与受信安装调用入口

- 无特性：原 `QualityJobs::worker` 和 `Unconfigured` 行为不变，不公开后台安装/解密桥。
- `api-manger-quality-jobs/trusted-model-test`：单向开启
  `api-manger-access/trusted-model-test`，编入持久安装、解密桥、发送gate和绑定端口执行。
  不启用任一 crate 的 postgres-integration，不公开内存委托/Withdrawal，access 不公开
  `KeyRing::from_test_config`。正式路径只有持久许可；仅构造HTTPS登记不等于获得许可。
- `postgres-integration`：依赖上述产品特性，再开放既有独立PG/回环夹具和测试KeyRing。
  旧PG回归名字保持不变；all-features属于测试构成，不能用来发行正式Worker。

正常产品依赖可以显式选择 `api-manger-quality-jobs` 的 `trusted-model-test`。
安装方从自己的可信登记构造 `RegisteredEndpoint::trusted(scope,binding,version,
Source::AuthorizedTrial,https_endpoint)`；该构造不联网、不做DNS、不发放许可。
安装方使用 `TrustedInstallation::new(pool).issue(&claim,reference,registered,expires,
allow_periodic)`，返回绑定许可的 QualityJobs 和只用于撤销的 AuthorityId。
随后 `jobs.background_trial(&claim,&credentials).execute(&executor)` 才是完整执行入口；
它复用原 Credentials/信封/AAD，解密前和样本预算意图事务都走原持久门禁。
`installation.revoke(id)` 可以由独立池执行。没有从任意URL/环境变量/浏览器DTO获取目标
或密钥的新接口。已委托句柄的公开generic execute仍在调用替代端口之前拒绝。

HTTPS和非回环只是形状约束，不代替独立主机批准、登记证明或DNS/出站边界；本次没有
选定提供商、接真实密钥或运行真实测项。Capabilities、试测算法、证据来源与入库门禁均
保持原合同。正式 Worker 默认仍为 Unconfigured；受信 Linux 安装可以使用下述
两个包外文件路径接入显式排程入口，不能通过打开 postgres-integration 充当正式装配。

无库回归在仅产品特性下实际验证正式HTTPS对象构造、回环/协议源拒绝、缺持久许可拒绝、
关闭数据库池不能发放授权、默认未配置与generic端口混接拒绝；外部调用形状测试编译
完整安装→BackgroundTrial执行→撤销链，但不执行链中的数据库、解密或网络动作。

本片新增的无数据库测试覆盖默认端点关闭、单独 HTML 或 PNG 登记、精确适配器组合及
单件/任务/实例/TTL 每个策略字段的 endpoint 摘要隔离。隔离 PostgreSQL 回归覆盖持久
许可上的 HTML 单媒介写入、绑定预算与 TTL、通用策略替换拒绝、跨目标登记拒绝、未登记
适配器时零意图，以及响应返回后另一连接撤销或请求等待跨越许可期限时保留原请求与空间
预留但零作品正文、摘要、元数据和可用引用。该工作站仅执行离线纯库测试，并对 PG 回归
完成 `--no-run` 编译和 `--list` 枚举；未启动或连接数据库，不能据此声称 PostgreSQL
事务行为已通过执行验收，仍需独立 CI 在真实隔离 schema 中运行这些回归。

### 受信登记接入既有排程

`trusted-model-test` 下新增 `worker::run_trusted(TrustedScheduler, shutdown)`。
宿主先把当前服务方已批准的 `RegisteredEndpoint`、带版本的 ModelTest `Reference`
和 `SchedulePermission` 交给 `ApprovedRegistration::new`，再把登记集合、既有
`Credentials`、`QualityExecutor` 和普通 worker `QualityJobs` 交给
`TrustedScheduler::new`。不存在默认加载环境、用户 DTO、任意 URL、显示名或 Claim
来创建批准记录的路径；这个构造器是受信宿主边界，并非验证外部签名的登记服务。
宿主必须先认证登记证据及其最新版本，不能把不可信配置直接转成批准对象。

```mermaid
flowchart TD
    A[受信宿主：已批准的精确登记与服务方许可] --> B[TrustedScheduler]
    C[共用 schedule 和 claim：公平、租约、并发限制] --> D{匹配当前 Claim}
    B --> D
    D -->|缺登记或确定拒绝| E[finish：blocked，不再高频领取]
    D -->|唯一精确匹配| F[TrustedInstallation.issue：数据库复核与单次发放]
    F --> G[同一 Claim 的 BackgroundTrial.execute]
    G --> H[解密和逐样本 gate：当前权限、版本、期限、预算与意图]
    H --> I[原执行器与逐样本出站限制]
    I --> J[finish 对账并撤销许可，保留墓碑]
```

登记模板只允许申请许可；持久 gate 才决定当前租约能否解密或新增请求意图。

每份许可必须显式给出非空且无重复的操作者名单、精确计划 key、闭区间计划版本范围、
绝对截止时间和周期许可。同一计划同一线路只能有一份当前登记，即使实例、登记版本
或许可范围不同也拒绝重复装配；不会遍历到第一个“恰好能用”的旧版本。
领取后完整比较 ModelBinding 的五个字段、实例和上游目标 ID、登记版本、凭据 ID 与
版本，以及操作者、计划版本和周期标志。所有构建模式都拒绝将 ProtocolFixture 或
Simulation 装进此入口；全特性编译也不允许回退到合成端口。

时间与版本的判定分三层：领取沿用数据库的当前计划和快照；匹配时用宿主 UTC 时间
提前拒绝过期模板/快照；发放、解密、每个意图 INSERT 和事务结束前沿用数据库
`clock_timestamp()` 复核当前用户、目录、登记、凭据、授权、活租约和预算。
单次许可到期时间取模板绝对期限、Claim 快照期限和宿主当前时间加 59 分钟的最小值，
以落在原 issue 的一小时上限内；取最小值只收紧期限，不续期模板或替代数据库时间。
宿主时间偏移可能造成保守拒绝，不能据此绕过数据库的绝对期限检查。
登记模板不缓存当前用户权限，不免除数据库对原始完整 Claim/spec 的复核。

`TrustedScheduler::execute_claim` 是同一入口的单次派发方法，供已有领取循环的宿主
使用；不会返回委托 QualityJobs、原始密钥或通用 AuthorizedTargetPort。匹配失败使用
原 finish，分别记录 `not_configured` 或 `authorization_denied`；存储失败返回错误，
不尝试 generic/fixture，也不把提交回执未知变成成功。发放成功后只执行对应 Claim 的
`background_trial(...).execute(...)`，正常返回后撤销该许可但保留墓碑。
已提交意图仍保守计费，未知结果维持 unknown/prior_unknown，不自动重发。

两个 Worker 入口共享原 schedule/claim、公平游标、最多八个并行任务、任务完成计数及
关停 abort/drain；受信入口的全部轮次共享宿主注入的同一个执行器。关停优先于新领取，
已启动任务全部取消并等待回收。取消中断后的数据库许可不会伪称已撤销，也不会异步
另起清理任务：原租约和绝对期限继续约束它，原请求意图/恢复门禁保持不变。
重新领取仍需精确重新发放，旧轮未知则不能重发。普通 `worker::run` 仍只使用
Unconfigured；单轮通过、指纹排名或本接口本身都不产生入库资格。

离线纯回归覆盖完整匹配、错实例/目标/绑定/登记/凭据版本、操作者/计划范围、周期和
到期边界、重复登记、默认未配置、共用循环的八任务上限、完成后释放计数及关停回收。
全特性纯测试还实际调用关闭池上的 `execute_claim`，核对缺登记和发放存储失败均返回
Unavailable，并执行受信入口的立即关停路径。既有 quality PG 测试模块新增同入口
合成场景：未配置/错登记/撤权/旧租约零意图，精确授权的意图与持久证据对应，撤销后
未知轮不新增意图。测试特性专用 `reserve_sample_for_test` 共用派发链，只走精确意图
seam，随后以 unknown 结清本次尝试，不解密、不解析主机、不伪造正式 HTTPS 成功。
本机 PG 仅预编译和列名；数据库行为执行证据仍由隔离 CI 提供。

### 正式 Worker 的可选受保护安装

正常发布的 `cargo build -p worker --no-default-features --locked` 已通过直接依赖启用
`trusted-model-test`，不启用任何 `postgres-integration` 或协议 fixture。
安装配置可同时指定 `model_test_registrations_file` 和 `model_test_keys_file`；均为
明确、规范的绝对文件路径，必须不同，且位于安装包之外。普通示例不包含这两个字段，
包内不包含批准记录、许可或密钥。两项均缺省时，Worker 继续使用原 `worker::run`，
不打开这些文件、不构造真实试测执行器、不加载旧环境密钥值。

安装器只对 `worker` 命令传递 `API_MANGER_MODEL_TEST_REGISTRATIONS_FILE` 和
`API_MANGER_MODEL_TEST_KEYS_FILE` 两个路径；API、迁移、管理员初始化、数据库客户端
均不接收它们。环境中的旧 `CREDENTIAL_STORE_KEYS` / `CREDENTIAL_STORE_KEYS_FILE`
不继承、不作为替代。Worker 不接受授权参数、HTTP DTO 或环境中的许可正文。
提供任一字段即要求完整有效装配，错误固定为 `CONFIG_MODEL_TEST`（安装器）或
`MODEL_TEST_INSTALLATION_INVALID`（Worker），不打印路径、正文、提供者地址或内部错误。

批准文件使用 UTF-8 JSON，最多 65536 字节，根字段仅允许：

- `format`：整数 1、2 或 3。Format 1/2 保持此前的纯文本/作品字段合同；两者均不接受
  `fingerprint` 键（包括 `null`），原始配置无需修改。
- `maximum_concurrency`：明确的整数 1–8，约束共享执行器；队列仍沿用原八任务上限。
- `registrations`：1–64 份批准登记；同一 `plan_key` 和 `binding.line_id` 只允许一份。

每份登记必须完整提供以下字段，所有层级拒绝未知字段、重复 JSON 键、错形及缺项：

- 正整数 `instance_id`、`upstream_target_id`、`credential_id`、`credential_version`、
  `registration_version`，对应已有实例、目标、ModelTest 引用及当前目标登记版本。
- `binding` 的五个精确字符串：`line_id`、`group_id`、`request_model`、
  `expected_model`、`mapping_version`，每项 1–200 字节，无控制字符或首尾空白。
- `endpoint`：独立服务方批准的 HTTPS 基址，最多 2048 字节，沿用正式端点验证器；
  禁止回环、HTTP、URL 凭据和查询参数。不接受自签 TLS 或测试传输替代。
- `actors`：1–64 个无重复的正整数操作者 ID；`plan_key` 为精确的 1–200 字节字符串；
  `plan_version_min` / `plan_version_max` 为明确的正整数闭区间。
- `allow_periodic`：必须明确提供的布尔值；`expires_at`：以 `Z` 结尾的 RFC3339 UTC
  绝对截止时间，装配时已到期即拒绝，匹配及数据库发放时继续复核，永不滚动续期。

Format 2 仍使用同一根结构和相同完整登记字段，逐条允许可选 `artifacts` 对象及聊天流式设置。
整个文件至少要有一条显式作品登记；其它登记可以省略 `artifacts` 并保持纯文本。
对象缺失表示该登记不启用作品，`null`、空对象、全空适配器或任意子字段为 `null`
均拒绝。字段只允许：

- `html`：可省略；唯一可选值 `chat_completions_v1`。
- `image`：可省略。`images_generate_base64_png_v1` 请求仅最终的内联 PNG。
  `images_generate_base64_png_stream_v1` 请求内联 PNG 事件，发送 `stream: true` 和 `partial_images: 1`。
- `policy`：必须完整且只允许四个正整数：`maximum_bytes`、`job_bytes`、
  `instance_bytes`、`retention_seconds`。直接交给既有 `ArtifactPolicy::bounded`，
  因而范围分别是 128 B–4 MiB、前项–64 MiB、前项–1 GiB 和 1–604800 秒。

至少显式选择一个适配器；HTML 与 PNG 可以单独或同时选择。协议名称不互换，未知值、
重复字段/JSON 键和未知键均关闭解析。有效对象使用同一 `RegisteredEndpoint` 的
`register_artifacts` 再传入既有 `ApprovedRegistration::new`；适配器、四项策略和完整
绑定继续由原持久授权摘要/门禁负责。许可仍逐登记，不从 plan、Claim、HTTP、普通环境
变量或另一个登记推导。作品存储和现有作品取用链可用；本配置不提供渲染器、自动评分、
指纹登记、原生凭据验证或新用户界面。

Format 2 和 Format 3 均允许每条登记选择以下聊天设置。普通聊天测项和使用
`chat_completions_v1` 的 HTML 绘画共享同一条登记的设置。

- `chat_streaming` 省略或为 `false` 时保持原聊天 JSON 请求。只有显式 `true` 才发送 `stream: true`。
- 启用流式时，`chat_stream_usage` 默认为 `true`，发送 `stream_options.include_usage: true`。
  上游不支持选项时可显式设为 `false`，此时仍可记录可见输出时刻。上游主动返回的可信用量仍可使用。
- 启用流式时，`chat_stream_logprobs` 默认为 `false`。只有上游支持逐段可见 token 的字节证据时才设为 `true`。
  逐段字节必须与正文精确匹配，并与明确的输出计数及可区分的推理用量对齐，才能报告首个可见事件之后的 token 数。
  普通流即使没有这种逐段计数，仍能报告首字时刻，且有明确输出用量时能报告整次平均速度。

这三个设置须为布尔值，`null` 与未知或重复字段均拒绝，两个附加设置只允许在聊天流式启用时出现。
Format 1 保持原白名单。未启用的旧登记仍使用原请求参数和授权摘要。安装器与 Worker 用同一受信登记
解析和装配路径，启用后的协议与选项进入该线路的持久授权摘要。每个样本只发送一次原测项请求。

Format 3 在 format 2 的根结构、完整登记字段与逐登记作品许可上增加可选 `fingerprint`。
全文件至少一条登记须显式提供完整指纹对象；未声明的登记不会继承其他登记或任务/环境
内容。缺失代表该条不启用指纹，`null` 及不完整对象拒绝。每个对象只允许以下必填字段：

- `license_approved`：明确 `true`，表示独立安装方审核过参考样本许可；这不是开源许可，
  也不表示 Worker 在线验证了第三方许可。
- `workspace_path`：包外绝对规范专用目录；由当前运行用户拥有且权限精确为 0700。
- `reference_path`：包外本机参考集目录，包含 `unified_bank.json` 与
  `shared_detector.bin`；工作目录和参考目录必须不同且不互相嵌套。
- `bank_sha256`、`detector_sha256`：64 个小写十六进制字符，必须匹配从实际打开句柄读出的字节。
- `reference_version`：必须精确匹配参考 bank 的 `built_at`。
- `binding`：完整五字段 ModelBinding，必须与所在登记逐字段相等。
- `plan_key`、`plan_version`、`round`：计划键等于所在登记，版本必须在登记明确的版本范围内，
  轮次是明确的 1–20 整数，继续由原 Claim 快照精确复核。
- `expires_at`：以 `Z` 结尾的 RFC3339 UTC 绝对期限，必须尚未到期且不晚于父登记期限。
- `max_output_tokens`：1328–2048；`token_ceiling` 与 `cost_micros_cny` 为每次正整数上限；
  `billing_version` 是明确的计费版本。

单个参考文件最多 16 MiB，每次启动总读入不超过 64 MiB；重复登记会再次计入总量，不共用
Detector 或扩大身份/预算/期限。超限时整次启动固定失败。Linux 下由现有受保护文件层逐
父目录无链接打开两份参考文件以及 0700 工作目录，并将**同一已验证句柄**交给 quality
装载器；摘要核验后，SDK 只读取写入私有快照的同一批缓冲区。替换原路径不会换掉打开对象。
原 `RegisteredEndpoint::register_fingerprint` 与 `ApprovedRegistration::new` 继续绑定
endpoint 摘要和持久门禁；本配置不提供渲染、自动评分、指纹入库资格、原生凭据验证或新 UI。
无合法材料就明确保持未配置；许可和真实样本不足时不能声称已完成模型鉴别。

非 Linux 主机显式选择 format 3 固定拒绝，不启用测试路径回退。安装配置及注入环境仍只有
原登记与 key ring 两条 Worker 路径。

Format 2 登记示例（仅作格式说明，ID、主机和许可均为合成值）：

```json
{
  "format": 2,
  "maximum_concurrency": 2,
  "registrations": [{
    "instance_id": 7,
    "upstream_target_id": 8,
    "credential_id": 9,
    "credential_version": 10,
    "binding": {
      "line_id": "line",
      "group_id": "group",
      "request_model": "alias",
      "expected_model": "canonical",
      "mapping_version": "v1"
    },
    "registration_version": 3,
    "endpoint": "https://approved.invalid/v1",
    "chat_streaming": true,
    "chat_stream_usage": true,
    "actors": [11],
    "plan_key": "plan",
    "plan_version_min": 1,
    "plan_version_max": 2,
    "allow_periodic": false,
    "expires_at": "2099-01-01T00:00:00Z",
    "artifacts": {
      "html": "chat_completions_v1",
      "image": "images_generate_base64_png_stream_v1",
      "policy": {
        "maximum_bytes": 1024,
        "job_bytes": 4096,
        "instance_bytes": 8192,
        "retention_seconds": 3600
      }
    }
  }]
}
```

下列是合成聊天流。HTML 测项用相同事件结构承载 HTML。角色、保活和末尾用量不计入首字或尾字。

```text
: heartbeat

data: {"choices":[{"delta":{"role":"assistant"}}]}

data: {"choices":[{"delta":{"content":"OK"},"finish_reason":"stop"}]}

data: {"choices":[],"usage":{"completion_tokens":2}}

data: [DONE]

```

合成原生图流使用 `image_generation.partial_image` 和 `image_generation.completed`。下例中
`<PNG_BASE64>` 应替换为有效内联 PNG 的 Base64 字符串。第一张可解码预览和最终图各保留到达时刻。
省略预览事件仅保留成图时刻。只支持 JSON 的线路可选 `images_generate_base64_png_v1`，使用
`{"data":[{"b64_json":"<PNG_BASE64>"}]}` 的最终图。原生图只使用完成响应明确提供的输出 token。

```text
data: {"type":"image_generation.partial_image","b64_json":"<PNG_BASE64>"}

data: {"type":"image_generation.completed","b64_json":"<PNG_BASE64>","usage":{"output_tokens":12}}

```

没有可配置的来源或凭据用途：宿主始终构造 `AuthorizedTrial` 和 `ModelTest`。
登记必须由安装方依据独立服务方授权维护；文件保护并不替代授权证据，也不验证外部签名。
现有 vault key ring 维持原有格式及 4096 字节上限，不提供新的录入、轮换或提取通道。
内部 Validator 对全部用途固定拒绝，只有已有 ModelTest 引用能走既有委托取用链。

Linux 上，安装器和 Worker 都沿已打开的目录句柄逐层打开子项，并使用 `O_NOFOLLOW`，
拒绝目录链接、末端链接、非普通文件、硬链接和可被不受信用户改写的父目录。
文件须属于运行用户且权限至多 owner-read/write（至少 owner-read）；父目录须属于
root 或运行用户且 group/other 不可写，包括 sticky `/tmp` 也不豁免。Worker 校验实际
打开对象的所有者、权限和长度，从同一句柄有界读取登记，并将 key ring 文件所有权
移交 `KeyRing::from_opened_file`。该入口仅在 Linux + `trusted-model-test` 可用，重新
检查句柄元数据后复用原解析器，不重开路径；原 `KeyRing::from_file` 调用保持兼容。
不具备这些 Linux 证明的平台固定拒绝显式启用，不能把 Windows ACL 未验证视为通过。

装配只安装申请许可的模板，不意味着当前数据库许可已发放或有效。撤销、引用版本变化、
会话/用户/目标授权变化、端点或快照不匹配、过期、失去租约或预算不足，均由原
`TrustedScheduler`、持久许可及逐样本门禁拒绝，不会回退为模拟成功。多路退出、任务
取消回收和关闭连接池维持原流程。配置只在启动读取，更新文件需重启；紧急撤销使用
既有数据库权限/许可撤销栅栏，不能仅靠删除已加载的文件。

本次验证仅使用合成文件和关闭的惰性池：format 1/2 兼容、format 3 的逐登记声明、严格
键/类型/重复项、路径/摘要/许可/期限/预算/绑定范围、默认关闭和立即退出无网络。Linux
真实文件句柄纯回归已保留；本机为 Windows，未执行 Linux 测试。
没有运行真实 PostgreSQL、正式 Worker、TLS 供应商或独立服务方许可实测；安装接线
不能代替这些验收，也不能把已有模拟试测结果当作真实授权成功。
# 渠道质量对比读取合同（channel-comparison-v1）

`GET /api/v1/quality/plans/{key}/channel-comparison` 为只读有界汇总，不触发试测、线上请求或账单读取。
使用正式 Cookie，沿用历史证据的安装权限及精确计划版本全部实例的 Read 授权。
每次请求（含空页、未知渠道和异源筛选）均在同一事务中重验当前权限；撤权后返回 403。
成功响应带 `Cache-Control: no-store`，不复用历史排行缓存。

必填 query：`plan_version`（正整数）、`model`（精确 expected_model）、`check_kind`、`source`、
`from`、`until`（RFC3339，左闭右开，最长 31 天）、`timezone`、`executor_version`、
`check_version`、`sample_bank_version`、`mapping_version`。测项沿用现有七种枚举；来源仅
`simulation`、`protocol_fixture`、`authorized_trial`。时区只支持 `UTC`、
`Asia/Shanghai`、`Asia/Singapore`，后两者为 UTC+08:00；分桶依据 `recorded_at`，不是请求起始时间。
版本必须精确匹配，不选择“最新”或混合题库；客户端可从既有证据读取版本。

可选 query：`channel_id`（精确 catalog site ID）、`unknown_channel=true`、`date`（该时区
YYYY-MM-DD）、`after`（非负证据 ID，默认 0）、`limit`（1..100，默认 50）。未知渠道选择
不能与 `channel_id` 并用；日期必须与窗口相交。渠道或日期选择只影响下钻，分页只影响
`evidence.items`，绝不改变排行、趋势或分组汇总分母。未选择渠道或日期时下钻数组为空。

顶层响应字段：

- `contract_version`：固定 `channel-comparison-v1`。
- `scope`：上述全部必填 query，加 `plan_key`、`time_basis: "recorded_at"`。
- `coverage`：`complete`、`candidate_rounds`、`included_rounds`、`maximum_rounds: 1000`、
  `observed_at` 和 `excluded`。排除原因互斥，依次为 `invalid_identity`、`other_model`、
  `other_source`、`invalid_evidence`（轮结构无效）、`other_version`、`missing_check` 或
  `invalid_evidence`（测项/样本不完整）。异源及异版不会混入分母。
- `thresholds`：`completed_rounds: 10`、`timed_success_samples: 20`。
- `channels[]`：`channel_id`、`channel_name`、`summary`、`daily[]`；每日项为 `date`、`summary`。
  日期补齐，目录无法精确确认的证据归属为 null；不按名称或模型名猜渠道或分组。
- `ranking`：`pass_rate`、`p95_latency_ms`、`attempted_samples` 三个稳定渠道 ID 数组。
  通过率低的在前，延迟及样本量高的在前，同值按 ID；未知归属、低样本或缺测不参加对应排行。
- `selection`：`channel_id`、`unknown_channel`、`date`。
- `groups[]`：`channel_id`、`group_id`、`group_name`、`summary`，涵盖本次选择的全部可比证据。
- `evidence`：`items`、`total`、`returned`、`limit`、`has_more`、`next_after`。证据按 ID 升序；
  最后一页游标为 null。每项有 `id`、`job_id`、`line_id`、`round`、`channel_id`、`group_id`、
  `recorded_at`、`date`、完整稳定 `binding`、所选测项 `outcome`/`reason`、`summary` 和原
  白名单轮 `evidence`。可复用既有证据抽屉，不含内部凭据、授权快照或响应正文。

每个 `summary` 的可复算指标：

```json
{
  "rounds": 0, "passed": 0, "failed": 0, "completed": 0,
  "insufficient_evidence": 0, "not_configured": 0, "not_applicable": 0, "budget_exhausted": 0,
  "attempted_samples": null, "timed_success_samples": 0, "p95_latency_ms": null,
  "pass_rate": null, "pass_rate_state": "no_data", "latency_state": "no_data", "attempts_state": "no_data"
}
```

`completed=passed+failed`，`pass_rate=passed/completed`（0..1）；其它四种结果单列。
尝试量只统计所选测项 `request_attempted=true`，必须与其持久 attempted 计数一致，缺失、重复
样本或超限数组整轮排除。无轮时为 null，有轮但没有尝试为真实 0。
P95 只合并实际尝试、样本 passed、HTTP 2xx、有效请求起止及非负 latency_ms 的原始样本，
使用 nearest-rank `ceil(0.95*N)`；不平均各组分位数，不用轮耗时填延迟，无计时保持 null。
状态为 `ready`、`low_sample`、`no_data`，完成轮不足 10 或计时样本不足 20 标低样本。

渠道、每日、分组和每条明细的 `summary.output_speed` 使用版本 1。每个桶以 `mode` 和
`output_token_source` 分开。 `request` 和 `post_first` 各给出合格样本的 `samples`、总 `tokens`
和总 `duration_ms`。有效样本数大于零时，用总 token 除以总秒数得到加权速度。
`first_text`、`first_preview` 和 `final_image` 基于各自有效的样本给出 `samples` 和最近秩
`p95_ms`。没有有效时间时为 `null`，实测零毫秒保留。没有上游用量的桶也可以有计时数据。
渠道、每日和分组先聚合完整可见范围，再分页返回明细。速度排名使用同模式、同来源的桶，
要求整次平均有至少 2 个有效样本，并按未舍入的总 token 与总时长之比比较。只有 1 个样本时保留参考值和有效数。

逐样本的 `output_performance` 记录从实际发送该次请求开始的单调时钟毫秒。
`request_duration_ms` 包含响应读取，用于整次平均。流式文本中的 `first_text_ms` 和
`last_text_ms` 界定可见文本区间，首字后速度用 `post_first_output_tokens` 除以该区间秒数。
原生图片只记录 `first_preview_ms` 和 `final_image_ms` 中实际取得的时刻。
整次平均的排除按样本记录唯一原因，依次为 `not_applicable`、`failed`、`historical`、
`invalid`、`missing_usage`、`zero_duration`。旧证据可省略 `output_performance`，
格式或时序无效时，读接口只返回 `invalid` 分类。测速数据缺失或无效均不改变既有质量指标。

每次最多处理 1000 个候选轮（精确计划版本和时间窗口内、筛选来源/模型之前）、32 个渠道、
7 测项/轮、32 样本/测项。数据库先取最多 1001 轮探测超限，超限返回 422 `invalid_input`，
要求缩小窗口，不能把截断页声称为完整排行。单份证据最多 256 KiB、快照最多 16 KiB，超大或
不能证明登记/计划关联的证据保守排除；SQL 沿用 5 秒语句超时和 2 秒锁超时。
参数错误 422（query 解码失败由框架返回 400）、计划版本不存在 404、会话失效 401、撤权 403、
存储失败 503。`coverage.complete` 仅指本次候选已全部处理；它不代表全历史覆盖或跨请求冻结。
翻页会重新鉴权和计算，新插入证据可能改变总数，前端必须使用每次返回的覆盖说明。
