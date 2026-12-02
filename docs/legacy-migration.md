# 旧系统迁移计划：第一片只读预演

本片对应 #21，只实现已脱敏快照的离线映射、冲突清单和确定性计划。安装器、数据库提交、备份恢复、影子运行与正式切换尚未实现。重复 dry-run 无写入，不证明未来正式写入可回滚。

## 证据基线与边界

- API-Manger 起点：`98bd7adbdf848d2778f530720ec0f6c8588ecde2`，分支 `feat/integration-m1-candidate`。
- 旧系统元数据：ApiPanelWatch 提交 `d48bb323d70a0d3a25480d10c682bbeb9b6aeb06`。
- 只读核对该提交的 `ApiPanelWatch.Api/Domain/Entities.cs`、`Data/AppDbContext.cs`、`Data/Migrations/20260528174521_TokenGroups.cs`、`20260909190000_ChannelAccounts.cs`、`20260723101703_Sub2RuleDestinationsAndGroupCache.cs`。
- `Data/Transfer/SqliteToPostgresMigrator.cs` 是 **ApiPanelWatch 同应用** 的数据库搬运器。它含凭据表、验证码和历史结果的迁移，不适用于 API-Manger；本片不复用其读库代码、数据路径或连接配置。
- 本片没有从生产获取数据，没有打开用户 SQLite、备份或运行实例。仓库夹具全部手工合成，域名使用 `.invalid`。

```mermaid
flowchart LR
    A[已提交的旧模型元数据] --> B[人工编制白名单合成快照]
    B --> C[版本、字段、大小、URL 校验]
    C --> D[身份与证据映射]
    D --> E[可确认映射]
    D --> F[待审与冲突]
    D --> G[跳过及不可迁移]
    E --> H[有版本的 dry-run 计划]
    F --> H
    G --> H
    H --> I[后续另行授权的隔离 apply 与恢复演练]
```

计划只描述建议和证据，图中最后一步尚未交付。

## 输入契约 v1

可执行契约在 [`contract.rs`](../crates/migration-plan/src/contract.rs)，完整可运行示例为 [`synthetic-v1.json`](../crates/migration-plan/fixtures/synthetic-v1.json)。这是一种专用适配格式，**不是旧表的 JSON 导出**。本片没有自动导出器，不能把数据库文件或连接串交给此程序。

顶层只允许 `version: 1`、`sanitized: true`、`sources`、`review`。每个来源包含去身份化的 `instance` 稳定标识和上述确切 `code_revision`；不同旧实例不能重复该标识。`instance`、稳定标签、复核证据引用及候选 ID 使用小写字母开头、后续小写字母/数字/下划线，最长 64 字节。它们不能使用真实账号或客户标识。

`sanitized: true` 是输入制作者已完成字段和值脱敏的声明，不是程序能够验证任意自由文本均不含秘密的证明。名称、模型名、账号显示标签也必须先去身份化。禁止把秘密塞进合法的名称字段。本片只使用合成样本；后续真实导出器须另行审核和授权。

- 最多 1 MiB UTF-8 JSON；流式入口最多读 1 MiB + 1 字节后拒绝。
- 每个数组和映射最多 256 项；全部数组元素合计最多 4096 项；模型与分组笛卡尔展开最多 4096 条；嵌套深度最多 12；字符串最多 2048 字节；映射键最多 128 字节；不接受控制字符。
- 所有结构都拒绝未知字段，所有 JSON 对象都拒绝重复键，包括模型映射。小数必须是精确十进制字符串，未知数值用 `null`，不能补零。
- 旧整数 ID 为正整数；重复/零 ID 单列冲突，该对象不按第一条记录继续映射。悬空或跨账户关系单列。快照版本、来源代码版本不匹配直接拒绝。
- URL 只接受 HTTP(S) 的域名 origin；拒绝用户信息、全部 query/fragment、路径、百分号编码、反斜杠、空 host 和 IP literal。规范化域名大小写、默认端口、末尾斜杠，不访问网络。不把共享接口路径截短后冒充已核实官网；无法提供规范官网的来源应先人工复核，本 v1 无法接收该来源。
- 错误只返回 `MIG_SIZE`、`MIG_LIMIT`、`MIG_CONTRACT`、`MIG_VERSION`、`MIG_URL`、`MIG_IO`，不附文件路径、输入片段、具体值或解析器错误。

以下字段和表完全不在白名单：`Credentials`、`CaptchaConfigs`、GatewayApiKeys 的 Key/前缀/摘要、密码/密文、Cookie、客户标识、IP、请求正文、响应原文、错误正文、旧验证码状态。未知字段不会被悄悄丢掉，而是拒绝整个输入。

## 旧表与专用字段的对应

