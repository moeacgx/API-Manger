# 财务核对核心（首期）

`api-manger-finance` 的核算引擎是不依赖数据库、HTTP、目录存储或流量 crate 的 Rust
领域库；同 crate 的 `ledger` 和 `home` 模块提供 SQLx 持久化与只读应用边界。
调用方把经授权的统计、上游最终账单、计费规则和短期目录报价转换为
crate 的输入结构，调用 `reconcile(&input)` 得到可追溯的 Decimal 核对结果。
核算引擎只有内存输入和输出；只读投影不会抓取线上数据、写账单、调度渠道或启动清理。

## 稳定连接键与证据边界

下游调用证据使用 `(side=downstream, source, instance_id, binding_generation,
record_id)`。每条证据另带明确的 `Scope`：下游实例、绑定代数、渠道、分组、
模型、用途、单位和左闭右开的 Unix 秒区间。更新绑定时递增代数，旧代请求不会
落入新绑定。请求 ID、尝试 ID、账单 settlement ID 和修订版本各自独立。

每个请求必须另外带 `AttemptCoverage`，来自已授权统计源的终态覆盖证明。其稳定
键需引用请求及精确 Scope。`Complete` 列出完整预期尝试 ID 集合，必须与实际尝试
集合完全相同；`NoBillableAttempts` 明确表示没有任何计费尝试；`Incomplete` 列出
已知尝试 ID，但始终保持未完成。缺失证明、重复冲突、键集合不符和不完整证明都
保留可核的已知成本小计，完整成本、毛利、倍率和自动建议保持不可用。没有尝试
事件不等于零成本；只有显式 `NoBillableAttempts` 才能确认为零。

上游账单证据用 `side=upstream` 和独立来源命名空间；其 ID 不与下游 ID 进行
等值匹配。账单必须显式引用下游 attempt evidence，且 `Scope` 和规则版本必须
完全一致。不会按站名、展示倍率或时间接近来猜关联。适配器要先确认授权与来源，
财务核对只复核输入中是否留有规定的证据键。

同一来源命名空间的请求或尝试重放只接收一条；冲突副本保持待核对。账单以
`(upstream source, upstream instance, binding generation, settlement_id)` 去重，
只取最高 revision；旧修订留证，但不计成本。相同最高 revision 内容冲突、账单
缺失、资料不完整、争议、旧/未知计费规则或未知归因都不能变成已对账金额。
`paid` 可计入实际成本，但不冒充已对账成本；只有 `reconciled` 进入已对账金额。

## 口径与计算

计量组件是互斥的输入未命中、缓存读、缓存写、输出和生图。Token 数以原始 Token
输入并按百万换算；生图以次数输入。对上游输入若统计值已经包含缓存，设置
`IncludesCache`：总输入拆分为未命中和缓存读/写，缓存总量超过输入时拒收。若输入
本来就是互斥桶，使用 `Exclusive`。适配器应将供应商账单的明细先归并为每种计量
组件一项；重复组件及无对应计量桶的费用不予采纳。成功与失败尝试一视同仁计入
已发生费用。请求收入只取最终请求金额，不从尝试金额重复计入。

所有金额和汇率都是 `rust_decimal::Decimal`。目标报告币种由调用方明确给出；同币种
金额不需汇率。其他币种必须匹配明确的汇率 ID/修订、来源、日期和有效时间区间，
不向缺失或冲突的汇率回退。转换明细记录原金额与汇率快照。金额小于零不悄悄从
成本抵扣，而标成 `negative_amount_requires_separate_adjustment`，等待适配器提供
明确的退款/调整口径；零金额合法。缺金额币种、账单费用、实际报价或汇率时保留
已知小计和证据问题，完整 `total` 为空。毛利率为毛利除以收入；零收入不计算
毛利率。字段金额不等同于包含未核对项目的总成本。

`estimated` 来自规则版本的预估费率；`reference` 是同模型、用途、计量单位及有效
区间的基准成本。核对将实际成本和基准成本按可归因的同一组尝试累计，倍率为
`实际成本总额 / 基准成本总额`，而不是名义倍率的算术平均。分母为零、样本不足
或任一纳入请求缺核对时，不给倍率。`eligible_requests` 是窗口内请求数，
`included_requests` 是覆盖完整且有已对账成本、正基准成本的请求数，覆盖率为二者之比；
合成输入的 `real_coverage` 始终为空。跨渠道组合由调用方先筛出同一分组、模型、
用途、单位和窗口，再调用 `weighted_multiplier`；不同实例可参与同组汇总。每条
核对结果携带不可由调用方改写的币种、基准规则版本及范围、来源性质；聚合会拒绝
混合币种、不同基准或合成/观测来源。部分覆盖会明确标记并给覆盖比例，但不返回
倍率值；即使样本数达到最低要求也不把局部值伪装成全量结果。

一份 `Input` 的请求集限定为单一分组、模型、用途、计量单位和规则版本的核对范围；
同组跨实例的完整请求应在同一输入里一起核对。分开的报告不能直接拼接成一个完整
倍率，因为各自的完整请求分母不代表两份数据的合并总体。

目录报价使用 `quote::DirectoryQuote` 只读投影，并须在查询时刻仍有效。最低折算
倍率只比较同模型、用途、币种、计费单位与明确的每单位金额；过期、负值和口径
不同的报价不参与。该接口不改写目录报价，也不拿上游账单代替报价。

报告可以产生低毛利和缓存费用偏离建议；`persistent_loss` 只在至少两个连续、
同范围的完整亏损窗口时生成持续亏损建议。建议保留请求和账单证据与窗口，仅用于
运营提示，不会修改调度、暂停渠道或清理数据。

## 调用方和 JSON 示例

在 workspace 其他 crate 的依赖中声明：

```toml
api-manger-finance = { path = "crates/finance" }
```

调用方构造 `Input` 并运行 `api_manger_finance::reconcile(&input)`。Decimal 的
Serde 采用十进制字符串格式；持久化或 API 适配器应传字符串，不能先转浮点数。
完整字段定义及纯合成输入例子在 `crates/finance/tests/reconciliation.rs`。

## 验证范围

测试夹具完全自造，不含真实客户、请求正文、密钥、账单或线上实例。当前验证
覆盖亏损重试和缓存、缺失尝试覆盖、显式无计费尝试、冲突/不完整覆盖、汇率和缺汇率、
结算重放、旧规则、不同实例 ID、按次/Token 隔离、缓存总量去重、同组加权、目录报价有效期、
负数/零金额及多请求多重试规模。此交付尚未接入
真实流量模块、账单持久化、首页、报警或组合验证；合并及 Issue #19 收尾仍待
后续流程处理。

## 持久化账本接线合同（本阶段）

`api_manger_finance::ledger::Ledger` 是有界 SQLx/PostgreSQL 应用入口，迁移
`202612070019_finance_ledger.sql` 只追加财务批次和结构化事件表。批次按来源命名空间、
实例、绑定代数和稳定批次键隔离；逐事件稳定键在同一来源/实例/代数中唯一。批次及
事件以事务提交，完全相同的批次/事件重放幂等；同键异内容返回冲突并回滚，已有内容
不被覆盖。分页使用发生时间与稳定键游标，单页最多 100 项，批次最多 5,000 项。
跨实例相同显示名不合并，所有查询必须提供完整实例、渠道、组、请求模型、上游模型、
绑定代数、币种、计费单位和精确账期。

写端必须显式提供 `TrustedBillSource`；其 `verify` 应从服务端受控来源、来源签名/凭证
及精确账期/水位核验原始授权证据。缺少适配器、未经验证、未授权和默认配置均拒绝；
`AuthorizationState` 来自服务端策略，不能信任客户端提交。当前无 HTTP、Cookie 或写
路由，也不推测 NewAPI 的外部身份。撤权由受控服务端调用 `revoke_source`，读取时仍需
每次调用 `CurrentReadLicense` 查询当前许可；缺失或撤销许可必须拒绝。不得缓存读许可。
事务内装配读取页中的 request、coverage、attempt、bill 记录后，调用既有
`reconcile`、`weighted_multiplier`、`persistent_loss`；来源与许可检查是装配前置条件。

每条批次携带观察/合成来源、授权状态、冻结时间、水位、币种与单位；事件保留绑定代数、
渠道、组、请求模型、上游模型、账期和来源稳定记录键。只序列化财务领域允许字段，
不得加入原始上游响应、密钥、用户身份或提示词。上游实际账单和下游最终收入分开；
预计费用仍由规则引擎计算；任何跨币种对账必须在既有输入中携带明确汇率版本、来源、
有效期和日期。同币种外的值不得静默合并。更正使用新的稳定账单修订/结算标识保留旧记录；
同一稳定键异内容是冲突，不能覆盖旧账。

