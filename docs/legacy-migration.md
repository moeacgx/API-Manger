# 旧元数据隔离应用与回退账本

本地组合基线为运营候选 `4f990abc1e257ed6f0858da320112cf3fd202bd2`，迁移层来源为 `9ae0e2888ae7acc818d5e0a33e0bb88ae84bd190`。只移植迁移计划、账本、目录/入库事务端口、隔离 HTTP 与合成测试；候选鉴权、审批、采集、分类、质量、财务、流量和角色配置保持原有实现。离线计划库最初来源为 `1b3076f008b4ea384173cf19da453c5f727961e1`，旧导出结构版本仍为 `d48bb323d70a0d3a25480d10c682bbeb9b6aeb06`。

## 当前能力与应用边界

- 规范输入由计划库白名单解析，拒绝未知字段、重复 JSON 键、凭据字段和不合约结构；重新计算规范计划 ID，不接受浏览器提交的计划对象或资格结论。
- 每个批次仅一个受控来源作用域，输入最多 256 KiB；批准集最多 100 项，每次执行或回退最多 20 项。操作键绑定规范输入计划、完整批准集、预演目标状态、管理员、来源及控制版本。同键同内容重放原回执，不重复创建；更换内容拒绝。
- `catalog::migration::Draft` 是目录模块内部拥有写权的事务适配，支持站点、分组、模型线路，以及经管理员逐项批准的分组确认标签。标签映射须逐个覆盖被合并的同一上游分组、唯一映射到源标签，并声明目标分类；写入时再锁定来源分组、目标分类和标签，要求来源身份唯一、分类启用、标签启用且同分类。只在新导入的未分类分组上追加，不覆盖已有分类或标签；业务变更与回执同事务。标签回退仅在完整状态未变且无已知使用时执行。
- 站点保持未收录、待审核、未授权；分组和线路保持未启用；不创建报价，未知价格不获得可比较资格。运行账户模型尚不存在：旧账户稳定标识作为来源和证据保留，多账户不靠 URL 或名称合并。
- 旧规则草案只保留证据；管理员可通过独立 `review.rules` 逐项重建当前语义，满足下述权威注册门禁后才创建普通停用规则。绑定只核对来源引用、候选目标分组和重复映射，远端标识只保留 SHA-256；候选虽有托管/审批表，本迁移适配尚不能证明旧来源与当前所有权的精确关系，因此绑定继续保留待审原因 `managed_receipt_model_unavailable` 和 `current_ownership_unproven`。前一原因表示迁移端口不可用，不表示候选不存在该表；绝不创建渠道、宣称绑定已应用或改变托管/停用状态。
- 默认不编译执行服务；需显式 `isolated-fixture` 特性。数据库必须名为 `migration_ledger_fixture`，输入来源 URL 必须为 `.invalid`。控制表初始无条目，新增条目默认关闭，且必须由隔离合成夹具显式配置。服务使用正式管理员会话和当前实例 configure 授权，事务内锁定、重查撤权与版本。产品不新增 HTTP 或 CLI 导入入口。

```mermaid
flowchart LR
    A[合成白名单输入] --> B[重算规范计划]
    B --> C[只读预演当前目标]
    C --> D[管理员明确批准单项与父对象]
    D --> E[作用域开关和当前授权复查]
    E --> F[目录对象与回执同事务]
    F --> G[持久游标续办]
    G --> H[只读回退预演]
    H --> I[版本和外部使用再查]
    I --> J[仅撤回本批创建对象]
```

只读预演不写业务、批次或审计数据；申请写许可才登记批次。对象失败时整体事务回滚，另追加固定失败码；待处理回执保持可重试。目标或父对象漂移记冲突并暂停该批次，必须重新预演，不让旧批准继续生效。控制表任意更新自动增加版本，重新启用不会复活旧批准。

## 迁移与回退

唯一新增 SQL 版本 `202612070121` 的内容与迁移来源提交完全一致，只新增控制、批次、逐对象回执和失败表。候选原有 25 份迁移逐字节不变。隔离应用合同固定为 26 份迁移、最高版本 `202612070218`，且必须包含成功的账本版本 `202612070121`；每次服务事务逐项比对版本、成功标记与编译内嵌 SQL 校验值，缺失、中间版本内容变化、失败或额外迁移均拒绝。后续组合必须明确审核并更新合同。