| 专用字段 | 旧元数据及转换要求 | 计划用途 |
| --- | --- | --- |
| `channels` | `Channels.Id/ParentChannelId/AccountLabel/Name`；`BaseUrl` 需人工确认规范官网后填写 `official_url`；可选 `BalanceScale` | 官网形成站点键；实例+旧 ID 形成账户建议键，父子关系可追溯 |
| `group_rates` | `GroupRates.Id/ChannelId/UpstreamId/Code/Name/Rate` | 同账户内优先稳定 UpstreamId，其次 Code；只有名称时单列待核 |
| `tokens` | `Tokens.Id/ChannelId/IsManual`；仅投影模型及组关系 | 不包含凭据 ID、令牌名称或任何 Secret 字段 |
| `group_rate_ids` | 由 `GroupId/GroupName/TokenGroupsJson` 与同账户 `GroupRates` 对照后人工列出候选旧行 ID | 不用远端名称直接认定关系；多个候选保留歧义，不能擅自选第一项 |
| `cached_models` | `CachedModelsJson` 解码后的模型名集合 | 仅扫描快照，不创建已授权模型 |
| `selected_models` | `SelectedModelsJson` 解码后的模型名集合 | 只对选择的模型给出计划，不等于授权或质量通过 |
| `model_mappings` | `ModelMappingsJson` 解码后的模型名到模型名映射 | 只保留映射证据，不执行重写 |
| `model_prices` | `ModelPrices.Id/ChannelId/Model/PlatformModel` 及 Input/Output/CacheWrite/CacheRead/ImagePrice | 原口径标称价格证据；旧结构无可靠单位，不能直接比较或补零 |
| `tags/channel_tags/token_tags` | `Tags.Id/Name`；`ChannelTags.ChannelId/TagId`；`TokenTags.TokenEntryId/TagId` | 对象级标签；人工稳定标签映射明确时可确认对象关系 |
| `targets` | `Sub2Targets.Id/Name` 和已核实的规范官网 | 不含认证方式、用户名、凭据或远端缓存正文 |
| `rules` | `Sub2GroupRules.Id/Name/Enabled/MatchKind`，只保留 keyword/regex/other 分类 | 不接受 Pattern 正文和旧策略开关，不自动执行 |
| `destinations` | 主规则目标及 `Sub2RuleDestinations` 的 RuleId/TargetId 与每个分组标识展开成一条记录 | 多目标拆成多个停用草稿；重复和悬空关联单列 |
| `sub2_bindings` | 旧 ID、TokenEntryId、TargetId、RuleId、Sub2GroupId、Sub2AccountId、Schedulable | `remote_id` 仅指下游渠道/账户数字 ID 的去身份化表示，不接受终端客户标识；不证明当前归属 |
| `manual/manually_disabled` | 合成演练标记或以后单独复核的保护状态；不是从 Enabled/Schedulable 反推的事实 | 强制展示手工与人工停用保护，不恢复或重新调度 |
| `gateway_bindings` | `GatewayTokenRuleBindings.Id/RuleId/Enabled` | 排除 GatewayApiKeyId、权重和优先级；仅旧关联证据 |

旧 `GroupRates` 的相关索引不是唯一索引，因此同账户同稳定上游组的多行可合成一个建议组并保留全部旧键。同稳定 ID 的 Code 或 Rate 有分歧则单列冲突，阻止其价格预演。不同实例、不同子账户永不因为 URL、名称、分组名相同而合并运行身份。跨账户确属同一组的情况留给后续人工证明，v1 不推测。

同官网的多个账号可引用同一个站点键，但各自保留账户键；共享官网/接口风险列为待审。同名异址保留不同站点；父引用缺失、重复和环路列为待审。只有扫描缓存中的模型不出现在选择模型计划里。

## 标签、价格和规则的人工复核上下文

`review` 不是从旧库复制的授权状态，而是本次合成预演的显式复核输入：

- `tag_mappings`：旧实例、旧标签 ID → 正式稳定标签键。仅一条明确映射可确认对象标签；未知、重复映射及重复对象标签关系进入待审。`ChannelTags` 保留 channel_only、`TokenTags` 保留 token_only，不传播成整组授权。已合并组内各 Token 意见不一致单列；一致也仅是待核证据，不能证明覆盖组内全部模型。
- `prices`：逐旧分组、逐模型记录 `evidence_ref/verified/currency/unit/paid_cny/credited_usd`。只有唯一已核验记录、`CNY/token_reference` 同单位、正实付/额度、单组模型且标称倍率无冲突，才给出 `Rate × paid_cny ÷ credited_usd` 的精确十进制预演。`BalanceScale` 永远不参与计算。没有充值比例、单位不同、多份冲突记录、多组模型、未选择模型都明确待核。`verified` 是合成输入声明；计划不验证票据真实性、时效或当前授权，未来 apply 必须再次验证正式报价门禁。
- `rule_tags`：人工拟定稳定标签集合，不能从 regex 或关键词自动升级为授权。草稿固定 `enabled: false`，每条只有一个目标和一个分组。多目标拆分明确提示确认语义；标签重叠而目标不同继续列冲突。
- `target_mappings/candidates`：显式旧目标 → 当前**假目标** ID、规范官网、分组和版本。只作对照，展示 URL、分组、手工渠道、人工停用、重复候选及未映射冲突；名称相同不匹配。目标版本保留在计划，归属始终未证实。

