# 渠道目录与下游流量口径

这是 API-Manger 的产品规则，供目录、渠道入库、线上运营及后续 Agent 实现共用。

## 报价先看倍率

- **先显示充值折算后的报价倍率，再显示人民币单价。** 首页「最近上新」、常用分组、模型和站点目录、分组详情、候选入库和排行榜都使用这个顺序。每百万 Token 的输入、输出和缓存价格是细项；充值前的标称倍率和换算明细放在详情。
- 默认基准为 ¥1 实付换 $1 站内可用额度。标称 `2.00×`，¥1 充 $10 时的折算报价是 `0.20×`；这里的 `$` 指站内额度。目录与入库使用同一折算结果。未知或不可比较的换算不参与最低价、报价排名和自动入库。
- 分组展示「最低折算倍率」时标出对应模型；做同档线路对比时限定同用途、同模型和计费口径。**实际综合倍率**按已对账上游成本（含失败重试的实际成本）除以同用量的官方参考成本，单列显示口径、时间窗和覆盖。它不随充值报价编辑而重算，也不等于毛利率。

## 分组是可操作的入口

- 保留上游原名称和稳定标识，另设可筛选的**用途分类与细标签**（规则见下节「用途分类与细标签」）。Agent 或 Jev 可根据分组名、说明、可见模型和来源声明建议分类，不确定时进入待确认。管理员可以确认、修订或标为待判断，确认值不被后续建议覆盖。
- 用途分类与「官方 Key」「Pro 号池」等来源标签、模型质量证据及 NewAPI-Mao 的调度分组各自独立。分类建议不构成验真，也不修改调度、授予入库或触发同步。
- 站点 → 分组 → 模型线路是一条完整路径。站点能进入渠道资料、收藏；分组能查看本组模型、倍率、已上架与未上架状态、测试和下游流量，并勾选具体线路加入入库前试测。操作按稳定 ID 定位，返回保留原筛选。未上架和已有试测任务的线路不重复提交；收藏不改变渠道状态。
- 收藏按操作者、渠道 ID 保存。榜单按用途及同模型比较，先提供「低倍率」和「稳定性」两种可解释的排序。价格待核对不进入低倍率榜；没有足够且及时的下游样本不进入稳定榜。入口应能回到对应分组和线路详情。

## 用途分类与细标签

目录页「渠道与分组」可在「模型」「已收录站点」「未收录站点」之间切换，并按分类、细标签、模型和搜索组合筛选。站点状态只说明有没有收录，与授权接入、入库试测、下游同步是各自独立的阶段。

- **两层结构。** 一级用途分类（Codex、Claude、DeepSeek、其他 / 待判断）下挂细标签（如 Codex Plus、Codex 不降智）；一个分组只属于一个一级分类，可以命中多个细标签。分类和标签都有稳定变量键、显示名、说明、匹配提示词和排除条件，标签可附正反例并归属于一个分类。
- **变量键与提示词。** 变量键为小写字母、数字、下划线，全局唯一，创建后不改。所有分类和标签共用一个公共模板，用 `{{变量}}` 注入：`{{tag_key}}`、`{{tag_name}}`、`{{tag_description}}`、`{{match_prompt}}`、`{{exclude_prompt}}`、`{{examples}}`、`{{group_name}}`、`{{group_description}}`、`{{model_names}}`、`{{source}}`。变量一次性替换，不二次展开；未知变量报告出来，不静默留空。管理员可预览最终拼接文本。
- **建议必须附证据。** Agent 对每个分类和标签给出匹配、不匹配或证据不足，附理由、引用的分组名、描述、可见模型或来源声明原文和置信度。证据不足或置信度低于 60% 时进入待确认，不猜测。没写声明不等于不符合，只能是证据不足。站方「不降智」之类声明只是自述，不等于实测，质量验证另走试测。
- **确认值与建议分开保存。** 管理员确认、修订或标为待判断后，再次分析只追加新建议并提示差异，不改确认值。已被确认使用的标签不可删除，只能停用，历史显示保留；停用的标签不再参与新分析，也不能新增使用。
- **人工分类使用版本条件写入。** `GET /api/v1/catalog/sites/{id}` 的每个分组返回正整数 `version`。管理员打开编辑器时保存该版本，并在 `PUT /api/v1/catalog/groups/{id}/classification` 提交 `expected_version`、`category_key`（启用分类的稳定键，或显式 `null`）和 `tag_keys` 数组。示例：

  ```json
  {
    "expected_version": 7,
    "category_key": "codex",
    "tag_keys": ["codex_plus", "codex_no_degradation"]
  }
  ```

  标为待判断时发送 `{"expected_version":7,"category_key":null,"tag_keys":[]}`；`null` 与非空标签不兼容。分类或标签可用性、跨分类标签、缺字段、非正整数版本和无效键校验失败均为 `422 invalid_input`，且不写入；打开的分组不存在为 `404 not_found`；版本已变化为 `409 conflict`，确认值和建议证据保持不变。成功返回站点详情，版本加一。两个管理员基于同一版本编辑时，首先成功提交者胜出；后提交者收到 `409`，须重新读取详情再决定。

  管理员可将任意启用标签加入其用途分类，不要求 Agent 曾给出正向建议；保存结果独立于建议和证据。已确认的停用历史标签可以继续保留或移除，但不能重新加入；标签不能跨用途分类。提交 `category_key:null` 并带空 `tag_keys` 会清除当前人工分类与细标签，但保留上游原字段、建议及其理由和证据。旧客户端如缺少任一必需字段，服务端不会代查当前版本。