回退先产生只读摘要，再显式提交该摘要。执行时逐项锁定本批回执及对象，要求完整状态（含版本、人工修改和身份来源）仍等于本批写后状态，且已知外部关系不存在。目录子对象按线路、分组、站点反向处理；只有同批可撤回子项允许先从依赖集合中排除。报价、试测任务、执行记录、标签/建议、外部子项或无法证明的使用一律保留并给出原因。人工对象不认领，不级联删除，不恢复或降级 SQL 迁移，不写任何下游。原 applied 回执永久保留，回退状态单独记录。

## 合成重放与验证

可重放输入：[`isolated.json`](../crates/migration-apply/fixtures/isolated.json)。先以现有管理员会话构造隔离服务，依次调用 `preview`、`approve`、`step`；只批准模型而不批准父组与父站会被拒绝。无写许可时只调用 `preview`。

```sh
cargo test -p api-manger-migration-plan -p api-manger-migration-apply --all-features --locked --no-run
# 仅专用私有 CI 设置 MIGRATION_LEDGER_ISOLATED=1 与合成 PostgreSQL URL
# 测试执行与编译分开，执行上限 55 秒，终止宽限 5 秒
```

来源分支的专用 `migration-ledger-ci.yml` 使用临时 PostgreSQL 18 服务；其工作流没有移入本组合分支，CI 接入另行处理。本组合新增和保留的 PostgreSQL 测试覆盖重复迁移、只读预演、默认关闭、批准父范围、同键重放与内容冲突、回执失败导致业务事务回滚、并发及重启续办、控制版本漂移、撤权、人工编辑、外部引用和回退。每个测试 schema 独立，测试结束（含断言失败）清理。本地只做编译、静态检查和离线测试；不启动数据库、浏览器、Docker、WSL 或完整安装包。

## 下一接点

正式应用入口尚未连接：需在候选中设计经过审核的输入来源、管理员批准 UI/CLI、受控作用域配置和兼容版本合同，不得简单开放隔离服务。稳定运行账户、正式标签人工确认、停用规则的实例映射、绑定所有权仍待对应候选组合。后续另验独立恢复库、同候选安装、影子运行与切换；本片不完成 #21 整体验收，不合并、不部署、不评论或关闭 Issue。

## 隔离候选 HTTP 合同（仅内部装配）

迁移控制 API 仅在显式 `router_with_migration_control(pool, auth, fixed_scope)` 装配且启用 `migration-control-test` 编译特性时挂载。标准 `router`、`router_with_auth` 和部署启动器均不挂载，生产默认不依赖执行服务。显式入口注入 `IsolatedFixtureRegisteredGroups`，不从请求或环境变量获取注册证明。每次请求复用候选 Cookie 与精确 Origin 解析，当前管理员 Configure、控制版本和迁移合同均在服务事务内再查；不调用会提前刷新会话的产品写中间件。数据库连接主机仅允许回环地址/localhost，并从服务连接读取实际数据库名 `migration_ledger_fixture`；输入声明不是隔离证明。应用和预演要求启用，历史回执和回退预演仍保留来源合同的只读证据能力，执行回退要求启用。

```text
POST /api/v1/legacy-migration/previews
POST /api/v1/legacy-migration/approvals
POST /api/v1/legacy-migration/batches/{operation}/step
GET  /api/v1/legacy-migration/batches/{operation}/receipts
POST /api/v1/legacy-migration/batches/{operation}/rollback-previews
POST /api/v1/legacy-migration/batches/{operation}/rollbacks
```

预演请求只含 `{ "input": "<白名单规范 JSON 原文>" }`。批准请求还需给出 `preview_id`、稳定 `operation_key` 和 `approved_item_keys`；预演输入须随请求重传。服务端重算计划和目标状态，绑定原始输入摘要、完整批准集、预演、管理员、来源和控制版本；审批时间、actor、scope、数据库、权限和回调地址都由服务端掌握，客户端多传字段会被拒绝。逐步及回退请求仅可提供 `limit`（1 至 20）和对应只读预演 ID。响应只返回稳定旧键、对象键、状态、固定原因和版本，不返回行内容或凭据证据。批准最多 100 项，原始输入最多 256 KiB，HTTP JSON 包装最多 1.6 MiB；同操作重放原回执，原始输入任意改动均冲突。

回退需先获取回退预演，再提交其 ID；一次仅处理最多 20 项。它重新检查完整对象状态、批次归属和外部使用；不可证明时保留并返回固定原因。候选新增图标、收藏、分类证据/分析与质量引用也阻止目录回退，避免级联擦除图标。真实 Axum handler 与合成隔离 PostgreSQL 测试已编入；本次未连接数据库、未推送、未运行 CI，不能据此声明这些 PostgreSQL 场景已通过。

