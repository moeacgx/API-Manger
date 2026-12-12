# 后端架构与模块交付约定

部署基线是**一套安装一个组织，可登记多个 NewAPI 下游实例**。以下按本仓库的 API 和 Worker 装配入口描述模块所有权、默认行为与安装选项。验收结果须按实际运行的固定提交记录。

## 进程、依赖和组合根

```mermaid
flowchart TB
    UI[管理端：同源 Cookie] --> API[api-server：HTTP、认证、应用装配]
    W[worker：模拟试测、模拟绑定、质量队列] --> I[intake / downstream / quality-jobs]
    API --> M[目录、访问、发现、入库、质量及运营应用接口]
    I --> P[各模块拥有的存储与受信适配端口]
    M --> P
    P --> DB[(单安装独立 PostgreSQL)]
    API --> RT[runtime：配置、连接池、信号]
    W --> RT
```

两个进程不互相依赖，分别拥有最多 5 个连接的池。Axum 负责 HTTP 装配，Tokio 负责异步与关闭，SQLx 管理 PostgreSQL 访问和显式迁移。图中端口存在不等于已安装真实外部提供方；用户模型请求不经过本控制面的 HTTP 入口。

实际依赖以 [Cargo workspace](../../Cargo.toml) 和各 crate 清单为准。当前 `catalog → access`、`discovery → catalog/access`、`intake → catalog/access/downstream`、`quality-jobs → quality/catalog/access`、`traffic-store → traffic`、`finance → access`、`ops-assistant → access`；`migration-plan → intake`，隔离 `migration-apply → migration-plan/catalog/intake/access`。API 组合跨模块投影；Worker 二进制装配入库、模拟绑定和质量任务，另有默认未调用的流量采集库入口。

领域规则应保持不依赖 Axum，外部调用通过受信端口；不能把这个要求误写成“所有 crate 都是纯领域库”：目录、访问、入库、质量排程、流量存储、财务账本和知识模块均已包含 SQLx 应用/持久化层。扩展应沿现有应用接口、事务端口和数据所有权推进，不再创建无调用方的空层或猜测生产 schema。

## 当前模块、写入所有权与合同

