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
`TrafficObservation`，不拉取网络、不依赖该候选 crate。输出恒为
`complete=false, stable_sample=false, suitability="aggregate_only"`，不含收费字段；
429 的分母是上游状态样本数，失败尝试的分母是渠道尝试数，不能互换。
观察与财务 Basis、窗口及来源必须完全匹配；冲突或过期只能提示观察资料问题。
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