清理：隔离测试 schema 在结束时删除，CI 服务随作业销毁；本机保留正常 Cargo 缓存及交付分支，没有后台服务或数据库。证据报告只放工作树 `.tmp/`。

## 经复核的单目的地停用规则

停用规则移植保持来源语义，适用上文固定候选迁移合同。旧规则的关键字、正则正文及价格上限未导出，因此导入不是恢复旧语义：必须明确选择 `replace_with_confirmed_tags`，重新给出全部当前 `RuleSpec`。不知道旧语义的 `other`、缺字段、重复规则选择、多目的地（即使重复相同目的地）、源规则或目的地不唯一均保留待审或拒绝输入，不能靠旧 enabled、名称、URL、标签或候选声明推导资格。

可复现合成输入为 `crates/migration-apply/fixtures/reviewed-rule.json`。新增可选白名单 `review.rules`（默认空数组），每项含：

- `instance`、`rule_id`、`target_id`、`group`：精确旧来源、规则及唯一目的地。
- `semantics`：只允许明确替换为 `replace_with_confirmed_tags`；不执行旧 regex/keyword。
- `registration_version`：期望当前权威注册版本，正整数。
- `spec`：明确名称、稳定 `target.instance_id`（服务端目标键）、`target.group_id`、稳定标签键、`match_mode`（any/all）、正数 `max_multiplier`、完整合法模拟方案（含 key/version、固定 deterministic_simulation executor、rounds、checks）。enabled 与 allow_suggested_tags 只能为 false；不提供开启、调度、排队或下游命令。

`reviewed_rule` 计划行只有通过离线唯一性及规则校验才携带候选；最终还须通过当前管理员逐项批准。输入不是权限、注册、标签确认或方案相等性的证明。操作键绑定原始输入摘要和旧键；稳定规则 ID 只由来源及旧规则键计算，换目的地/内容/操作也不能克隆或覆盖同一旧规则。重放只返回原回执，pending 重试仍重查全部门禁。

### 权威注册事务端口

`IsolatedMigration::new` 不提供规则注册查询；默认固定返回 `registered_group_lookup_unavailable`。仅受信内部装配可通过 `with_registered_groups(Arc<dyn RegisteredGroups>)` 提供实现；隔离 HTTP 显式装配已注入本候选适配器，生产启动未注入。`RegisteredGroups::lookup` 使用调用方的同一 `PgConnection`，以 `FOR SHARE` 锁定 `access_instance_targets`、`downstream_simulation_targets`、`access_instances`、映射行与目录分组；精确匹配实际实例、stable_key 和下游 group_id。版本与启用来自原注册表，不能由关联表或输入伪造；`allow_bind` 不授予迁移写下游的能力。

候选没有从下游模拟分组到目录分组的权威关联，不能比较两个角色的 group_id 或名称来补造。测试专用 `fixtures/registered-groups.sql` 仅在临时合成 schema 创建 `legacy_migration_fixture_groups`：以外键约束现有实例稳定目标、下游模拟注册和目录分组，并由同事务查询额外核对注册本身的 stable_key。此表不进入正式迁移、没有普通产品写入口，缺表或缺行返回 `registered_group_missing`；产品组合必须提供经审核的真实关联证据，否则继续只读待审。合成标签使用独立键 `migration_codex`，遵守候选分类/标签全局键唯一性。

服务另外要求实际实例等于受控迁移 scope 实例，且当前管理员仍拥有 Configure；即便管理员拥有两个实例也不能跨 scope 导入。注册 origin 与目录站点 URL 都必须为 `.invalid`。注册状态、目录站点/分组、标签、分类、方案完整内容纳入批准证明，变化后不可沿旧批准写入。

预演/批准/应用均核对当前注册版本与完整状态、目录分组及同分类的活跃确认标签、当前已注册模拟方案与所选方案的完整 JSON 相等。未确认或停用标签、缺失/停用注册、方案缺失/同 key+version 不同内容均阻止写入；批准后任何证明漂移暂停该批并写固定冲突原因，不扩大批准范围。预演最终回滚，业务、账本及审计不落盘。

### 写入、恢复及回退

`intake::postgres::migration` 是仅 `isolated-migration` 特性下的事务业务端口，复用 `RuleSpec::validate`、方案注册、规则版本保存、不可变 scope 及正式审计。规则与账本回执共同提交；回执失败时规则、scope 与审计一并回滚，重启后可以重试 pending 原项。新规则固定停用且只用确认标签，不写 intake_jobs / intake_executions / 下游。