NewAPI-Mao 固定源码 `16e54faa7cd9f00bbdba719dffd18f9e55a32d9a` 的
`dto/channel_analytics.go` 及 `model/channel_metric_aggregate.go` 暴露渠道/模型/时间桶
汇总，包括尝试计数、缓存读写汇总、`charged_micro_usd` 和 429 汇总。这些值不能证明
逐尝试用量、失败重试逐笔实付、完整覆盖集合、最终下游收入或账单结算修订，不能作为
正式账单事件写入。该固定版本尚无经确认的足额逐尝试对账来源；可信账单适配器仍未交付。
当前只能用合成逐尝试账单验收，不得据此宣称生产成本、完整毛利或 #19 已通过。

下游展示层可将 `Page` 转为带覆盖状态、已知小计、匹配证据、精确口径、水位与更新时间的
只读投影。仅匹配证据进入既有核对引擎；覆盖不完整或未知账单时，已知小计不得成为完整
成本、虚假毛利或自动停用动作。首页正式待办、最近上新和常用分组留给后续 UI 层；本账本
不创建调度或自动变更渠道。

本次未启动本机 PostgreSQL、Docker、WSL 或服务。PostgreSQL 空库/增量重复迁移、并发
冲突及完整存储往返需在隔离 PostgreSQL 集成 CI 中验收；当前固定源码的生产账单接线和
真实来源授权也仍未完成。

### 隔离 PostgreSQL 回归（仅显式启用）

`api-manger-finance` 的 `postgres-integration` feature 默认关闭。CI 的
`--all-features` 且配置隔离 `DATABASE_URL` 时会运行
`crates/finance/tests/ledger_postgres.rs`；夹具和 schema 均为合成数据，测试在唯一
schema 中从仅 foundation 旧迁移升级到全部迁移、重复迁移，然后清理该 schema。
覆盖批次完整写入/读取（最终收入、失败与成功尝试、缓存计量、覆盖证明和最终账单）、
同组跨渠道/模型/实例隔离、同批并发重放、同批及选择性事件异内容冲突的事务原子性、
同发生时刻跨来源同 record_id 的页长 1 稳定遍历，以及无许可、已撤权记录不可见和撤权后
同代新批次拒绝。撤权在未见过的作用域也写持久 fence tombstone；写入和撤权争用同一个
按来源/实例/绑定代数锁定的 fence 行，旧代不会因新写入自动复活。事件游标为
`(occurred_at, source_namespace, stable_record_key)`，新增索引仅在追加迁移
`202612070119_finance_ledger_fences.sql` 中建立。事件重放还比较币种、计费单位、账期、
渠道、分组、请求/上游模型、来源性质、事件类型和序列化内容；差异返回冲突并回滚整批。

## 首页与详情的只读服务端投影

`home::HomeReader<P>` 在账本基线 `6d21ddb11369c485fe9e35d6777343b208837308`
之上提供独立财务读模型。账本基线 push CI `47008459182` 已运行其独立 PostgreSQL
用例；这不等于已接入生产账单。新投影不改历史迁移、HTTP 路由、Vue、正式身份或调度。

入口为 `HomeReader::new(pool, None)`，默认返回 `Disabled`，不获取连接；
`home(subject, targets)` 接收 1～20 个服务端登记选择器，`detail(subject, target)`
返回同一口径的一条详情。选择器只允许最长 160 字节的受限标识符，不接受 URL。
无 OFFSET、全表发现或客户端财务输入；目标按固定顺序加锁，返回顺序也是选择器升序。
任一目标拒绝授权或证据不匹配，整次请求失败，不泄露部分目标。选择器不是权限。

```mermaid
sequenceDiagram
    participant App as 正式会话/API组合根（待接）
    participant Home as HomeReader
    participant Port as TrustedHomePorts
    participant Engine as 既有核算引擎
    App->>Home: 已认证主体 + 登记选择器
    Home->>Port: 同一事务中 resolve 全部当前许可和登记
    Port-->>Home: 精确 Basis、授权版本、来源允许集
    Home->>Port: load 有界可信账本快照
    Home->>Home: 复核范围、版本、水位、新鲜度和来源
    Home->>Engine: reconcile（不重写领域计算）
    Engine-->>Home: 已知小计、完整值或资料不足、证据
    Home-->>App: commit 后返回首页/详情及只读建议
```

`TrustedHomePorts` 只能在服务端组合根实现，三个方法的接点如下：

| 接点 | 正式实现必须遵守的合同 |
| --- | --- |
| `Subject` | 正式会话产生的不可伪造身份；不是 DTO、管理员布尔值或旧 Bearer。 |
| `resolve(tx, subject, target)` | 在传入 PostgreSQL 事务连接锁定当前会话、读取许可、登记、绑定代数和所有来源 fence。撤权/解绑/改模型/切来源竞争同一锁，锁到事务提交；不缓存许可。 |
| `Registration` | 由登记产生完整实例、渠道、分组、请求模型、上游模型、用途、绑定代数、单位、币种、账期及授权 revision，来源允许集最多 8 个；无 Deserialize。 |
| `load(tx, registration)` | 从该事务内已授权本地账本拼装规则、汇率、请求、尝试、覆盖及最终账单，按真实上游模型映射过滤；不得仅把未筛选的账本 `page` 拼起来。来源缺失、撤权、超限或分页截断必须拒绝或明确 `scope_complete=false`。 |
| `now()` | 受信服务端时钟，禁止 UI 提交当前时间。 |

正式适配器还必须保证 `load` 的记录来自一致的账本读取快照：使用与摄取/更正竞争的
事务锁或可验证快照版本，不能将不同页、水位或重叠来源拼成全量证明。仅加载记录仍
不能证明请求总体完整，`scope_complete` 必须来自服务器原生精确范围封窗证据。
跨库权限没有同等可验证事务栅栏时保持关闭。本片没有通用永真许可或生产来源实现；
测试端口只在 `cfg(test)` 中构建。未来正式 API/Vue 只能调用此门禁后的结果，不得直接
接受浏览器的 `Input`、`Snapshot` 或 `Report`。

每个快照最多 5,000 条请求/尝试/覆盖/账单记录，规则与汇率各最多 32 项，输入序列化
体积限 2 MiB（流式计数、超限提前中止）；正式端口须在查询/解析前实施同样限额，
不能先无限加载再交给投影。整次读取限 5 秒，事务 SQL 每条限 4 秒。超限不截断。
字段只允许结构化财务内容和脱敏稳定引用；适配器必须把原始用户/凭据/提示词/URL
转换为服务端脱敏引用，不能塞进合法字符串字段；端口和数据库错误不会原样返回。

`Detail` 包含 `basis`、授权版本、来源性质、`as_of/updated_at/frozen_at/watermark`、
`scope_complete`、状态、可回查的去重证据、核算 `report` 和建议。`report` 延用
`revenue/estimated_cost/actual_cost/reconciled_cost` 的 `known_amount/total` 区分；
请求级覆盖、已知成本、账单键、问题和汇率换算也保留。没有记录输出 `NoRecords` 和
`report=null`，不虚构零成本。未封窗、来源不完整或过期时仅保留已知小计，报告总额、
毛利、倍率及总体覆盖比例设为未知；请求级已知证据仍可看，但不构成总体完整性。
金额均是 Decimal 字符串。币种转换只按既有引擎的显式汇率；不按显示名或模型近似匹配。

首页返回独立的详情列表，没有全站毛利或跨目标成本总数。同一实例/渠道/分组/请求
模型/用途/代数/单位的重叠窗口直接拒绝，即使币种、上游模型或来源不同也不拼全。
不同目标若复用同一个稳定财务证据键，也会整体拒绝，不重复展示为独立成本样本。
不同实例/模型/币种保留自己的精确口径，多个局部报告不重新算加权倍率。目录最低报价
沿用 `quote` 模块的口径，待正式目录适配器接入；待办、最近上新和常用分组发现也尚未接入。

### 与 #18 观察合同和建议边界

固定合同来自 `2ccc4ef732529a5f4096baf442ca6a62e7791acb` 的
`docs/traffic-observation-store.md`。可信观察适配器将对应目标/窗口的 #18 结果映射为
`TrafficObservation`；财务领域不依赖流量crate，正式API本地适配器复用已合入的traffic-store读取。输出恒为
`complete=false, stable_sample=false, suitability="aggregate_only"`，不含收费字段；
429 的分母是上游状态样本数，失败尝试的分母是渠道尝试数，不能互换。
观察与财务 Basis、窗口必须完全匹配，来源由独立可信关联授权而非账单namespace；冲突或过期只能提示观察资料问题。
NewAPI 的聚合 `charged_micro_usd`、缓存量、失败次数不进入财务 `Input`，不补账单覆盖。

只读建议包括：已确认亏损、低毛利、资料不足/低覆盖、观察到的线上错误、观察冲突/过期、
试测通过不代表线上健康。每条包含机器可读原因、窗口、证据和
`requires_human_review=true`；没有下游写端口、动作 ID、暂停/降权执行入口或人工状态覆盖。
上线异常建议只陈述观察事实，不推断稳定失败率；零观察不输出健康结论。实际动作仍需
后续统一人工审批/托管边界。生产逐尝试账单源仍缺失，不能将合成示例视为生产损益。

### 合成样本与分离验证

完整可运行样本在 `crates/finance/src/home/tests.rs`。同一请求收入 3 CNY，失败重试
及成功尝试各实付 2 CNY（完整账单与覆盖），规则预计共 2 CNY：