| 模块 | 拥有的事实与对外边界 | 默认装配及未完成边界 |
| --- | --- | --- |
| 目录 `catalog` | 站点与确认别名、分组/模型线路、分类与标签版本、人工确认/独立建议、来源快照、报价历史、上架事实与目录投影；[目录口径](../operations-catalog.md) | 目录与分类 HTTP 已挂载；建议不覆盖人工确认，来源/授权/上架不能互相代替。当前候选已挂载 Cookie 管理员同源的 `/sites/{id}/groups/manual` 与 `/groups/{id}/lines/manual`，由对应父级 metadata 版本创建未上架对象；历史无 `/manual` 的写路由及授权假夹具仍仅内部测试使用。固定旧包没有这两个正式手工入口。 |
| 访问与凭据 `access` | 人员、初始化标记、实例及稳定映射、显式授权、会话摘要、登录预算、审计；分用途凭据密文、版本、授权及撤销墓碑；[身份](../admin-access.md)、[安装设置](../installation-setup.md) | Cookie 和设置路由已挂载。上游管理、模型测试、下游管理是三个独立用途；默认无创建/轮换验证器。受信 PAT 安装和 ModelTest 委托有显式端口，不是默认启用的真实授权。 |
| 来源发现 `discovery` | 来源配置、采集许可激活、操作状态、导入/刷新回执及版本；通过目录接口保存快照、图标和合并事实；[发现合同](../public-site-discovery.md) | 路由已挂载，来源由服务端配置，缺省无启用源。原站受控采集和上游 PAT 核验端口存在，但 PriceAI/Veridrop 或任意站点可访问不等于获许可；浏览器不能提交权限证明或任意采集 URL。 |
| 质量 `quality` / `quality-jobs` | 前者拥有能力协议、执行与证据规则，后者拥有不可变计划、预算、领取/栅栏、逐轮证据和受限作品生命周期；[执行器](../model-quality.md)、[排程](../quality-scheduler.md) | 质量 HTTP/队列已接线，默认 Worker 使用 `Unconfigured`，真实目标、凭据委托、作品存储、渲染与人工复核须分别安装。合成 `protocol_fixture` 或候选排名不构成真实质量结论。 |
| 入库审批 `intake` / 下游 `downstream` | 规则版本、资格预览、入队执行/任务、审批与绑定队列；下游拥有提交意图、托管证据、绑定身份、读回及恢复回执；[入库 API](../intake-api.md)、[绑定合同](../downstream-binding-contract.md) | 同源审批已挂载，Worker 的试测与绑定使用确定性模拟器；真实下游写入、调度命中及手工保护的隔离验收尚不能由模拟证明。 |
| 流量 `traffic` / `traffic-store` | 指标/保护规则与固定统计协议、持久登记和观察/fence；HTTP 只读取已授权目标与历史；[持久化](../traffic-observation-store.md)、[持久许可](../traffic-durable-authority.md)、[历史读取](../traffic-history-read.md) | 历史路由已挂载但开关默认关闭；[单次采集端口](../traffic-collector-local.md) 不由默认 Worker 调用。聚合观测不等于完整封窗、托管所有权或自动保护授权。 |
| 财务 `finance` | Decimal 核算、最终账单/请求尝试证据、账本、来源许可及目标投影；不修改目录报价或流量；[财务合同](../operations-finance.md) | 财务只读路由已挂载但开关默认关闭。目标/来源登记、账单与覆盖证据须可核验；未知成本不能写成零或毛利，真实账单/外部许可未由合成测试提供。 |
| 知识 `ops-assistant` | 带来源许可的知识修订、头版本、人工回退与审计；API 的知识/咨询适配器联接受信证据；[知识合同](../ops-assistant.md) | 路由已注册，默认未安装 `TrustedKnowledge` / `TrustedConsultation`。人类 Cookie 不是 Agent 身份；对话、建议与预览不直接写目录、调度、财务或下游，默认没有外部模型提供者。 |
| 安装与迁移 | `migrations/`、API 显式迁移/初始化、`packaging/` 包身份与检查；旧数据计划/应用账本由 `migration-plan` / `migration-apply` 管理，通过目录/入库所有者事务端口写入；[安装](../installation.md)、[升级恢复](../upgrade-recovery.md)、[旧元数据](../legacy-migration.md) | 安装/备份/独立恢复工具与合同已存在，正式平台限定 Ubuntu 24.04 x86-64/PostgreSQL 18。旧元数据应用受隔离特性、固定库和标记约束，默认 API 不挂载迁移控制，不是生产导入入口。 |

跨模块读取优先使用公开查询和事务端口；已存在的跨模块投影须遵守其合同中的身份锁、版本与来源授权顺序。写入必须由拥有该事实的模块执行，不能绕过所有者直接更新表。对共享迁移目录由负责人协调编号，任何已应用迁移只追加、不改写。

## 默认注册、开关与受信安装

[API 组合根](../../apps/api-server/src/lib.rs) 默认注册 health、auth、setup/credentials、目录/分类、发现、入库审批、质量、运营首页、财务、流量历史、知识及咨询路由。注册不承诺对应数据或提供方可用：