回退先只读预演，执行前再核当前 scope、注册/标签/方案证明和规则完整状态。只有本批成功回执、current_version=1、恰好一份未删除停用历史、无任务或执行引用才能通过同一 intake 端口追加 version=2 的 deleted 墓碑及审计/不可变 scope；不物理删除规则、历史、方案或原应用回执。编辑/启用/人工停用后产生的新版本、手工对象、使用记录和无法证明归属的对象均保留。墓碑仍占稳定 ID，再导入不会复活它。

保留专用 PostgreSQL 测试 `disabled_rule_atomic_replay_duplicate_identity_and_tombstone`、`disabled_rule_registration_tag_plan_and_permission_fences`、`disabled_rule_rollback_refuses_edits_uses_and_manual_identity`，并增加 `candidate_registered_groups_exact_mapping_and_default_denial_are_read_only`、`candidate_catalog_references_preserve_icons_evidence_and_quality_history`。HTTP 合同测试新增真实适配的规则创建、重放、精确墓碑回退和会话只读断言。真实执行结果只认本组合提交的后续专用 CI；本次只编译 PostgreSQL 测试，未运行它们。

组合顺序：先固定运营候选，再叠加本迁移提交并验证全部 26 份迁移合同；随后单独接入受限隔离 CI 与管理员操作界面/输入来源。真实分组关联证据、旧绑定所有权映射、实际升级与安装/切换验收仍未完成。此本地提交不是产品迁移开关启用或部署许可。

## 同候选包的合成往返演练

私有 Linux 安装作业增加 `legacy-roundtrip`，在原 `negative` 后执行，随后仍为原
`planner` 与紧邻的原 `always` 清理。没有改变触发、checkout、授权、旧包 SHA 或标准包成员。
专用测试体在安装前从确切候选源码预编译，独立于 55 秒运行限时，且不进入标准归档。

```mermaid
flowchart LR
    A[核验候选包与完整 SHA] --> B[包内真实 planner dry-run]
    B --> C[同 dossier 与 plan_id 的隔离 HTTP 预演]
    C --> D[精确批准与逐项事务应用]
    D --> E[原批准重放与冲突隔离]
    E --> F[回退预演与安全撤回]
    F --> G[固定证据与精确清理]
```

包内规划器与候选测试体必须对同一份 `packaging/fixtures/legacy-roundtrip.json` 得到相同计划身份。
固定资料包含两条站点→分组→模型线路、逐项确认标签、按已登记合成映射重新审定的停用规则，
以及不能证明当前所有权的旧托管、手工、停用和网关引用。后者只保留 `review` 回执，不生成绑定，
不访问下游。地址仅使用 `.invalid`，无真实记录或凭据。

执行仍经真实登录 Cookie、Origin、管理员角色、Configure 权限和 `IsolatedMigration` 事务；
仅在本次新建角色拥有的 `migration_ledger_fixture` 中装配。默认产品路由继续返回 404。
规范输入预演逐表比较全部持久字段，包含会话和审计。审计与回执分别注入故障，验证业务对象和
逐项回执同事务回滚。应用后核对保守状态、父子关系、审计关联、停用规则及零任务/零执行。

同一批准重放必须保持完整状态不变；变动输入和过期回退预演必须冲突。标签回退仅撤回本批
新增关联；停用规则通过现有事务追加删除墓碑。第一条链发生人工编辑或存在引用时保留，第二条
未漂移链撤回三个对象；手工映射哨兵保持原样，原应用回执继续可读。标签变更后的版本递增也
属于真实漂移，不能重置版本以强行删除父对象。

成功只认测试正文最后产生的固定阶段列表、候选 SHA、输入摘要、计划 ID 和计数；零测试、
环境缺失、列表、跳过、只编译、非零退出或部分证据均不通过。失败只输出固定错误码，测试输出
不上传。数据库角色的随机所有权标记与创建同事务提交，清理须同时匹配角色标记和数据库 owner，
不能删除预存在或他人拥有的库。新库、角色和专用构建均有独立 `always` 清理。

本地仅运行离线编排测试、Rust 纯测试、预编译和列名；没有启动 PostgreSQL 或执行此正文。
必须在已明确批准的同 SHA 私库工作流实际运行后，才能形成候选包合成往返证据；它仍不能替代
真实旧数据所有权核对、真实注册适配或独立授权的生产切换。