| 输入场景 | 投影结果 |
| --- | --- |
| 完整合成账单 | `Complete`，收入 3、预计 2、已知/总实付 4、毛利 -1，亏损建议可查两笔账单；真实覆盖为空。 |
| 缺一笔账单 | 仍显示已知实付小计，完整成本、毛利和倍率为空，建议核对资料。 |
| 缺尝试覆盖或未封窗 | 保留可回查证据与已知小计，不能输出全量成本或毛利。 |
| 试测通过、线上 429 观察存在、账单为空 | 仅线上异常及试测局限提示，财务成本与毛利未知；聚合观察仍不完整。 |
| 当前许可被撤销 | 请求返回 `Denied`，没有详情记录或部分首页。 |

先 `cargo test -p api-manger-finance --all-features --locked --no-run` 编译；
再限时 55 秒执行默认测试（默认不连接数据库）。`--all-features` 的 CI 还运行
`homepage_transaction_reads_current_license_and_rejects_revocation`，用合成数据和独立
schema 验证当前授权、只读服务调用、撤权后再次读取拒绝，成功/断言失败后均清理该 schema。
该用例的财务源是合成端口，不冒充生产账本适配器；账本真实往返继续由独立
`ledger_postgres` 用例验证。本机没有启动数据库、浏览器或服务。

## 正式会话 Cookie 的财务只读 API（独立应用分支）