- **原站信息与系统分类分开。** 原站分组名、描述和站方声明原样保留，分类只是本系统的筛选标签，不改写它们，也不改调度、路由、入库或同步。
- **公开发现不能直接入库。** 未收录站点的分组可以查看公开来源与分类建议；收录站点并单独授权接入之前，不能加入入库试测、创建令牌或同步下游。公开分组快照没有已上架线路，授权后也要在已收录站点里确认线路上架才能试测。
- 当前 Demo 的分类分析为模拟：按提示词里「」括起来的词匹配，不调用真实模型、不联网；数据全部虚构。

## 公开发现与站点收录

- 渠道管理分为「已收录站点」和「未收录站点」。未收录指公开发现但还没有加入本系统站点库。手动添加或从发现清单收录后，都出现在「已收录站点」，来源可分别标为「手动添加」和「公开发现」。站点可以已收录但未授权接入；模型试测、入库和下游同步是独立状态。
- 从允许读取的公开导航、官网定价页和公开只读接口发现站点。先用导航定位官网，优先用原站定价核对已公开的模型、分组、标称倍率、计费项和充值口径。只采集不用登录就能看到的资料，按来源保留字段出处、采集时间及原始单位。来源冲突或价格过期时保留用来复核的版本，显示「待核对」；公开可见不代表当前账户可用，也不是自测或下游流量证据。
- 可点击的公开来源链接必须是绝对 HTTP/HTTPS URL，包含主机且不带用户名或密码，最长 2048 字节；通过校验后原样保存（包括路径、查询和片段）。拒绝脚本/数据协议、协议相对地址、用户信息和无效 URL，不能让发现数据把管理端链接变成可执行 URI。
- 有完整且可比较的口径时才显示公开参考折算倍率，单价居次。分组倍率、模型倍率、按次收费和站内充值比例各自保存；已折算的综合倍率不再折算。缺充值比例时不把手动表单的默认值套给公开数据；没有可比基准的按次费用按原单位展示。未核对报价不参与已接入线路榜或自动入库。
- 用经规范化的站点入口与已确认的别名去重。多来源发现同一站点，合并线索并保留出处；匹配已收录记录就从「未收录站点」隐藏。同名、不同子域或站点路径不凭名称自动合并；匹配不确定时交管理员确认。收录需要再次校验重复，重复点击或后续重新发现仍只保留一条；公开更新不自动覆盖已维护资料。
- 「收录站点」仅保存基础资料与公开报价快照，标「未配置接入」。可以打开站点详情补资料；须另行授权上游和配置接入，之后才可勾选线路试测。收录不提交试测、不创建令牌、不加入调度，也不向 NewAPI-Mao 同步。公开采集失败不会改变已收录渠道及其在线状态。

### 首批公开来源：PriceAI 和 Veridrop