无论旧数值 ID、Schedulable、权重还是旧绑定关系，均不证明 API-Manger 当前托管归属。计划不恢复、不调度、不改变或清理任何旧下游。管理员映射、实例映射以及权限不明凭据分别进入待核/跳过项。旧测试、余额、错误正文不会成为实时统计或当前质量结论。

## 输出、重放与运行

输出 `version/source_code_revision/plan_id/mode/summary/items/activation_preconditions/rollback_comparison_keys`。`confirmable` 表示映射有可确认依据，**不表示已经生效或已获执行授权**；`review` 是待审/冲突；`skipped` 是不可迁移边界。

`old_keys` 保留旧实例/表/ID，`proposed_key` 是规划键而非已经存在的数据库 ID，证据包含规范官网、组标识、旧新目标对照和候选版本。回退对照键只供后续核对，不是回退日志或恢复实现。

计划 ID 是 `migration_v1_` 加规范化完整输入的 SHA-256。数组按值排序、映射按键排序，URL 规范化，模型集合去重；缺省与显式 null 统一为契约表示。相同内容和排序重放产生相同计划 ID 与输出。重复旧行仍作为异常证据保留，删除重复行属于内容变化，会改变计划 ID。输入字节上限先于规范化校验，添加过多空白仍会被拒绝。

先编译，再执行测试；每次测试上限 60 秒：

```powershell
cargo build -p api-manger-migration-plan --locked --offline
cargo test -p api-manger-migration-plan --locked --offline --no-run
python -c "import subprocess; subprocess.run(['cargo','test','-p','api-manger-migration-plan','--locked','--offline'], timeout=60, check=True)"
cargo clippy -p api-manger-migration-plan --all-targets --locked --offline -- -D warnings
```

只将仓库合成夹具输入 stdin，stdout 得到完整计划；不要传数据库路径。以下调用不产生计划文件：

```powershell
python -c "from pathlib import Path; import subprocess; subprocess.run(['target/debug/api-manger-migration-plan.exe','dry-run'],input=Path('crates/migration-plan/fixtures/synthetic-v1.json').read_bytes(),timeout=60,check=True)"
```

Linux 使用 `target/debug/api-manger-migration-plan dry-run < crates/migration-plan/fixtures/synthetic-v1.json`。CLI 只接受一个 `dry-run` 参数，拒绝 `apply`、额外路径和连接串。库只接收 bytes/Read，不负责打开文件。依赖只有 serde/serde_json、url、rust_decimal、sha2，没有 HTTP、SQLx、SQLite 或异步客户端依赖。新增 SHA-256 版本固定 `=0.10.9`，其余沿用工作区及 Cargo.lock，本片未升级任何既有依赖。

合成场景覆盖同名异址、同官网子账户、同组多来源、仅一个模型有价格证据、重复入组、缺充值比例、对象标签分歧、同名手工停用下游、多目标旧规则、权限不明凭据、重复 ID、坏 JSON/未知字段/重复键、大小边界及无网络 URL 解析。

## 后续安装、并行演练和回退

1. 在独立授权下实现白名单导出器与隔离 apply；逐行经过正式目录授权、价格、试测、标签及绑定门禁，不能直接 SQL 绕过领域服务。对 site/group/line/rule/target 使用当前版本守卫，任何变化重新规划。
2. 独立验证管理员与实例映射、凭据重新接入、托管归属证明；手工与人工停用渠道不可被覆盖、恢复或整理。所有草稿必须先确认语义，启用另行授权。
3. 安装器、确定版本安装包、独立 PostgreSQL、备份恢复、审计及回退账本另片交付。用旧新身份键、计划 ID、迁移批次 ID、前后版本和写入回执核对变更；演练幂等写入、部分失败和恢复，不把本片无写入重跑当作回滚验证。
4. 影子运行、停写校验、分组切换、故障退回条件与真实业务验收单独完成。生产凭据、数据、操作和切换仍需独立明确授权，#21 整体保持未完成。

本机验证只编译、静态检查和离线单元测试，不启动服务、数据库、浏览器、Docker 或 WSL；既有 CI 在私有仓库的临时隔离资源中运行。不添加生产连接或部署步骤。

清理：没有启动后台服务或创建数据库。标准 `target/` 构建产物被 Git 忽略并保留供后续编译复用；需要时可在此工作树运行 `cargo clean`。草稿 PR 分支和任务工作树属于待审交付，不在审查前删除；临时 PR 描述文件在提交后清理。