- 财务 `API_MANGER_FINANCE_READ_ENABLED=true` 和流量历史 `API_MANGER_TRAFFIC_HISTORY_ENABLED=true` 只打开只读面，仍需当前会话、明确实例 Read 和受信目标/来源登记；缺省关闭，不能由客户端开启。
- 公开来源通过 `API_MANGER_DISCOVERY_SOURCES_JSON` / `API_MANGER_DISCOVERY_FETCH_GRANTS_JSON` 的受信配置与许可激活；默认空配置不会产生外部采集。原站刷新仍须逐项核验许可、版本、截止时间及固定端点，不允许通用 URL 抓取。
- 默认凭据接口可报告元数据和 `validator_unconfigured`，没有读取凭据正文的 HTTP 入口；未配置该用途验证器时创建和轮换失败。标准 API 仅在显式配置受保护上游 PAT 密钥文件时装配 `upstream_admin` 验证。Worker 的 ModelTest 使用独立受保护文件和已登记引用；它不会验证、录入或轮换凭据。见 [安装合同](../installation.md)与 [质量排程](../quality-scheduler.md)。
- 知识默认返回固定不可用。包外受保护 `operations_knowledge_mode` 缺省或精确 `off` 关闭；精确 `read_only` 由安装器仅向 API 白名单注入 `API_MANGER_OPS_KNOWLEDGE_MODE=read_only`，独立 serve 在监听前解释。标准组合根将同一池的 `trusted_catalog_quality` 收紧为 `TrustedKnowledge::read_only()`，仅启用现有授权列表/历史；追加与回退在原 Cookie/Origin 边界之后、正文解析和命令端口之前固定返回 `503 knowledge_not_configured`，不刷新会话。非法值和 `human_commands` 固定拒绝，不降格；不影响原隔离受信装配的权限及行为。所有角色不继承宿主同名变量。此配置不发放登记、来源许可、能力或写权，也不访问外部。咨询默认关闭；安装方包外受限 JSON 的可选布尔 `operations_consultation_enabled` 仅为 `true` 时，由 `install.py api` 白名单注入 `API_MANGER_OPS_CONSULTATION_ENABLED=true`。独立 serve 入口在监听前只解释未设置/精确 `false`/精确 `true`，其他值以固定 `OPS_CONSULTATION_CONFIG_INVALID` 拒绝。启用只在全局冷启动门禁之前向同一正式池的 `router_with_auth` 安装固定 `TrustedConsultation::registered_quality`（`Registered + LocalResponder`）；不创建许可，不接受 URL/任意 Provider/外部工具，不启用知识写入、Agent、动作预览/执行或其他来源。此配置不表示已登记、已获准或已验收；真实实例 Read、知识 Read、精确目录试测登记/激活、质量披露及操作历史的独立授权仍分别核验，未登记和撤权沿用现有合同，正式目标只能另经批准的登记流程提供，管理员会话不能造目标。
- 完整知识页面须同时显式开启咨询读取和知识只读，并具备当前目标登记与各自权限；selector 必须取自咨询只读目标列表，前端不能猜测。知识只读、咨询和 PAT 可独立组合，知识开关不会顺带启用咨询；安装、冷启动与退出边界见[安装合同](../installation.md)。
- `router_with_migration_control` 还要求 `migration-control-test`，执行服务要求隔离条件；默认主程序不调用。`isolated-fixture` / `m2-seed` 是内部合成夹具，不属于初始化路径。

这些边界依据代码与合同核对，未在本次文档工作中执行。后续实际交付必须报告默认入口、明确开关、真实许可与测试夹具分别是什么，不把全特性测试组装冒充默认发布行为。

## 身份、凭据与外部副作用

正式业务身份为同源 HttpOnly Cookie；静态 Bearer 和授权假夹具仅在 `cfg(test)` 的历史内部构造器使用，正式 router 不回退。登录/退出要求精确 `AUTH_ORIGIN`，受保护命令在模块事务中复核会话、角色、实例、独立授权与版本；管理员没有全部实例的自动旁路。用户名/显示名称、浏览器角色、普通实例 Read 都不能充当凭据用途或外部写入授权。

凭据仓已实现按 `upstream_admin`、`model_test`、`downstream_admin` 隔离的引用、信封加密、轮换和撤销。标准安装不继承库层的 `CREDENTIAL_STORE_KEYS` 或 `CREDENTIAL_STORE_KEYS_FILE` 兼容变量。正式 Linux API 和 Worker 分别读取各自受保护的包外文件，使用已验证的同一文件句柄；明文不进入包、日志、前端或 Agent。权限与历史密钥恢复按 [安装合同](../installation.md)核验，另行核对厂商许可和用途范围。

外部动作先核精确实例/目标/用途、受信登记和版本，事务外做有界网络验证，提交前重新锁定授权与版本。撤权、未知结果和过期证据不能被自动重授、重试或改名绕过。下游绑定按实例、渠道、分组和模型稳定 ID 定位；没有托管证据的手工对象不改不删。发现、收录、授权、质量、审批、实际同步是各自独立状态；真实流量、主动试测、目录报价和已对账成本分别记账。

## 启动、关闭、迁移和恢复