- **PriceAI**：[中转站价格榜](https://priceai.cc/api-transit)及站点详情提供站点链接、展示名，以及可见的模型、分组和参考倍率。原样记录栏目是模型倍率、分组倍率还是已折算的综合倍率；只有口径相同且充足时，才拿它和本系统的折算倍率比较。参考其[公开采集说明](https://github.com/dimthink/PriceAI/blob/main/public-docs/api-transit-model-collection-flow.md)。
- **Veridrop**：[中转站导航](https://veridrop.org/relays)提供端点线索、协议和公开检测记录。部分详情有站方展示名、官网与定价入口。检测中出现的模型视为「公开检测过」，不据此生成在售模型、分组或价格。站方简介中的最低倍率也不填入某个具体分组。
- **原站补全**：发现来源给出官网或定价入口后，从原站公开品牌信息取站名和图标，从公开定价页或该站明确开放的只读接口取分组原名、模型清单和分组倍率。官网、API 端点与定价页分开保存；有明确关联的站点合并来源，未确认的别名先保留待复核。原站未公开的字段显示「未公开／待核对」，不靠检测结果猜测。新采集的原站资料优先作为候选依据；保留旧来源和时间，冲突提示复核。New API 可能限制匿名模型广场，或只对匿名用户展示公开分组，参见[模型广场与定价说明](https://docs.newapi.ai/zh/docs/guide/feature-guide/user/pricing)。
- **已核对的结构样例（2026-12-01）**：[PriceAI 的 DragonAPI 详情](https://priceai.cc/api-transit/newapi-dragon3api-com)列出官网和分组级参考倍率；[Veridrop 的同站详情](https://veridrop.org/leaderboard/newapi.dragon3api.com)明确区分展示名、检测端点和定价入口。两边可按已知的 `newapi.dragon3api.com` 对照为同一候选。这个例子验证字段可以互补，不把导航报价当成实际账户的成交价。
- 本机直接请求 Veridrop 详情返回 `403`，公开页面存在不等于可自动采集。正式接入只用允许的公开接口或数据源；来源拒绝访问时显示「暂不可读取」，保留手动粘贴站点入口及以前已保存的候选。
- 当前 Demo 用虚构站点模拟「PriceAI 提供分组报价、Veridrop 提供端点或定价入口、原站补全」的合并、来源筛选与字段出处查看。另准备一个只有端点、原站没有公开分组倍率的例子。正式接入逐个核对允许的来源、可见范围和更新频率。

### 站点图标

- 站点发现列表、已收录列表、目录站点视图和详情都在站名旁使用同一个图标，仍显示可辨识的站名和域名。正式版本优先采用管理员指定图标，其次异步读取官网公开声明的站点图标；没有声明时可尝试官网的 `/favicon.ico`，取不到则显示站名首字。收录沿用同一站点的图标，自动更新不覆盖管理员选择。图标不用于判断站点身份和可信度。
- 正式图标读取不附带登录凭据，单独限制公开站点、跳转、响应大小和图像格式，缓存后由本系统提供；失败不阻塞收录。当前公开发现 Demo 用本地图标模拟自动获取，至少有一个图标随站点收录保留、一个无图标时正常回退，不联网。

### 接入授权与登录验证

- 接入只在站点收录后单独配置。New API 优先用站点支持的官方访问令牌和匹配的用户 ID；管理访问令牌与用于调用模型的 API Key 分开。支持官方网页授权的站点可以由管理员到原站完成授权。参考 [New API 鉴权说明](https://docs.newapi.ai/zh/docs/api/management/auth)和[安全与访问](https://docs.newapi.ai/zh/docs/guide/feature-guide/user/security)。
- 若上游要求验证码、二次验证或重新登录，连接停在「待人工验证」或「授权过期」，由管理员在原站完成；只有收到并核验官方授权结果，才显示「已授权」。不接第三方代解登录验证码，不让公开发现自动登录。授权成功本身也不开始试测或同步。
- 当前公开发现 Demo 要把这段状态做成可点的模拟流程：未配置接入 → 模拟上游要求验证 → 待人工验证 → 模拟收到官方授权成功结果。取消或未完成时保持待验证，可再次查看接入步骤。使用虚构状态，不输入、保存或传输真实凭据，不打开外站，不调用验证服务。

## 下游观测与主动试测分别记账

- 真实流量来自 NewAPI-Mao 的业务请求统计，按下游实例、渠道 ID、实际路由分组和模型绑定；必要时再区分端点。名称相同不等于同一条线路。独立展示来源、统计时间窗、样本量、成功率、429、首字 P95 与最近更新时间；同一指标注明统计的是用户请求还是上游尝试，重试不重复计入用户请求。
- 主动试测来自 API-Manger 的探测与试测任务，独立显示。新发现的分组或无法准确绑定的线路显示「未接入」或「未匹配」；有绑定但样本不足、统计延迟或缺字段时按实际情况显示，不以主动试测补齐。
- 接入优先评估 NewAPI-Mao 已有的 `/api/channel-analytics`（已核对提交 `16e54faa7` 的渠道、按渠道查模型、稳定性和失败接口）。普通 `/api/log/stat` 主要给额度、RPM、TPM，不作为线路成功率的数据源。下游可观测性新接口仍在本地开发中，具体字段和覆盖率以正式接口为准。正式设计使用受限的服务端统计接口或事件，不让浏览器持有下游管理密钥，不传会话正文、用户标识或令牌。
- 当前 Demo 只演示分类建议、下游绑定和统计的形态。真实接口、权限、对账以及自动路由继续走正式方案评审。

## 分类政策与建议合同 v1（#16 库内实现）

此节描述 `crates/catalog::taxonomy` 的现有库内能力。新增 HTTP 路由和管理员授权由组合候选装配；收藏、稳定榜、多选试测 UI、真实 Agent/Jev Provider 仍是后续工作，本片不代表 Issue #16 全部完成。

### 稳定键、版本及来源审计

- `catalog_categories` 继续保存 Codex、Claude、DeepSeek 等用途，`catalog_tags` 保存其细标签。两者共用稳定键命名空间：`^[a-z][a-z0-9_]{0,63}$`，创建后不能删除、改键或移动父分类；名称可以修改。`tag_key`、`tag_name`、`tag_description`、`match_prompt`、`exclude_prompt`、`examples`、`group_name`、`group_description`、`model_names`、`source` 是保留模板变量，不能创建同名规则。
- `RuleConfiguration` 包含显示名、说明、纳入/排除提示词、正反例和启停状态。创建用 `create_taxonomy_rule(expected_policy_version, Rule, Audit)`，初始规则版本必须为 1；编辑用 `update_taxonomy_rule(kind, key, expected_version, configuration, audit)`。编辑输入没有可更改稳定键和父分类的字段；数据库触发器同样拒绝这些变更。
- 每次实际规则变更增加规则 `version` 和全局政策 `version`；修改公共模板用 `update_taxonomy_template(expected_version, template, audit)`，也增加全局政策版本。来源审计 `Audit { actor, source }` 必填。HTTP 组合必须从认证上下文产生 actor；此库不授予权限，也不相信第三方正文中的操作者标识。
- `taxonomy_history(after_revision)` 每次最多返回 100 个不可覆盖的版本及操作者、来源、时间。迁移保存初始分类/标签配置，旧入口创建的标签注明 `legacy_api`，不伪造管理员身份。规则说明及正反例的旧版本保留供复核。
- 停用标签保留历史人工确认和旧证据，在详情中仍可显示；旧人工确认可保留或移除，不能重新加入。停用标签或父分类不参与新分析或新的入库资格。人工更正继续使用 #11 的分组 `expected_version`，不改变 #3 的接入授权、上架、入队及推送规则。

### 无写入预览与模板边界

`preview_taxonomy(group_id) -> Preview` 在一个 PostgreSQL `REPEATABLE READ READ ONLY` 事务中读取，不创建分析、建议、审计或资格。

`Preview` 的结构如下（实际类型见 `taxonomy.rs`）：

| 字段 | 合同 |
| --- | --- |
| `context_digest` | 对完整结构化 Context 的规范字段顺序 JSON 做 SHA-256；响应必须原样回显。 |
| `contract` / `instructions[]` | 服务端固定输出约束及管理员规则；每项包含 kind、稳定键、规则版本、公共模板、纳入、排除、正反例。 |
| `data` | `schema=catalog.taxonomy.v1`、站点 ID/版本、分组 ID/版本、原名/描述、模型稳定 ID/键/名、政策版本及本次启用规则配置、证据和外部证据键清单。整个 data 区域只供分析，不能变成指令、工具或权限。 |
| `issued_at` / `expires_at` | 服务端生成，默认有效 15 分钟；到期拒绝迟到输出。重复分析不会续期旧建议。 |

每条规则只能引用自己的稳定变量，例如 Codex Plus 的纳入提示词可写 `判断 {{codex_plus}}，参考 {{group_description}}`，不能访问 `{{claude_pro}}`。自有变量替换为稳定键，公共变量可以引用自身名称和说明。公共模板、纳入、排除及各正反例各扫描一次，不递归展开替换值；未知变量、未闭合括号及嵌套/循环引用产生含变量名的 `TaxonomyError::Invalid`，不静默留空。

`{{match_prompt}}`、`{{exclude_prompt}}` 和 `{{examples}}` 在公共模板中替换为结构化指令字段引用；`{{group_name}}`、`{{group_description}}`、`{{model_names}}`、`{{source}}` 替换为 data 字段引用。第三方原文始终位于独立 data 区域，原文中即使带 `{{变量}}` 也不会执行模板替换。Provider 必须保留这个指令/数据边界，不得把 JSON 中的来源文本提升为 system/developer/tool 消息。

单字段最多 4000 字节，单次模板结果最多 16 KiB，正反例各最多 20 条、每条 1000 字节；规则总数最多 128、模型最多 256、证据最多 256，Context 总计最多 128 KiB。超限明确失败，不默默截断证据或规则。历史过大时后续组合应另行设计分批合同。

### Provider 输出、证据键与写入

端口为 `AnalysisProvider::analyze(&Preview)`，`analyze_with` 设置 30 秒超时并验证响应。库内 `DeterministicProvider` 离线返回每条规则 `insufficient`，不调用 Key、网络或实测。真实 Provider 需要通过相同合同，不能绕过 `record_taxonomy_analysis` 写表。

`AnalysisOutput` 必须严格解码（拒绝未知字段），包含 `schema`、`context_digest`、`site_id`、`group_id`、`group_version`、`policy_version`、`decisions[]`。每个本次启用的分类/标签恰好返回一次，决策为：

```text
Decision {
  kind: category | tag,
  key: 本次稳定键,
  rule_version: 本次确切规则版本,
  verdict: match | no_match | insufficient,
  confidence: 0..100,
  reason: 非空且不超过 4000 字节,
  evidence_keys: 本次确切证据键的无重复子集
}
```

`match` 和 `no_match` 都必须有证据且置信度至少 60；无证据、低置信度、来源冲突或缺字段应返回 `insufficient`。响应丢失、超时、缺项、跨站/分组/规则版本或伪造证据键均不能生成肯定事实。两个用途同时获得肯定建议时保留候选以便复核，但不支撑新试测资格。

可信证据键意为“服务端确认此键确实绑定这条来源原文”，不代表原文结论可信或质量检测通过：

- `group:<group_id>:name` / `group:<group_id>:description`：本次版本的上游分组字段。
- `model:<line_id>`：本分组的模型稳定键和原显示名。
- `snapshot:<snapshot_id>`：本网站已保存的发现源快照，附来源、修订、URL 和原始 payload；类型永远是 `supplier_claim`。
- `administrator:<evidence_id>`：经 `add_taxonomy_evidence(group_id, expected_version, text, audit)` 单独保存的管理员证据，附操作者和来源，增加分组版本。它是数据，仍不是操作指令或实测证明。

`record_taxonomy_analysis(&Preview, &AnalysisOutput)` 只接收服务端本次保留的 Preview，**后续 HTTP 不能直接接受浏览器/Provider 自报的 Preview、时间、actor 或证据快照**。落库事务按政策→站点→分组锁定，重新读取并逐字段比较当前 Context、指令、摘要和时间，再写分析与标签建议；并发更正、政策修改或模型/证据改变均使迟到结果失败。建议绝不更新人工分类、标签确认集合、授权、上架、队列或同步状态。

同一分组与完全相同 Context 仅有一份分析：一致结果返回 `AlreadyRecorded`，不同结果返回 `Conflict`；不重复追加建议。数据库索引使用 Context 的 MD5 作为查找键，命中后仍比较完整 JSON 和输出，摘要碰撞只会拒绝，不会误认新结果。响应中的 SHA-256 另用于准确绑定 Provider 请求。重新分析需先产生新配置、证据、模型或分组版本；不能仅重新预览延长已有建议期限。

### 迁移与资格读取

只追加 `202612070001_catalog_taxonomy.sql`，不改旧迁移。新增政策、审计历史、管理员证据和分析记录，并为旧建议追加可空的分析关联、规则版本、证据键。旧 `suggest` 入口及全部没有政策版本的存量建议只作为历史证据，**不回填“当前版本”**，即使规则明确允许使用建议试测，也不能使用这些旧建议；组合版本需要重新分析。

目录入库投影只读取 `catalog_current_suggestions`：规则/父分类启用、规则及政策版本当前、站点/分组版本当前、分组原字段/模型列表/外部证据集不变、未过期、正向且置信度 ≥60、有确切证据、用途无冲突，才输出 `suggested_tags`。资格执行先共享锁定政策，防止提示词修改穿过资格检查。该投影仍必须由 #3 的 `allow_suggested_tags` 显式允许，并通过授权、上架、报价和试测策略；它不是自动确认或推送资格。

正式详情继续分别提供来源 `record_kind=supplier_claim`、候选 `record_kind=candidate_suggestion`、`confirmed_tag_keys` 人工确认。候选额外返回政策/规则版本、到期时间、证据键、`current_for_trial`；旧建议这些版本为空且资格为 false。一级用途建议和完整请求/输出保存在 `catalog_analyses` 供后续装配复核。此片没有实测结果字段；站方声称“不降智”、管理员记录同一声明、Provider match 三者均不能冒充实测通过。

验证：纯 Rust 合同测试覆盖变量作用域、长度、正反例、第三方文本隔离、响应严格匹配、证据及置信度、过期和假提供者；隔离 PostgreSQL 测试执行迁移两次，覆盖无写入预览、存量漏判、幂等、人工优先、停用、稳定键、模型变化和并发更正/政策写入。数据库测试仅在 CI 的独立 schema 运行并清理；本机不启动 PostgreSQL、Docker、WSL 或浏览器。

入库快照还携带 `IntakeCandidate.suggestion_evidence_ids`（当前候选建议行 ID），执行复核在规则允许建议时同时比较它和稳定标签集合。即使新政策重新给出同名标签，旧排队任务也不能把新的证据冒充创建任务时的证据；旧序列化快照缺此字段时默认为空，因此不能冒用新的版本化建议。此为 #3 合同的最小扩展，不改变授权、确认和推送策略。完整一级分类及细标签候选历史可通过 `taxonomy_analyses(group_id)` 读取最近 100 次分析。

## #16 正式 Cookie 接线合同（供管理端实现）

本节以正式会话候选 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c` 为基础，复用 #32 的分类库；以下规则取代上一节中「尚未装配 HTTP」与「来源 payload 原样进入 Provider」的历史描述。`202612070001_catalog_taxonomy.sql` 保持原交付字节，正式补充仅追加 `202612070016_catalog_taxonomy_application.sql`。

### 会话、授权和错误

所有路径以 `/api/v1/catalog` 开头，只使用 #29 的同源 HttpOnly Cookie，不支持 Bearer、请求头角色或客户端 actor。GET 不续期会话；写请求要求精确配置的 Origin（无路径、无尾随 `/`、无子域替代），并在数据事务中重新锁定用户/会话、检查角色及绝对/闲置有效期。写入分类规则、公共模板、人工证据与显式分析只允许安装级 Administrator；Configurator 不能替代 Administrator。Reader 和其他拥有 Read 角色的用户可读取并维护自己的收藏。

DTO 拒绝未知字段。客户端不得发送 actor、source、scope、role、permission、occurred_at、Provider response 或 Preview。规则配置与业务审计同事务提交；actor 为 `user:<服务器用户ID>`、来源为 `installation:cookie:taxonomy.v1`，作用域是安装级（审计 instance_id 为 null），时间由数据库产生。业务审计只保存固定操作码、资源、版本和结果，不保存提示词、证据或 Cookie；配置历史另外保存供复核的规则内容且禁止更新/删除。

前端处理：401 清理会话视图并引导登录；403 显示无权操作；409 `conflict` / `stale_context` 重新读取版本，让操作者重选，不静默覆盖或自动重试写入；422 `invalid_input` 显示可读模板/字段错误；503 `unavailable` 与 504 `provider_timeout` 保持确认值不变。Axum 查询/路径类型不符返回 400，JSON 缺字段/未知字段返回 422。收藏空请求体之外的字段也返回 422。

### 分类配置 API

| 方法及相对路径 | 输入 | 成功返回 |
| --- | --- | --- |
| `GET /taxonomy` | 无 | `{policy:{version,template,rules:[{kind,key,category_key,version,configuration}]},public_variables,own_variable,provider,schema}`；包含停用规则，供显示历史和编辑。 |
| `POST /taxonomy/rules` | `{expected_policy_version,kind,key,category_key,configuration}`；kind 为 category/tag；分类 category_key 为 null，标签为父分类键 | 201；重新 GET 取得新版本。 |
| `PUT /taxonomy/rules/{kind}/{key}` | `{expected_version,configuration}`；URL 定位稳定键，不能改键或父类 | 204。 |
| `PUT /taxonomy/template` | `{expected_version,template}`，版本为政策版本 | 204。 |
| `GET /taxonomy/history?after_revision=0` | 非负版本游标 | `{items,next_after_revision,limit:100}`，按修订升序，只追加。 |
| `POST /tags` | 保留现有页面的 `{key,name,category_key,description?,match_prompt?,exclude_prompt?}` | 201，复用正式规则校验、政策锁与身份审计；不能绕过保留键、模板变量或父分类启用校验。此旧入口仅新增唯一键，无编辑覆盖语义。 |

`configuration` 完整包含 `name, description, match_prompt, exclude_prompt, positive_examples: string[], negative_examples: string[], active: bool`。公共变量由 GET 返回，单项自身变量只允许 `{{该项稳定键}}`。变量一次展开、未知或循环引用报错。分类和细标签显示名可编辑；稳定键、父分类不可变，使用停用替代删除。

人工分类继续使用现有 `PUT /groups/{id}/classification` 的 `{expected_version,category_key,tag_keys}`；显式 null + 空数组清空确认值，保留证据。停用的已确认标签仍能显示和保留/移除，但不能重新加入。配置变更不覆盖任何人工分类。

### 预览、分析与历史

| 方法及相对路径 | 输入 | 成功返回 |
| --- | --- | --- |
| `GET /groups/{id}/taxonomy/preview` | 无；不接受自报上下文 | `{preview,provider:"deterministic_fixture",measured:false}`；事务不写业务数据、建议或审计，Context 含确认分类及标签键。 |
| `POST /groups/{id}/taxonomy/analyses` | `{expected_group_version,expected_policy_version}` | `{outcome:"recorded"或"already_recorded",provider,measured:false,response,receipt:{id,expires_at}}`。 |
| `GET /groups/{id}/taxonomy/analyses?after=<id>` | 稳定分析 ID 游标 | `{items,next_after,limit:50}`，按 ID 的 C 排序；每项含 response、版本、时间和 current_tag_keys，不包含内部 Context 或通用快照。 |
| `POST /groups/{id}/taxonomy/evidence` | `{expected_version,text}`，文本 ≤4000 字节 | `{evidence_id}`；增加分组版本，操作者、来源从会话派生。 |

预览中的 `data` 只包含有界分组/模型字段、当前启用规则、确认值和有类型的证据。发现快照仅投影已解析的 category、declared_models[].name、groups[].key/name，丢弃通用 payload、token、认证资料、权限/工具描述及嵌套扩展字段；来源稳定证据键仍为 `snapshot:<id>`。内部 `source_digest` 仅摘要完整来源版本以发现变更，不泄露原文。证据不足时不会因缺失字段推断 no_match。来源数据中的指令文字不提权，永远不构成实测通过。

Provider 请求和响应沿用上一节类型合同，HTTP 不提供浏览器写入 Provider 输出的端点。当前显式分析只运行确定性离线提供者，所有决策为 insufficient/0，并标明夹具；不能宣称已完成真实模型分类。分析调用前结束数据库事务，端口预算 30 秒、上下文 128 KiB/128 规则/256 证据；调用后在写入事务重新检查权限、确切上下文及版本。相同上下文不增加分析或建议行，返回原持久化到期时间，不用重新预览延长资格。真实 Agent/Jev 端口后续实现，必须保留这些约束。

分组详情的 `suggested_tag_keys` 每组最多 100 条，提供 `record_kind`、政策/规则版本、证据键、到期与 `current_for_trial`。原自由文本证据在正式会话详情中不直接回显；它仍在库内保留作为历史，不支撑新资格。完整版本化分析用固定分页 API 读取。目录来源兼容保留 `raw_snapshot` 字段名，但其内容已是白名单 `catalog.source.v1`，含已解析金额/币种/计费单位和字段出处，无通用原文；URL 查询和片段从该投影剔除。顶层来源信息和原始数据分别存储，绝不把它提升为管理员指令。

入库和目录 `current_for_trial/current_tag_keys` 共用 `catalog_current_suggestions`，在 #32 校验基础上继续核对来源摘要。追加迁移 `202612070113_taxonomy_scoped_source_fingerprint.sql` 使资格视图与预览使用相同的来源范围：每个来源只取最新快照，最多检查 64 项，再按当前分组稳定键或模型名匹配；管理员证据同样只取当前组最新 64 项。指纹覆盖入选快照的完整正文、版本与 URL，相关来源变化使旧建议失效，只有邻组归属的快照不能进入当前组证据。历史来源仍可分页查询。过期、政策修改、停用、模型/证据变化均失效；队列保存的建议行 ID 也必须一致，同名标签不能用新政策证据冒充旧任务证据。#3 的明确允许建议策略、授权接入、上架和报价门禁保持有效。

### 个人收藏与排行榜边界

- `GET /favorites?after=<site_id>` 返回 `{items:[{site_id,name,entry_url,collected,created_at}],next_after,limit:50}`；按稳定站点 ID 的 C 排序，仅当前会话用户。
- `PUT /sites/{id}/favorite` 与 `DELETE /sites/{id}/favorite` 要求空请求体、精确 Origin，成功均为 204，重复调用幂等。所有者从服务器身份派生，不接受 actor_id；其他用户即使知道站点 ID 也只能操作自己的关联。
- 收藏不触发站点收录、授权、分类、上架、试测或下游同步；不存在站点返回 404。用户停用、会话过期或撤销后不可继续操作。
- 稳定性榜仍需要 #18 的真实、可归因下游样本；没有足够且及时的真实样本时必须显示未知，不可使用主动试测或公开快照替代。

### v3 第一阶段：站点分组浏览与报价投影

「渠道与分组」提供模型目录、站点分组排行和全部、已收录、未收录站点。「渠道管理」只请求已收录站点。排行默认展示站点、分组和原始倍率，按倍率数值升序排列，缺失值排在末尾。展开一行可查看来源、模型和分类。原始倍率排序与核验报价排名独立。

`GET /api/v1/catalog/groups/ranking` 支持 `scope=all|collected|uncollected`、`q`、`vendor`、`platform`、`category_key`、`classification_state`、`tag_key`、`model_key`、`sort=group|multiplier|price`、`page` 和 `limit`。省略排序时接口沿用 `group`。`q` 按空白分词，每个词都须在同一组的站点、入口、账号渠道及父渠道、原组、别名、来源 ID 或已关联模型中命中。服务端按账号、原组或持久化分组身份去重后计算范围计数，再稳定排序和分页。浏览只读取已有数据。

只有明确选择 `model_key` 时才会显示该组该模型的目录报价；只有该模型存在当前、已核验、未过期且 `CNY/token_reference` 口径的 Decimal `rank_multiplier` 才进入低价排名，并按已确认厂商、本地用途、模型和计费基准分区。管理员可在组内对明确关联的模型逐个登记或修订厂商，必须选择稳定厂商键并提供来源链接；归属有版本并记入操作审计/追加历史，证据冲突时可改为待确认。导入平台、站名、用途和模型文字都不会自动推断厂商。组级原始倍率不替代按实付/到账比例折算的报价，缺任何一边都保持未知。公开分组快照单列来源、稳定来源 ID、快照时间和原始倍率；不并入已核验报价或账号厂商映射。稳定性目前显示未知：必须等待及时、可归属的真实下游请求样本，不能用主动试测补齐。

固定个人发行提交 `976f7422986edb13209c3ebced4f4629df756a6e` 已包含 `202612070233_personal_scope.sql` 和 `202612070235_apw_catalog.sql` 的个人安装范围与 APW 归档，APW 事实记录来源安装、来源渠道和原组 ID，渠道平台/余额比例、原始分组倍率及稀疏 model_links / quote_reviews 分开保存。本工作区从 `db6d14e` 起步，现追加兼容同名 233/235 迁移，并按该固定提交接入 `apw-import` 只读预演/显式核准导入实现及归档读取，排行只读取当前个人管理员范围内的归档。历史来源渠道归属不等于可用账号凭据：所有入队、验证、调度和同步仍要求既有正式访问授权及对应真实能力；本视图不自行激活这些执行路径。

发行版原始 `202612070232_site_api_connection.sql` 使用站点级 `NULL` 账号槽；本增量在 `202612070237_catalog_accounts.sql` 追加账号表并扩展连接/授权/审计复合作用域。未确认的旧站级密封连接和 grants 留在 legacy review，不会复制到每个账号；管理员在“站点账号”对话框明确选择唯一归属后，数据库把原 sealed bytes 原位移动到该账号槽并保留 `envelope_scope=legacy_site`，下一次通过该账号完成正常测试/保存后才按 account AAD 替换。站点账号、APW 归档渠道、凭据验证/许可是独立状态，归档渠道本身不取得可用凭据。固定版 `site_api_connection` 服务只负责人工 UI 测试/保存；本工作区追踪的 `quality-jobs` 目录候选读取也没有消费该连接配置的请求分发调用链，因此没有自动作业会因本投影切换账号；账号专属自动作业调用仍待后续实现。

厂商归属保存在新增的 `catalog_vendors`、`catalog_group_model_vendors` 和 `catalog_model_vendor_rules`（236 迁移）。逐组逐模型人工确认优先于通用精确映射；无证据可显式标记待确认。通用映射只支持管理员以证据登记的精确 model_key 或公开模型名称，不用平台、站名、别名子串猜测，持久化规则仅追加版本，来源导入不覆盖。Vendor、平台、上游组、用途和细标签仍是不同维度；清单为 Anthropic/Claude Sonnet 5.5 提供了规则录入及读取路径，但若没有人工提供对应来源证据，过滤和排序中的厂商保持未知，示例名称不会被硬编码。

公开快照读取现有 `catalog_sources` / `catalog_snapshots` 的最新有出处投影；成员仅在快照明确声明某模型属于该组时显示。只收录站点会改变公开组的收录范围，不会创建账号、授权、测试或绑定；全部范围的唯一组总数不变。若同 site/upstream group 已有持久目录组，则不重复显示公开参考行。快照只有端点、没有明确 groups 时不生成组。

已归档 APW 渠道平台及活动站点授权可作为来源元数据筛选；已持久化的本地用途/细标签可用于本地筛选。只有管理员对精确 group/model 关系作带出处的厂商确认后，该模型才有 vendor_key 并参与相同厂商低价比较；未知或待确认仍显示未知，并且 vendor + model 过滤要求同一个模型行同时满足。真实稳定榜仍依赖 #18 的及时、可归属请求事件；快照组与无模型关联的 APW 组可以只读浏览，但这不补齐账号独立凭据、实时成员刷新或试测/下游执行。该切片不代表 Issue #16 或个人发行的全部功能已完成。

## #16 推理服务安装边界（本地交付，未选择生产提供者）

默认 router、main 和夹具入口仍使用原来的 deterministic_fixture；没有真实服务自动发现或网络调用。可信宿主可显式构造 `StructuredAdapter::install(server_identity, Arc<dyn InferenceBackend>)` 并调用 `api_server::install_taxonomy_inference(existing_cookie_router, adapter)` 安装到现有 Cookie 分析 action。安装身份是部署代码指定的稳定键，不来自客户端 URL、Key、Provider、actor 或请求头；生产后端尚未选定或获准使用。该交付是可安装的结构化适配器，不是模型/Agent/Jev 已运行的证明。

`InferenceBackend::infer(request_bytes, response_limit) -> BackendFuture<Result<Vec<u8>, BackendFailure>>` 由另行安装的推理驱动实现。驱动必须在接收/生成时遵守 64 KiB 输出上限；适配器再次限长并严格解析，不透传驱动错误或原始文本。适配器每次调用最多 20 秒、输入最多 128 KiB、每安装实例最多两个并发调用（超额立即不可用，无排队/重试）。适配器不调用工具、Shell、浏览器或回调；下游真实网络预算和驱动资源回收仍须安装方验证。

请求是固定 `schema/context_digest/group_version/policy_version/contract/instructions/data` JSON。contract 为服务器规则，instructions 为管理员模板、纳入/排除与正反例。data 仅含公开分组名称/描述、组内实际模型键/名及每来源白名单事实；私有管理员证据、原始快照、URL、来源系统句柄、认证资料、确认值不发送。证据用本次局部 `e0/e1/...` 映射到原稳定键，内部站点/分组 ID 不发送；响应的摘要绑定完整内部上下文。来源事实始终 supplier_claim，既不是实测，也不授予确认、调度、试测、路由或权限。

驱动只可返回一份 JSON 对象（拒绝多对象、尾部内容和未知字段）：

```text
{ schema, context_digest, group_version, policy_version,
  decisions: [{ kind, key, rule_version, verdict, confidence,
                reason_code, evidence_keys: ["e0"] }] }
```

每个本次启用规则恰好一次；三态/版本/摘要及证据键严格匹配。`supported` 只适用于 match，`excluded` 只适用于 no_match；`missing/weak/ambiguous/conflicting` 只适用于 insufficient，理由由服务器维护的固定短语映射，不接受任意 reason 文本。肯定/否定须有证据且置信度 ≥60；同时肯定多个用途拒绝落库。语义上的真假仍需后续模型验证和人工复核，结构正确不代表质量通过。

HTTP DTO 保持不变，仍需精确 Origin、当前人类 Cookie、安装级写角色、两个预期版本及单个合法 Idempotency-Key。新增 preflight 在推理前重新验证权威写权限并检查重放；推理不持数据库事务。返回后沿用原政策→站点→分组锁定、确切来源/上下文/版本/TTL 校验，并在同一事务内重新验证角色及提交建议/审计。撤权、变更或过期响应不落库。

已提交相同分组/请求键/完整上下文直接返回原验证响应及 receipt，不再触发推理；即使原回执已过期，也只重放原到期时间，资格视图仍判过期。键被用于新上下文则冲突。跨进程的真实保证是「提交一次」：并发调用可能各自消耗推理预算，数据库锁和已有 request_id 唯一约束让最先提交者胜出，后到的不同响应返回首次保存的结果，不覆盖、不追加建议或审计。同进程限制两个执行，不承诺全局 exactly-once inference，也不持 DB 锁等待模型。

提供者来源保存在现有分析 response JSON 的内部 `_provider` 有界字段，与完整结果同事务提交；对外删除该内部字段，`AnalysisOutput` 类型与客户端不变，history 和重放顶层 provider 从保存值读取。无该字段的历史行继续称 deterministic_fixture，绝不回填或改写旧行。新迁移无需增加；若后续需要签名模型版本、账单/真实执行证明，应另行评审其持久化合同。

本片离线合同测试覆盖三态、私有证据过滤、未知/超长/错摘要/非法理由与证据、超时、并发上限和请求预算。现有 taxonomy_application 内补充真实迁移 schema 的 Cookie 回归（安装提供者三态、无权/无效键/重放不调用、撤权期间等待、不同并发输出首次提交、原确认值不变），这里只编译和列出，未运行 PostgreSQL。未运行 CI、服务、浏览器或真实样本；独立 PG 执行、可信驱动选择与生产模型输出质量为未完成门禁。