建立在已验证正式会话/权限基线 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c`。
迁移 `202612070120_finance_read_targets.sql` 追加不可由应用更新或删除的目标及来源
预登记，并用复合外键绑定 `access_instance_targets`。工作进程只读这些由受信运维/迁移
装配的精确范围；本分支没有预登记写接口、账单摄取接口或 HTTP 传入财务 DTO。

路由只提供：

- `GET /api/v1/finance/home?target=<登记选择器>`：最多 20 个唯一 `target` 参数值，
  返回按目标选择器排序的详情列表；未知 query 参数拒绝。
- `GET /api/v1/finance/targets/{target}`：一个登记目标的详情。

组合根默认 `API_MANGER_FINANCE_READ_ENABLED` 未设即关闭，返回 503/no-store；需要显式
设为 `true`，或由可信 Rust 组合根调用 `router_with_auth_and_finance(..., true)`。
生产默认 `router`、`router_with_auth` 不打开财务面。两条 GET 只接受正式 Cookie，拒绝
Bearer；必须提供与配置 origin 精确相同的 `Origin`，或无 Origin 时带
`Sec-Fetch-Site: same-origin`。任何其他/重复 Origin 和跨站 Fetch 都拒绝。所有成功及错误
响应都带 `Cache-Control: no-store`。

请求仅含一个登记选择器；服务端从 `finance_read_targets` 读取完整目标范围、规则、汇率、
阈值和 revision，从 `finance_read_sources` 读取允许的证据来源。认证事务固定为
用户 → 会话 → 实例（升序）→ grant → 目标登记 → 来源/账本 fence，沿用现有
`RequestIdentity` 锁。先对不可变目标键做不加锁的内部 instance ID 定位，再在身份锁后
取实例/授权锁，并以 share 锁重新核对目标及 instance 关联。目标未登记、跨实例选择、
grant 撤销、任一来源缺失/撤权都拒绝；读许可及 fence 锁保持到账本投影和事务提交，故
撤权与读取串行。没有缓存身份、授权或来源结果。

预登记表为部署/迁移接线提供合同：目标选择器、正式 access instance ID、财务账本中的
独立实例标识、渠道、组、请求/上游模型、用途、绑定代数、计费单位、币种、精确账期、
授权 revision、新鲜度、provenance、已版本化计费规则、汇率、阈值；来源子表还区分
downstream/upstream namespace。登记内容超出规则/汇率/来源数量上限或不能与账本精确对齐
时拒绝。源于 SQLx 已验证账本的数据仍须命中精确实例、代数、渠道、组、模型、用途、
单位、币种、账期和当前 fence。事件 payload 中的 evidence 经过去重投影，只保留稳定来源、
实例、代数、side 和记录键，不返回账单原文、上游响应、密钥、用户或提示词。

首页/详情 JSON 的稳定 DTO 沿用 `home::Home` / `home::Detail`：`basis` 描述精确比较
范围；`authorization_revision`、`provenance`、`as_of`、`updated_at`、`frozen_at`、
`watermark` 和 `scope_complete` 标明许可与证据时效；`report` 保留收入、预计、已知实付、
已对账、覆盖、问题和换算；`evidence` 可回查账本；`traffic` 与 `suggestions` 是独立的
观察/人工复核区。未知金额的 `total` 是 null，不能显示成零；已知小计也不参与虚假的
完整毛利或实付倍率。账本 `watermark_end` 只是刷新水位，不是该请求总体的原生封窗证明，
本适配器固定 `scope_complete=false`。NewAPI 聚合观察亦不进入 `Input.bills`。

当前没有能与登记目标精确对齐的已授权目录读取投影，也没有权威待审批、待处理事项或
最近上新分组的组合 API，所以本 DTO 不伪造最低报价、常用分组或待办。后续应在同一正式
会话及实例/范围权限锁下，复用独立目录只读投影；Vue 可直接连接以上两个 GET，并显示
口径、资料不足、更新时间和证据引用。新来源尚未接入时，低覆盖只建议人工复核；只有
可确认的财务证据才能给亏损建议；试测通过永远不转成线上健康结论，线上错误只能引用
同范围且未冲突/未过期的 #18 观察指标。所有建议都只读且要求人工处理。

### HTTP 与 PostgreSQL 合成验收

`apps/api-server/tests/finance.rs` 通过真实 API Router 完成登录取得 HttpOnly Cookie、
再执行同源 finance GET；测试库使用独立 schema 和合成用户、scope、来源、规则及账单，
完成后清理 schema。样本包含请求收入、缓存读、失败重试、成功尝试、完整覆盖集合与逐
尝试最终账单；路由应可回查 bill 证据并显示 known subtotal，但由于无原生封窗证据，
收入总额、成本总额、毛利仍为 null。测试覆盖默认关闭、缺 Cookie、Bearer 不被接受、
跨源拒绝、未登记目标、跨实例/无 grant 拒绝、grant 撤销后立即拒绝以及 no-store。
正式身份 Cookie/权限是在隔离 PostgreSQL 中实际校验，不使用本地模拟会话端口。

### 财务目标选择器（仅授权发现）

`GET /api/v1/finance/targets?limit=20&cursor=<opaque>` 为后续首页/详情选择目标；
默认 `limit=20`，允许规范十进制 `1` 至 `50`。只接受唯一的 `limit` 与 `cursor`，
拒绝未知、重复参数；查询总长最多 1024 字节。新游标语法为
`v2:<anchor-hex-or->:<skipped-count>`；anchor 只指向本页已展示的最后一个授权选择器，
`skipped-count` 是它之后本次已扫描并拒绝的登记候选数。没有已展示选择器时 anchor 为
`-`，只允许正数跳过数。旧格式 `v1:<lowercase-hex-utf8-selector>` 仍作为零跳过位置接受，
但不再由服务端生成。游标只表示位置，不是权限凭证；每页都会重新验证 Cookie、
当前 Read grant、目标绑定和全部来源 fence。越界/格式错误回 422，未认证回 401，
跨源/无权回 403，功能关闭回 503；响应均 `no-store`。

成功 DTO 为 `{ "items": [...], "next_cursor": "..." | null }`。每个 item 只含
`selector`、`instance_label`、`group_label`、`requested_model_label`、`purpose`、
`billing_unit`、`currency` 与 `comparison_window: { "start", "end" }`。没有金额、
价格规则、账户标识、账本来源名、fence 状态或凭据。结果来自服务端预登记；先按当前
可读实例过滤，再用与详情相同的身份/目标/来源锁逐个确认，缺少或撤销任一来源 fence 的
行不会占用返回页。单次最多扫描 50 个登记候选，极端无效登记下可能短页并返回续查
位置。继续位置不包含被拒绝的登记键；登记选择器不可变，因此按已展示 anchor 加拒绝行
计数续查可越过隐藏项而不暴露其标识。每次请求均重新检查授权。选择器 GET 只读，不刷新
会话 `last_seen_at`。

该接口只负责“当前可访问的已登记目标发现”，不是运营首页摘要。它不返回待办、最近
上新、常用分组、最低报价、覆盖、成本、毛利或线上健康判断。未来首页/目录与 Vue 应以
`selector` 精确联接现有详情/摘要合同，并继续使用正式会话、实例权限、账本 scope、
计费单位、币种和比较窗口；待办或最近上新只能由后续有权威来源的目录/API 提供，不应
由选择器或账本登记推测。

`apps/api-server/tests/finance.rs` 的 PostgreSQL 合成 HTTP 用例通过登录取得真实 Cookie，
验证默认关闭、同源 no-store、限制/游标错误、同名但不同实例标签、跨实例同名目标的
稳定分页、完整扫描隐藏候选后游标不含隐藏选择器且能续到后续授权目标、无 grant 候选
不挤占页面、缺失与撤销来源被隐藏、详情回归及读取不改
`last_seen_at`。这些证据证明隔离夹具中的授权选择合同，不证明生产账单来源或生产目录
数据已经接入。

分离验证步骤：先编译 `cargo test -p api-server --all-features --locked --no-run`；再在
带隔离 PostgreSQL 的 CI 中用 55 秒上限执行 workspace/all-features 测试。默认财务单元
测试不连数据库；all-features 才启用财务/API PostgreSQL 回归。因本机 D 盘剩余空间低于
1 GiB，本次没有启动本机数据库或重复大型构建，必须以推送的完整 SHA CI 作为数据库验收。

## 运营首页权威只读切片（本地候选，尚未运行 PostgreSQL 验收）

`GET /api/v1/operations/home?category_key=codex&model_key=<exact-model-key>`
只接受唯一的两个参数（总长 1024 字节，模型键 200 字节）；用途沿用目录人工确认的
`catalog_categories.key`，不从标签、显示名称或模型别名推导。币种与计费单位固定为
`CNY/token_reference`，不接受客户端身份、实例列表、任务正文或凭据引用。

响应 `schema_version=operations.home.v1` 包含 `as_of`、`pending_approvals`、
`saved_site_groups`、`recent_listing`。正式同源 Cookie 和 `no-store` 与现有路由一致；
缺失/失效会话返回 401，站点目录 Read 角色不足或跨源返回 403，参数错误 422。
合法目录读取者没有 ApproveBind 角色或当前实例 grant 时，首页保持 200，但待审批部分
明确为 `state=forbidden`；不是“没有待办”。服务/锁超时失败关闭，不返回部分成功正文。
所有领域读取在同一事务中，禁止每条记录新开事务；不写审批头、审计、收藏或
`access_sessions.last_seen_at`，不调用任何下游或提供者。

### 待复核权威与界限

`pending_approvals` 使用规则版本到实例的不可变 `intake_rule_scopes` 映射，当前
`RequestIdentity.instances(ApproveBind)` 取得并持有用户、会话、实例、grant 锁；不调用
会刷新活动的 `instance(ApproveBind)`。无需为候选额外授予同实例 Read/Configure。
随后持有规则共享 advisory 栅栏，复用 `approvals::passed_rule_job` 和 `facts` 的只读
复核：全部模拟试测证据、最新规则/方案/标签、目录资格、报价、目标 enabled/allow_bind
及稳定实例映射；再执行与审批一致的 `BindingRequest.validate()`，不能把只能构造但不
符合绑定契约的请求显示为待复核。事实锁序沿用审批的目标→目录，不能预先锁目录再
回头读取目标。用户/会话/授权、规则、任务/版本/范围、目标和目录的既有锁保持到提交。

审批头不加表级 SHARE 锁、不加行锁、不补建行。目录报价读取完成后、返回 DTO 前，
组合入口调用 `Pending::recheck_decisions_on`，仅对最多 50 个已授权合格任务 ID 做一次
普通批量 SELECT。事务为 READ COMMITTED：这条最终语句开始前已提交的决定必定剔除；
尚未提交或语句开始之后提交的决定可能仍显示，点击复核须再次使用正式审批当前校验。
顶层 `as_of` 是报价比较时点，不是审批决定截止时间；此处不提供未来不会被决定的保证。
独立审批头写入无需等待整个首页读事务结束。其他既有事实锁仍可能因真正共享的目标、
目录或权限变更而等待；等待超过 2 秒或总读取超过 8 秒失败关闭。

只从未决定的 rule 任务中按 job ID 的 C 排序扫描前 50 条，返回 `job_id`、`rule_id`、
`rule_version`、`instance_id`、`line_id`、`state=ready_to_review` 和
`provenance=simulated_rule_preflight`。这仅代表可打开复核，不代表同意接入或线上健康。
manual、未通过、已决定和无法匹配服务端行/快照的旧数据不返回；可证实过期、失格或
变更的任务被省略并反映在 `omitted`，原因固定为 `stale_ineligible_or_unresolved_omitted`。
没有安全映射的历史任务直接不进入此授权选择范围，不按名称猜实例。

这是有界扫描的待复核列表，不是全局待办计数或完备收件箱：`scanned` 是实际检查数量，
`truncated=true` 表示初次扫描存在第 51 条候选，不承诺返回时它仍未决定。
最终决定复核只删除、不补扫，保持原排序；新决定计入 `omitted`，因此返回可少于 50 条
甚至为空，同时保留原 `scanned/truncated`。不能把 `items.length` 渲染成精确待审批总数。
既有 preflight 要读取当前冲突规则全集，因此先在同一规则栅栏检查最多 128 条及 1 MiB；
超出时该部分 `state=unavailable,reason=preflight_rule_scope_exceeds_bound`，不以截断
规则作无冲突证明。遗留任务 payload 限每条 64 KiB；无法解析的安全省略。

### 收藏站点下分组的可比最低目录倍率

`saved_site_groups.selection=groups_under_saved_sites` 明确是当前操作者显式收藏的站点，
不是分组收藏、常用频率推测或全目录。单一分类键和精确模型键选择最多 200 条线路，
按 site/group/line 的 C 排序，持有收藏、站点、组、分类、线路、当前报价读锁。
当前收录、无待审、已授权、组与线路上架、分类启用才可进入比较。

所有报价使用顶层同一 `as_of`（数据库事务时间）；先 `QuoteInput.validate(as_of)` 再
`evaluate(as_of)`，排除未来 checked_at、未校验、缺有效期、过期、非 CNY/token_reference、
未就绪或与 Decimal 重算结果不相等的 rank key。名义 2、实付 1 CNY/额度 10 的结果是
0.2，不能回退到名义 2。相同 Decimal 结果按 line ID 决胜，不按字符串字典序比数字。

`minimum_comparable` 仅指此选择范围内合格的当前可比报价；可回查 site/group/line/quote
稳定 ID，并含 `effective_multiplier` 与 `checked_at`。`scanned/comparable/excluded`
暴露覆盖，`scope_complete` 只表示这次目录候选扫描未截断，不表示所有未知报价已变为可比。
存在未知/过期等资料仍在 excluded 中，绝不可声称它们没有更低价格。超过 200 条时
`truncated=true,scope_complete=false,minimum_comparable=null`，不会由前 200 个样本
宣称全收藏范围最低价。来源为 `catalog_current_quotes`；这是目录价格，不能填入财务实付、
覆盖、收入、成本、完整毛利或实际综合倍率。

`saved_site_groups.group_quotes` 是 `operations.home.v1` 的加法投影：
`{ items: [{ site_id, site_name, group_id, group_name, model_name, minimum_comparable }], truncated }`。
名称仅来自上述当前主体收藏、精确用途/模型和同一目录资格内的站点、组与线路；
未授权、未收录、待复核、组或线路未上架的名称不会返回。安全但没有可用当前报价的组
保留 `minimum_comparable=null`，不借用其他组的报价。非空值沿用原报价结构、Decimal
比较和线路 ID 并列兜底，站点/组 ID 与本记录一致，`checked_at` 不晚于请求 `as_of`。
完整扫描后按站点 ID、组 ID 稳定排序，最多返回 24 个唯一组；超过 24 组仅将该投影的
`truncated` 设为 true，已返回组仍使用完整扫描的最低值，原全局最低值和覆盖字段不变。
超过 200 条候选线路时该投影返回空 `items` 且 `truncated=true`，不暴露前缀组价格。
这不是结算证据，正式 API 不增加实付或实际综合倍率字段。相关 PostgreSQL 合同测试
仅做本机离线预编译；纯聚合测试可直接运行，不代表已完成数据库验收。

### 近期上新缺失的权威来源

无当前已验证来源时，`recent_listing` 继续返回 `state=unavailable`、
`reason=verified_first_publication_source_missing`、`provenance=catalog_listing_state_only`、
`historic_coverage=unknown`。空 items 配合 unavailable 明确表示无可信来源，不代表真实零数量。

核对当前合法写入路径：`Catalog::insert_group`/`insert_line` 在新建目录项时接受 listed，
重复上游键的冲突分支仅复用身份；`Catalog::set_line_state` 按组版本改变线路与分组 listed；
受 postgres-integration/isolated-fixture 限制的测试夹具和 `m2-seed` 也通过这些方法创建
已上架样本，不能充当生产首发证据。目录 HTTP 测试装配的组/线路创建路由仍属测试端口。
发现导入保存站点/来源快照，分类确认修改分类/标签；报价、收藏各有独立时间，它们都不
记录“这个分组首次正式发布”。SQL 默认 listed=false 也不构成首发时间。

后续应由目录所有实际 listing 写入路径在同一提交追加 publication 事件：稳定 site/group
身份、来源及来源稳定事件键、授权/验证口径、发生时间与记录时间、之前/之后状态、发布
代数及前一事件引用。首次有来源证明的 false→true 只能标记 verified publication；
只有权威历史证明是首次发布才标记 first_publication。旧数据已 listed=true 仍保持
first_publication unknown；重新上架记录 relist 并递增发布代数，不能覆盖首次证明。
外部来源还须验证范围与重复/冲突事件。以下发布账本切片追加迁移，不回填历史，不提供 HTTP 登记写接口。

### 验证边界

新增 `operations_home_cookie_authority_prices_pending_and_unknown_recency` 使用独立 schema
及虚构数据、实际登录 Cookie，检查角色/实例授权、决定与陈旧任务过滤、只读指纹、
精确分类/模型/CNY/token_reference、1:10 Decimal 折算、过期/未来/不可比/rank 错误排除、
收藏移除及 unavailable 首发来源。它随 all-features 离线编译，本任务禁止启动本地
PostgreSQL且禁止 push，因此此处不声称数据库断言已经执行；需要接收方在既有隔离
PostgreSQL CI 中运行并审查。纯参数单元测试可本机执行。没有前端或首页设计变更，
真实账单与原生封窗来源仍为 #19 的独立未完成验收项。

本地验证记录：`cargo test --workspace --all-features --locked --offline -j2 --no-run`
成功，包含新 PostgreSQL 合同测试的可执行文件；单独 api-server/all-features 编译曾暴露
既有 discovery fixture feature 未传递问题，采用工作区 all-features 统一 feature 后编译
成功，未为此改工作流或依赖。`cargo clippy -p api-server --lib --test operations_home
--all-features --locked --offline -j2 -- -D warnings` 与格式检查通过。
分离执行（每次 55 秒硬超时）的
`operations_home::tests::home_scope_requires_one_exact_category_and_model` 和既有
`domain::tests::exact_decimal_and_no_double_conversion` 各 1 项通过。
新 PostgreSQL 合同测试本机未执行；本候选只做一个本地提交，不推送、不触发远端 CI。

### 审批头并发读取复核（本地后续修复）

既有 `operations_home_cookie_authority_prices_pending_and_unknown_recency` 进一步覆盖：

- `independent_approval_write_does_not_block_home`：独立连接完成一个虚构审批头 UPDATE
  后通过 oneshot 屏障通知读方；写事务直到首页请求返回才释放。读方 1.5 秒硬超时，
  写方持锁等待最多 5 秒，验证已有决定不返回、独立合格任务仍返回且只读指纹不变。
  旧表级 SHARE 锁会等待写方并使这个断言失败；本地禁止数据库，未声称实际运行红绿测试。
- `final_decision_snapshot_omits_newly_committed_job`：同一 READ COMMITTED 读取事务先生成
  shortlist，另一连接提交其中任务的决定，然后最终批量复核将它排除；不依赖休眠。
- 250 字节合法任务 ID 的历史夹具：事实可构造，但加 `approval-` 前缀的 request_id 超过
  绑定契约 256 字节限制，必须省略；不修改审批写路径或 BindingRequest 契约。

此轮 PostgreSQL 合同仍只离线编译，不在本机启动数据库，也不推送触发 CI。

本轮实际检查：`cargo fmt --all -- --check`、`git diff --check`、
`cargo test --workspace --all-features --locked --offline -j2 --no-run` 以及
`cargo clippy -p api-server --lib --test operations_home --all-features --locked --offline
-j2 -- -D warnings` 均通过。编译产物中包含完整 PostgreSQL `operations_home` 目标。
编译后以每个进程 55 秒硬超时分别执行
`operations_home::tests::home_scope_requires_one_exact_category_and_model` 和
`approvals::tests::only_complete_simulated_rule_evidence_can_be_approved`，各 1 项通过。
数据库并发、HTTP Cookie 和最终快照断言未执行；仍需获准的隔离 PostgreSQL 环境验证。

### 发布事件账本与首页接线（202612070219）

目录为状态写入所有者。新增迁移在 `catalog_groups` 的 INSERT/上市状态 UPDATE 后同事务
追加 `catalog_publication_events`；事件保存准确 site/group、原分组版本、前后 listed、
顺序、发布代数、前驱及数据库记录时间，不保存提示词、响应、账号、密钥或原始证明。
目录新建未上架仅记 tracking_started，新建已上架记 legacy_state；迁移前对象第一次变化
先追加旧状态锚点，绝不把其记录时间当首发时间。复用历史 ID 的重建追加 legacy_state，
旧证明不再进入当前投影。UPDATE/DELETE 触发器拒绝改写所有事件、证明及来源授权历史。
`set_line_state` 保留原权限及版本条件，站点共享锁→分组更新锁→线路更新；并发使用同一
分组版本的实际状态转换只有一个成功，状态与事件一起提交或回滚，无全局锁。

合法写路径已核对：insert_group 创建组、set_line_state 改组状态；insert_line 仅改线路，
报价/收藏/分类不生成分组发布事件。隔离迁移 Draft::Group 创建未上架组，其回滚删除组
不删除审计链；发现导入只更新站点和来源快照。m2-seed 及测试通过相同目录方法写入的
上市数据只生成未验证状态链，不成为首发证明。本机未运行 seed 或真实导入。

`Catalog::publication_source` 和 `attest_publication` 是内部服务端端口，不是 HTTP 路由。
无 RequestIdentity 默认拒绝；每次在同一事务重新核验管理员、当前会话，按站点→分组
锁序冻结准确身份。source 需要独立 `PublicationAuthority.authorize_source_version(scope,next)`；证明需要
`verify(scope,fact,claim)`，内建 DenyPublicationAuthority 全拒绝。实现者须由受信服务端
装配，核验确切来源、分组、事件转换和发生时间，不能回显客户端布尔值或取名称猜身份。
本版本提供宿主固定公钥的离线验真器，但没有已接入的真实发布者、发布者历史或来源登记流程，正式首页仍通常 unavailable。
后续如果添加 HTTP 装配必须使用现有同源 Cookie 和写操作授权；不得暴露这些 Rust 参数
为未经验证的请求 DTO。同步验真端口不得在持锁期间做网络调用。

**离线原生发布者签名 v1（未安装真实来源）**

`publication::signed::PinnedPublisher::install` 只由受信宿主安装已批准的32字节
Ed25519公开密钥，固定准确 site_id/group_id/namespace 和独立 `OriginPermission`。
不提供文件、URL、签名包中的公钥发现、面板开关、HTTP 路由或自动信任登记；默认
`DenyPublicationAuthority` 不变。安装不是权限授予，实际写入仍经过上述当前管理员、
会话、分组和来源代数事务。`EventsOnly` 允许普通可信发布；只有独立安装的
`CompleteHistory` 加已追踪起点、第一代 false→true 及签名的完整起源声明才可能首发。
旧历史、legacy_state、重上架不能用完整起源布尔值升级为首发，普通可信转换仍可证明。
签名证明字节完整性及已固定签名者，**不证明签名者说的事实真实**；原生签名者的真实
权限、完整起源历史、生产签名和接线仍须独立取得，管理员、seed、导入、站名与本机
时间均不能替代。生产默认未配置，不声称近期发布首页已实跑。

规范字节不是 JSON：固定域前缀以 NUL 结尾；文本为 u32 大端字节长度接 UTF-8 原字节
（不 trim、不 Unicode 规范化，每字段至多256字节）；代数和 Unix 微秒时间为 i64
大端；布尔为0/1一字节；可选前驱为存在标记接文本。总长度上限4096字节，签名
恰64字节，时间不接受亚微秒截断。编码顺序如下，签名方可用公开消息构造方法生成
待签字节，再由原生可信发布者离线签署：

- 密钥摘要：`api-manger/catalog/publisher-key/v1\0`、site、group、namespace、
  是否允许完整历史、公开密钥原始32字节；SHA-256小写十六进制作为准确 authority_digest。
  独立起源许可或固定对象变化也改变摘要，不是裸公钥的通用指纹。
- 来源授权：`api-manger/catalog/source-authorize/v1\0`、site、group、namespace、
  authority_digest、**预期下一来源代数**、true。`source_message(next)` 与
  `source_authority(next,signature)` 只供 `publication_source`；撤权不需要发布者签名，
  重授权必须新代数签名。旧实现的默认版本回调委托原 authorize_source，保持现有
  合成端口兼容；签名实现的无版本回调拒绝。
- 发布声明：`api-manger/catalog/publication-attest/v1\0`、同一四项 scope、当前来源代数、
  fact.site、fact.group、event_id、group_version、发布 generation、before、after、
  predecessor_kind、可选 predecessor、数据库 recorded_at 微秒、claim.event_id、
  operation_digest、evidence_digest、occurred_at 微秒、complete_from_origin。
  `publication_message(fact,claim)` 与 `publication_authority(signature)` 仅验发布用途；
  事实必须来自准确数据库不可变事件，持锁验真时重新构造，不接受包内事实替代数据库。

验证使用已锁定 ring 0.17.14 Ed25519，额外拒绝非规范压缩点和小阶公钥/R；ring 校验
曲线方程与规范 S。来源与发布域以及内存用途双重隔离，不能交叉使用签名；错误身份、
代数、时间、前驱、摘要、状态或签名均拒绝。签名只保留本次内存副本，不序列化、不落库；
库内仍只有原有脱敏摘要和审计链，无正文、原始签名或私钥。验真无网络访问。现有来源
authority_digest 固定条件不支持原地换钥或升级起源许可；本片不增加轮换或恢复旁路。

无数据库测试使用独立合成 Ed25519 私钥真正签名，覆盖全部声明字段篡改、错误密钥、
跨 scope/用途/代数、完整起源越权、legacy、非转换、非规范点/S及编码精度/边界。
既有 `publication_durable_first_legacy_relist_conflicts_permissions_and_rollback`
追加同一验真器经真实服务端端口的登记、声明、重复、篡改零写入、撤权/重授权旧签名
拒绝。该 PostgreSQL 目标在此交付仅离线编译并列名，未连接数据库，不能计为数据库通过。

来源以准确 group/site 固定，版本条件更新并保留 actor/version/authority_digest 历史；
撤权和验真共享分组事务栅栏。重授权递增版本，不复活旧版本证明。证明只引用 sha256
格式脱敏摘要（64 个小写十六进制字符）；每来源操作摘要唯一、事件唯一，完全相同的
持久决策字段可重放，不同内容/事件/来源版本冲突不覆盖。发生时间须为 PostgreSQL
微秒精度且不晚于数据库当前时刻，记录时间由数据库产生；发生时间由 verifier 负责
证明，不能从本地观察日期拟合。新建未上市起点加第一次 false→true **仍不够**，仅当
验真端口确认 complete_from_origin（发布者起源全程无缺口）才标 first_publication；
其他第一次可信转换为 verified_publication。后续已追踪 unlisted→listed 标 relist；
旧上市但此前从未追踪的历史首发仍 unknown。目录价格与发布、账单结算完全独立。

同源 Cookie `GET /api/v1/operations/home?category_key=<exact>&model_key=<exact>` 保持
401/403/no-store 及原权限。`recent_listing` 新字段为：

- `selection=groups_under_saved_sites`、精确 category_key/model_key、window_start/window_end、
  as_of；窗口固定为同一 as_of 前 30 天（两端包含）。当前操作者收藏、分类启用、精确模型
  决定选择范围；不接收任意主体。当前站点/分类/组/线路及来源许可保持读取锁。
- `scope_limit=200`、`scanned`、`authorized_sources`、`without_window_proof`、scope_complete；
  C 排序最多选 201 个组以判断截断，只检查前 200 个，每组最多一个窗口内最近已验真事件。
  scope_complete 仅指选定目录前缀未截断，不表示历史来源完整；无证明、未授权或超长
  身份不会伪造记录，historic_coverage 永远 unknown。
- `limit=20`、`truncated`、`items`：按发生时间降序、event_id 同时刻排序，最多 20 项；
  超过组范围或输出范围都明确 truncated，不声称全局最近列表或精确数量，没有隐含翻页。
- 每项仅 site_id/group_id/event_id/source/classification/occurred_at/recorded_at/generation/
  predecessor/evidence_digest/currently_available。稳定 ID 可接目录钻取；当前收录、无待审、
  授权、组及模型线路均上市才 available。下架历史证明仍可见但标 false，绝不表示可调用。

无当前来源保持旧 state/reason/provenance/historic_coverage 值且 items 为空；有来源但窗口
无证明为 available 加空列表和缺证明计数，不代表历史上从未发布。新的 available 表示
证据读取端口可用；classification 必须分别展示，verified_publication/relist 不可改标
首次上新。前端 Vue 接入另办；无价格、毛利、覆盖推断或自动运营动作。

新增 PostgreSQL 合同 `publication_durable_first_legacy_relist_conflicts_permissions_and_rollback`
使用虚构站点及独立 schema，覆盖空库重复迁移、旧27份升级重复、首发与旧组未知、重新上市、
相同版本并发转换、重复证明并发、异内容/选择性操作冲突、回滚/不可变、无身份/验真/权限、
来源撤销重授权不复活、收藏范围及重建服务后仍可读。现有 operations_home Cookie 合同保留
旧 unavailable 断言并增加窗口、选择范围和无推测条目断言。受任务限制这些 PG 合同只编译。
迁移清单纯函数同步到28份/202612070219，保留每份校验和、成功状态、知识和账本门禁，并
追加缺失或漂移070219必拒绝的窄回归；原27份SQL不改。

本轮离线检查：`cargo fmt --all -- --check`、`git diff --check`、
`cargo test --workspace --all-features --locked --offline -j2 --no-run`、
`cargo clippy --workspace --all-features --all-targets --locked --offline -j2 -- -D warnings`
通过。编译完成后分别运行 publication 首发分类单测、migration-apply 的3项精确清单合同、
operations_home 精确参数单测，共5项通过；每次进程55秒硬超时。27份历史迁移逐项 blob
校验一致。PostgreSQL、新触发器实际执行、Cookie数据库路径和并发数据库断言仅编译，
本轮不运行数据库、不推送或触发托管验收，不能据此宣称 #19 已完成。


### 精确原生账单封窗（202612070222）

`finance_http::load_target` 在既有 resolve 当前读许可之后、同一事务内查验持久原生封窗。
没有封窗、来源撤销、输入变化或过期时保持部分覆盖及已知小计；原账本刷新水位本身不
提升完整性。`HomeReader` 仍独立调用既有 reconcile：缺失败重试、缺逐尝试覆盖、未匹配、
争议或非最终账单、预计费都不能产出全额实付或毛利。封窗只证明选定记录集合的完整性，
不替代金额/逐尝试结算判断；预计金额、阈值和比较算法未改。Synthetic 登记/账本不能
取得此原生封窗。测试全部自造数据，Observed 类型测试不表示取得真实生产账单。

**可信装配合同。** 新内部 `ClosureWriter(pool, Option<Arc<dyn NativeStatementVerifier>>)`
默认 None，直接返回 Disabled，不存在生产 verifier 或新 HTTP 写路由。显式安装的
适配器必须核验已获许可的原生声明签署者、稳定完整声明身份/证据摘要、每个精确
命名空间及上下游侧、确切登记版本与结算范围、完整逐记录枚举及原生合法空侧声明。
不能接受客户端 complete、数量相等、SQL MAX/水位、时间戳、合计账单/聚合、NewAPI-Mao
#446 或一个来源替其它来源作证。同步 verify 不做网络调用；原生正文可在安全边界外
读取验证，但数据库只保留稳定摘要、verifier ID、操作者、到期时间及受限证明结构。
`prepare` 生成数据库材料不表示已验真，不能作为原生声明来源；示例测试 verifier 只
允许隔离测试，不得装入生产。生产适配器及有授权的真实账单完整来源仍是未完成项。

**离线逐来源 Ed25519 验真器 v1（尚无生产来源接线）。**
`closure::signed::PinnedSources` 只允许受信宿主安装其独立批准的确切 target_key、完整
`observed` finance_read_targets 登记规范摘要（含 registration_revision、实例/账本、
渠道、组、请求/上游模型、绑定代数、purpose、计费单位/币种、账期和计费/换算规则），
以及每个精确 source namespace + side 的不同固定公钥和独立空侧许可。签名/回执内不能
带入公钥、目标、登记选择或空侧授权来改变信任。每个当前来源恰好对应一份签名，来源总数
沿用2至8；拒绝额外、重复、未知schema、缺失、同名跨侧、未知登记及任何错scope/签名。
资料登记本身不是供应商的商业许可或来源授权证明；公钥必须来自宿主外部认可的信任决策。

版本域消息为 `api-manger/finance/native-source-signature/v1\0`，后续字段固定顺序：
每个文本以 u32 大端 UTF-8字节长度和内容编码；登记以递归排序键的规范 JSON SHA-256摘要；
随后是 target_key、登记摘要、当前完整材料 snapshot_digest、seal_key、i64大端 expires_at、
命名空间、侧标记（downstream=0/upstream=1）、u64大端来源逐记录数、该来源 records_digest、
声明身份摘要、声明证据摘要及范围标记（CompleteRecords=0/ExplicitlyEmpty=1）。消息上限
2048字节；公钥固定32字节，签名固定64字节。每个来源独立 Ed25519 签名，不可把一侧签名
复用到另一侧。曲线方程、规范S标量和签名方程由锁定 ring 0.17.14 执行；边界另拒绝
非规范压缩点及小阶公钥/R。声明身份/证据摘要及记录/范围经签名绑定；签名正文不持久化。验签同时检查
来源键集合与 Material 一致，重算有界材料中的逐来源记录数及摘要，固定登记摘要、目标、
快照及 seal_key/过期时间；实际封窗继续执行既有数据库来源 fence 和验证后数据库时间/会话
复核。业务从原生来源读取完整账单的权限和真实内容真实性仍须供方/宿主独立保证，签名仅
证明由已固定密钥签署这些字节，不等于供应商许可或完整导出的现实证据。空侧只有宿主独立
预先批准该确切来源可空，且该源对空集单独签名后才能成立；漏报/聚合或零计数不能代替。

纯合成 Ed25519 测试分别由两个不同密钥签名，覆盖逐来源完整与空侧、错误公钥、缺/多/重
签名、schema、scope、登记版本/模型/币种/窗口/代数、seal_key/时效、源/侧/摘要/extent
篡改及空侧许可。既有
`native_closure_schema_replay_scope_epoch_empty_and_late_records` 的正向封窗改用双来源实际
Ed25519 合成签名器，保留其 Cookie、schema、范围、并发重放、撤权和迟到数据场景；该 PG
目标本任务仅编译并列名，未连接数据库。正式 `ClosureWriter(pool,None)` 仍关闭，生产账单源、
可信公钥安装/轮换流程和真实逐尝试对账未接入；不能声称实际全额、毛利或 #19 完成。


**原子绑定。** 内部写入要求当前正式管理员和精确访问实例 Read + Configure 授权，固定用户→会话→
实例→授权→登记→来源 fence；当前读取沿用已有 Read，不增加读权限。封窗与当前读取
持有登记/来源 SHARE，摄取和撤销取得相同 fence 的更新锁。新增来源 BEFORE INSERT
取得目标更新锁，不能在读/封窗事务内插入未计算的必需来源。来源 fence 每次 UPDATE
递增 closure_epoch，禁止 DELETE 后重建，撤销再授权也不能复活旧封窗。原登记不可变
规则保持；精确摘要还绑定整个登记 JSON，包括 target_key、registration_revision、
访问实例、账本实例、channel/group、请求/上游模型、绑定代数、purpose、unit、currency、
[start,end)、规则/汇率/阈值和 max_age_seconds，不能跨选择器复用。

**规范记录。** 最多8个精确(source,side)且上下游都必须登记；按来源/稳定事件键 C 排序
读取整个精确范围，最多5000条、单条32KiB/总payload2MiB，超限不能截断封全。比较每条
已验证授权批次的 observed 事件、稳定含侧记录键、发生时间、种类、作用域和全部结构化
payload；分来源/侧计算 SHA-256，并对登记/来源集/fence世代/记录集计算带版本域的
snapshot_digest。对象键递归排序，数组保持领域顺序，禁止浮点金额；登记 numeric 阈值
使用数据库精确十进制文本。0与null不同。不可变事件仅允许摄取无变化重放 UPDATE，
更正必须追加新事件，因此迟到账单/更正必定改变摘要并使旧封窗失效。

**声明及幂等。** SealProof 只存 seal_key、snapshot_digest、expires_at、逐来源声明。
每项 SourceSet 的 namespace/side/records_digest/record_count 必须逐项与数据库完全
相等，并具独立的稳定 statement_identity_digest / statement_evidence_digest；每个摘要
是64位小写十六进制。空集合要求 ExplicitlyEmpty，非空必须 CompleteRecords，不能由
零计数自动生成空账单证明。声明身份不能在多个必需侧重复冒用，全部原生完整性仍必须
经过 verifier。到期时间须晚于数据库当前时间、不超过登记 max_age，窗口必须已结束；
读时再次比较时效和完整摘要。相同target/seal_key、verifier及证明重放幂等，不同内容
冲突不覆盖；账本和封窗历史不回写。数据库封窗没有重放恢复旁路，过期需新的真实声明。

**读取与 DTO。** 正式同源 Cookie GET 路径及 no-store/错误码不改；每次 resolve 后读取
账本与封窗都在同一短事务，4秒statement/2秒内部写锁等待，禁止网络请求。load_target
仅将经证明的 scope_complete 交既有 project，再通过原有新鲜度和水位必要条件；水位
仍不构成充分条件。DTO 无新金额口径，known_amount 始终保留；完整原生集合仍可能因
reconcile 发现争议而 scope_complete=true 但总成本/毛利为null。合法零值可以为0，
零收入毛利率仍为null。真正没有请求时保持原 NoRecords/report=null，不伪造零利润。
证明可由(target_key,seal_key)在内部审计查询回查，不向浏览器暴露完整来源声明。

**验证范围。** 新 `native_closure_schema_replay_scope_epoch_empty_and_late_records` 覆盖
真实schema迁移升级重复、默认拒绝、精确来源和合法空侧、并发重放/异内容冲突、不同用途/
窗口/来源、迟到事件、来源撤销重授权、无权读取及不可变历史。既有 finance Cookie 测试
新增 `cookie_native_window_seal_unlocks_only_reconciled_totals_and_invalidates_late_bill`：
无封窗部分→确切账单实付4/收入3/利润-1（包含失败重试和缓存）→迟到争议封窗失效，
重新证明完整记录后仍无实付总额；显式空上游合法0及权限撤销也有断言。
纯函数测试覆盖规范摘要、浮点拒绝、0不同于未知、缺源/错摘要/重复声明身份/过期/未结束
窗口及空侧门禁；原财务对账测试保持。新PG目标由既有 Backend matrix.finance 的
`-p api-manger-finance --all-features` 自动选中，Cookie目标由 operations-http 的
`--test finance` 选中；本轮不改workflow、不触发托管CI，PG仅编译/list，不执行。

本轮本地实测：工作区 `cargo test --workspace --all-features --locked --offline -j2 --no-run`
及 `cargo clippy --workspace --all-features --all-targets --locked --offline -j2 -- -D warnings`
通过。编译后分离执行finance纯测试16项、reconciliation16项、migration-apply精确清单
合同6项，共38项通过，每个进程55秒硬超时；新closure_postgres和finance Cookie二进制
仅 `--list`，没有连接数据库或运行新PG断言。首次finance lib全选误包含既有PG门禁测试，
它在要求DATABASE_URL处失败、连接前退出；随后明确skip该项执行纯测试，未重跑数据库。
首轮新PG编译因旧TrustedBillSource不是Sync而失败，测试改为既有LocalSet装配后通过，
没有改变生产来源trait。格式/差异检查通过，30份历史迁移blob原样保留。


### 封窗写权限与验真结束后的时效栅栏

`prepare` 保持原管理员+Read预备许可；正式Cookie读取的既有Read和DTO均不变。
`ClosureWriter::seal` 必须在同一事务同时持有精确实例的Read和Configure当前许可：
管理员角色本身不能代替Configure，其他实例Configure也不能授权。使用只加锁的
`RequestIdentity.instances(Configure)`，不调用会刷新活动的`instance(Configure)`。
缺许可在调用任何verifier方法之前返回Denied，封窗、账本、审计和会话活动均不变化。
撤Configure后不能写新封窗，但Read仍可读取已有有效证据；恢复精确Configure才可继续写。

先按数据库时钟验证输入，再同步离线验真。验真完成后重新核验当前会话，并读取新的
`clock_timestamp()`（不是事务起点时间）重复验证有效期；此时`expires_at <= now`即拒绝。
INSERT自身再以数据库当前时刻作`expires_at > now`条件，防止后检查与写语句之间越界；
零行写入必须重新检查时效，幂等重放也要求未过期。INSERT的WHERE选入后仍可能等待，
222的sealed_at默认值不约束expires_at，因此成功插入与已存在的同内容重放必须在汇合后、
所有INSERT/重放查询返回后，再使用原事务已持有的用户/会话锁调用同一Cookie的
`RequestIdentity.lock`（不调用activity、不续期），要求仍是同一actor且为管理员，然后
单独读取数据库实际`clock_timestamp()`并复核原证明；恰好到期或越期均返回Invalid并回滚，
会话或管理员/actor失效返回Denied。不重复验签或装配来源，不扩展目标/权限/锁范围，
原登记、来源世代和Read+Configure栅栏保持。最后的数据库时效判定点是此新查询取得的
时刻；其后只做内存判定和COMMIT，不承诺任意OS调度、提交等待或响应抵达时仍未到期，
当前读取仍须重新检查时效。没有网络、额外时间配置、公开测试时钟或新的许可/路由/迁移；
222及全部历史SQL原字节保留。

INSERT返回后期限回归：`final_commit_boundary_rejects_exact_expiry_actor_change_and_non_admin`
在无数据库条件下覆盖到期前/恰好到期/晚于到期，以及actor改变和非管理员拒绝。
既有`native_closure_schema_replay_scope_epoch_empty_and_late_records`内的专用小夹具只在
合成schema临时创建AFTER INSERT触发器，对两个测试seal_key等待另一事务持有的advisory
锁；通过`pg_blocking_pids(writer_pid)`确认已进入INSERT行后的等待，并再次确认释放前仍
受同一事务阻塞。有效期内释放可提交；数据库实际时间达到expires_at后才释放则须拒绝、
无对应seal行且会话/审计/账本指纹不变；既有成功回执过期后重放也拒绝。轮询有界，休眠
仅让出执行，不作为阻塞或到期证据，保留生产2秒锁超时；该夹具不写入迁移，schema结束
时删除，不在生产安装。验签计数断言确认两个进入INSERT的场景均只验一次，过期重放在
前置门禁拒绝且零次验签。此次PG测试仅离线预编译/精确列名，正文执行0次，尚无数据库
红绿证据；真实受许可逐尝试账单、公钥登记和可信正式装配仍缺失，不构成#19签收。

新增私有`verify_at_persistence_boundary`顺序测试以局部原子时钟模拟验真返回前推进
时间，覆盖到期前1秒/恰好到期/晚1秒：有效输入若验真结束后过期，后续持久化步骤调用
计数必须为0，无睡眠或全局时钟替换。真实PG合同扩展Read-only管理员可prepare/read但
不能seal、verifier零调用及无写指纹、其他实例Configure无效、精确许可成功、撤许可
仍可读；Cookie完整金额测试只增加精确写授权，并验证撤Configure不影响现有金额读取。
PG相关断言只编译/list，不能将无数据库单测当作真实数据库红绿执行证据。

本轮检查：`cargo fmt --all -- --check`、`git diff --check`、
`cargo test --workspace --all-features --locked --offline -j2 --no-run`通过；focused Clippy为
`cargo clippy -p api-manger-finance --all-features --all-targets --locked --offline -j2 -- -D warnings`
及`cargo clippy -p api-server --all-features --features api-manger-discovery/postgres-integration
--test finance --locked --offline -j2 -- -D warnings`，均通过。编译后分离执行3项closure
纯测试和16项reconciliation测试，共19项通过，每个进程55秒硬超时。新到期边界测试为
`verifier_completion_must_precede_fresh_persistence_clock`；closure_postgres和finance Cookie
正文只编译/list，未运行数据库红绿；所有31份迁移（含222）blob与父提交完全一致。


### 财务详情的本地线上观察对读（226，独立候选）

本片只把已有 #18 PostgreSQL 观察接到财务详情，不增加采集/生产控制/账单来源或真实
完整覆盖。保留原 Cookie、Read、401/403、财务 DTO 外形与全部金额口径。没有关联时
`traffic=null`；新增 `finance_traffic_observation_links` 默认空且 enabled=false，无HTTP
写入。仅可信安装边界能登记财务target/revision、流量target/revision、224服务许可ID/
版本。关联范围不可修改，启停必须逐次推进link_revision；重绑应使用新的正式财务登记。
本分支追加226，共34份，原33份SQL不动，不含并行225；组合时清单由Home负责人同步。

精确合同按锁定的两份当前登记验证，避免重复保存维度：访问实例ID相等、账本实例字符串、
渠道原文必须等于流量channel_id的规范十进制字符串（7不能匹配07/channel-7）、组码、
原始请求模型、上游模型、绑定代数均完全相同。财务purpose、单位、币种和[start,end)
由不可变财务登记及revision绑定，流量source/bucket/age由当前traffic登记revision及
224服务授权的exact JSON共同绑定；不能按展示名、同名实例、最新行或近似模型推测。
一个财务target最多一个关联；没有模型试测正式关联，本路径trial_passed固定false。

同一短事务先完成财务用户→会话→实例/Read→登记/来源fence，再锁关联→224服务父许可→
精确服务子项→已授权同实例当前流量登记→traffic_observation_fences。同实例检查在
调用正式traffic resolve之前完成，不能借另一个实例的财务授权读观察；服务许可独立于
财务来源fence。采集服务先锁父许可、再用共享实例/登记锁，读取不升级这些共享锁；服务
撤销/重配争用相同父行。等待后查询clock_timestamp检查enabled/版本/期限，观察查询后
再次检查期限。只读用savepoint局限可选观察的语句/锁错误，回滚可选段后仍保留财务明细；
若总事务超时/连接失效，则遵循原整体失败上限，不承诺部分数据一定返回。无网络、凭据
解密、会话activity、审计、任务、价格、控制或采集写入。

`read_exact_window_on` 与历史分页共用HistoryRegistration校验、相同scope hash和view
行codec；只查询确切target/scope/generation/start/end，最多5行用于识别最多4个变体的
越限，单行SQL既有64KiB上限。读取保留期14天和evicted边界；未观测/已淘汰/未授权/
范围漂移/窗口不合法/越限均留空。历史分页ceiling快照与原路由未改。财务只接受一个
有metrics的精确观察，多个变体即使看起来相似也留空，绝不选最后一条或相加压掉冲突。
单行conflicting、未知来源/时间、覆盖不足/刷盘错误等标为观察复核；late或Stale标为陈旧，
不生成“当前线上错误”建议。未来接收时间/错误计数关系/metrics自身窗口不符留空。
观察与整个财务详情使用同一as_of，避免新样本晚于详情时点导致财务投影失败。

沿用`traffic.observation`：只有请求尝试/上游调用/状态样本/失败/429计数、准确窗口、
received_at、stale/conflicting与可回查Evidence。Evidence.source以`traffic-observation:`
命名并附当前source_ref，record_id为`observation-<全局行ID>`；它不进入财务账单namespaces
或详情顶层账单evidence集合，不能用作金额凭证。完整标记始终`complete=false`、
`stable_sample=false`、`suitability=aggregate_only`。新鲜、无矛盾且有429/失败时才给
ReviewOnlineErrors，否则可给ReviewObservation；建议仅人工复核，不自动调度/停用。
缓存用量、收费、利润、封窗、目录最低价与试测结果均不由它产生。

合成Cookie合同`cookie_finance_exact_traffic_observation_is_independently_authorized_and_never_settlement`
覆盖默认无映射/未启用、正式Read与独立服务授权、精确窗口429建议、非可信服务登记、
异实例同名/数值近似/错代数/邻窗/无metrics/重复矛盾/登记版本漂移/撤权再授权不复活、
无写指纹；在封窗前后分别比较完整财务report与账单evidence不变。该测试在既有finance
PG目标中，正文仅预编译/list；没有运行托管CI或本地数据库。纯投影测试验证独立观察
不改变报告、试测不推断；精确维度与多行/未知/迟到样本也有纯合同。生产真实关联、
真实采集/#446、逐尝试账单及最终隔离验收仍未完成，这一接口不构成 #19 签收。

本轮本机证据：`cargo fmt --all -- --check`、`git diff --check`、
`cargo test --workspace --all-features --locked --offline -j2 --no-run` 和
`cargo clippy --workspace --all-features --all-targets --locked --offline -j2 -- -D warnings`
通过。编译后各进程55秒硬上限分离执行财务纯合同18项（显式排除既有PG门禁用例）、API
观察比较2项、固定协议自造解码1项、traffic-store纯门禁2项、精确迁移合同9项，共32项通过。
finance测试二进制仅列举PG用例，未执行新增Cookie/SQL/迁移断言；未启动或触发任何服务。
父提交33份SQL blob逐项一致、无225、追加226共34份；不变更依赖锁或任何工作流。


### 财务读取披露前的当前会话复核

三个正式同源Cookie GET（`/api/v1/finance/targets`、`/api/v1/finance/targets/{target}`、
`/api/v1/finance/home`）在原事务提交前复核原Cookie。selector在登记/来源fence及分页
组装后调用`RequestIdentity.lock`；详情/批量首页通过必实现的
`TrustedHomePorts::confirm_current`在全部resolve、快照、封窗/可选观察读取、核算及证据
去重后调用同一身份校验。正式FinancePorts（含既有隔离能力构造）复用原RequestIdentity
和数据库`clock_timestamp()`，不重新选择目标、重做授权范围或续期last_seen；用户/会话
锁在同一事务中已持有，原实例Read、来源授权、排序、synthetic/observed与金额资格不变。
自然到期不能靠行锁阻止，因此初始校验成功不代表可披露最终数据。最终Unauthenticated
仍映射401和`no-store`，只返回既有通用finance_unavailable错误，不披露selector、账单、
聚合或Evidence。既有缺许可403、禁用503、非法输入422及空selector成功语义保持。

新端口无默认实现：漏接时编译失败，不能默认放行。仓内仅有生产FinancePorts、无连接
早退测试Never及旧隔离许可Ports三个实现；Never的最终方法同样panic以证明早退不调用，
旧测试Ports明确复核其合成许可，并增加最终拒绝时detail/home均不能返回投影的断言。
不增加配置、TTL、HTTP写入、会话活动或审计写入，也不接任何真实账单/咨询来源。

最终判定覆盖核算及投影构建耗时；Axum JSON序列化发生在返回领域值和提交之后，COMMIT、
JSON序列化、OS调度和网络返包与最后数据库判定之间仍可能跨期。本合同只保证在披露前
事务内的最后判定点会话当前有效，不声称覆盖任意后续时间间隙或提供撤回已发送响应。

`finance`隔离PG目标新增
`cookie_finance_selector_detail_and_home_reject_session_expired_during_fence_read`：真实Cookie
先成功读取，再老化同一会话，在精确来源fence的行锁等待期间以pg_blocking_pids及实际SQL
确认已通过初始身份且阻塞，按数据库会话期限释放。每路由都有期限内相同锁等待成功对照；
批量首页使用不同来源，阻塞最后一个目标；selector游标只选择最后一个目标且无后续可见
lookahead，避免后续resolve旧校验误充最终门禁。跨期必须
准确401和既有错误JSON，不能把403/503或超时当成功；成功/拒绝都核对会话、审计、账本
和seal无写指纹，金额/Evidence不变；另含未登记拒绝、无Cookie及无可读目标空结果。
该PG测试本机仅预编译和列名，正文执行0次，尚无数据库红绿证据；不据此签收#19。