1. 准备独立 PostgreSQL，按 [根 README](../../README.md) 显式执行 `cargo run --locked -p api-server --bin api-server -- --migrate`。它在 30 秒整体预算内应用内嵌迁移并回填目录报价排序键；SQLx 记录版本与校验，`build.rs` 监听迁移目录。超时/失败须核查账本及回填，不能默认未提交或直接开放业务。
2. 空库在本机交互终端执行 `--init-admin`，回环 DB URL 不含 query；不接受密码参数、环境或管道输入，不提供初始化 HTTP。初始化只可一次，已有账号/永久标记不能用删表方式重置。
3. API 和 Worker 独立启动，均不隐式迁移/初始化。API 先绑定 HTTP，再启动后台来源授权激活与门禁；激活事务提交前仍提供 live 200、静态入口，ready 与已挂载业务 API 返回固定 503。激活失败不会终止 HTTP；每次尝试最长 5 秒、间隔 1 秒串行重试，数据库恢复并由负责人显式迁移后，激活成功才放行业务路由。
4. live 固定 200，与数据库无关。门禁尚未打开时 ready 与业务路由为 503；激活成功后 ready 在 2 秒内执行 `SELECT 1`，成功 200 `ready`，故障 503 `not_ready`，不输出驱动错误或 DSN。ready 不验证所有业务表、授权或迁移兼容性。激活前恢复数据库并显式迁移会由后台重试自动放行；激活后数据库短暂故障则 ready 可在恢复后重新变为 200。进程已退出时仍需修复原因并重启。
5. Worker 并行运行模拟试测、模拟绑定与质量循环，关闭信号扇出三个角色；各自按队列合同处理有界等待、租约、恢复和未知结果。默认质量使用 `Unconfigured`，默认不调流量采集入口。Unix SIGINT/SIGTERM、Windows Ctrl+C/Ctrl+Break 正常退出，连接池关闭最多 5 秒；不再描述为仅做周期数据库检查。
6. 开发 Cookie 用 API 同端口发布 `ADMIN_WEB_ROOT` 静态构建，显式本机 HTTP 例外；Vite 代理只可作为公开健康探测与界面开发路径。正式模式使用精确 HTTPS origin、Secure Cookie 和同源反代，按 [安装合同](../installation.md) 核验包、配置、schema、初始化和运行角色。

安装升级与恢复已有 `packaging/install.py`、清单校验、备份/恢复合同及私有演练工作流，不再标为“未实现”。候选专有 fresh 已接入“站点创建及读取 → 父级 metadata → 手工分组 → 分组 metadata → 手工线路 → 独立目录详情”的三层断言，精确检查八字段回执、父关系与默认未上架；这与固定旧包基线用确定性合成 SQL 建立恢复种子的历史分片不同。此处仅完成离线回归接线，未执行新的候选实装、合成导入、旧库迁移或生产切换；原 55 秒、同 SHA 私有显式授权和清理门禁不变。但离线工具、合成数据库演练和正式部署是不同证据：恢复目标必须是另一空数据库、另一安装/持久目录，不执行 down migration，不将旧程序直接连到升级库。密钥/证书另行受控备份；最终候选仍需经过明确授权的同一 SHA 安装、真实登录、数据权限核对和独立恢复，详见 [升级恢复](../upgrade-recovery.md)。

## 后续模块与 Agent 交付约定

- 先说明基线 SHA、模块所有者、真实入口、输入/输出、默认关闭项和适配器许可；通过相对链接引用上表合同，区别合同中的历史分片说明与当前组合行为。有无法核实之处写限制，不为对齐文档改命令或降低鉴权。
- 纯规则与应用/持久层分清；目录报价由目录维护并按同一 Decimal 规则计算，财务只能引用。入库通过目录资格及事务接口复核；质量证据必须保留来源、计划/模型/映射版本与有限时间窗，模拟不升级为真实合格。未知下游提交先读回，不能盲目重发。
- 写权按路径和模块分配，跨模块接口/迁移由负责人协调；禁止绕过 access 或所有者事务。新增 SQL 只追加，锁文件继续跟踪，工具链固定，构建/测试使用 `--locked`。
- 以当前 [后端工作流](../../.github/workflows/backend-ci.yml) 的精确矩阵选择静态、默认、PostgreSQL 和隔离特性检查；先编译、执行最多 60 秒。管理端使用 [三分片 CI](../../.github/workflows/admin-ci.yml)。本页不宣称本候选这些检查已执行或通过。
- [历史 M1 网页流程](../../.github/workflows/m1-path-ci.yml) 仍有触发条件但使用旧令牌，不能作为 Cookie 候选门禁成功证据；[M2 固定候选路径](../../.github/workflows/m2-path-ci.yml) 与 [安装演练](../../.github/workflows/install-package-ci.yml) 有显式 SHA/私有仓库/授权条件，不能在日常文档工作中触发。
- 同一候选的真实验收另行核对已知业务内容、权限拒绝、200/503 恢复、键盘重试焦点、登录/退出与关闭；代码存在、健康 200、合成测试或其他 head 的 CI 不能替代。报告只放 `.tmp/`，清理仅任务自有资源，保留交付所需仓库和证据索引。
