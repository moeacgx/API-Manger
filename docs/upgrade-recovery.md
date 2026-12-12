# 候选升级、独立恢复与正式切换边界

所有真实备份、恢复、停写、切换和生产数据迁移必须另行授权。本片只在私有 CI 独占 PostgreSQL 18 中生成假数据；不读取旧生产库，不覆盖用户数据库，不创建 Release、不公开发布安装包、不合并 PR。

## 版本、迁移与回退原则

候选兼容预检以 `a6189bc13a315ba2fd04df625e6bfad3d157cb55` 的
`202612070112_installation_setup.sql` 为明确契约：该迁移为既有实例增加 `version=1`，为既有用户增加 `management_version=1`。
跨版本实例摘要使用基线公共字段 `id/display_name/enabled`；升级前恢复、旧包恢复及旧库保持不变的比较仍使用原同 schema 全列实例摘要，授权、规则、作用域和审计摘要全部保留。
基线另存两名合成用户及两个合成实例的确切 ID 集合；升级后先核对候选包迁移清单的文件名、版本与固定 SQLx SHA-384，再核对数据库迁移账本成功记录及同一校验。
随后独立检查完整用户/实例集合的数量、ID 和每行初始版本均为 1，不通过过滤现存行推断完整性。
迁移缺失/不符返回 `UPGRADE_SETUP_CONTRACT`，缺列、缺行、多行、ID 替换或版本漂移返回 `UPGRADE_SETUP_VERSION_ROWS`；基线身份集合错误返回 `UPGRADE_SEED_IDENTITY`，均不输出原始行或驱动错误。
其他 `SELECT *` 涉及 `access_instance_targets/access_grants/intake_rule_versions/intake_rule_scopes`：核对上述基线与候选迁移后未发现列变化，因此不作未经证实的修改。
这组离线回归只验证比较与拒绝逻辑；旧失败 `46964579322` 保留，仍需最终同一固定候选获批后的一次真实安装/登录/恢复演练，不能据此签收 #21。

安装包身份为应用版本加确切源码 SHA。候选必须与安装、恢复及最终业务组合验收使用的包相同；任何源码/依赖/迁移变化都会产生新候选，不能沿用旧候选的完成声明。当前首次草稿以 #29 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c` 的旧包作为可重建对照，不称其为已发布正式版本。旧树有 11 个 SQL 迁移，本次接线基点 `be4a28e3743242f30ed61962201eb2542be673c2` 有 30 个；原 11 个 blob 完全一致，其余为追加。CI 必须验证空库、实际追加迁移、重复迁移与旧包恢复，最终数量及校验以确切候选清单为准。今后新增迁移必须追加，绝不重写既有 SQL；升级脚本会核对 SQLx SHA-384 和包清单 SHA-256，拒绝分叉或更高 schema。

恢复默认目标必须是**另一空数据库、另一安装目录及独立持久目录**。不执行 down migration，不把旧二进制直接指向已升级库，不覆盖旧库。旧包与旧库保持可用直到新候选完成所有验证。包入口不注册服务、不切换链接、不删除旧包、也不代替人工批准数据库变更。

```mermaid
flowchart LR
  A[旧包与旧库保持独立] --> B[授权后生成一致性备份]
  B --> C[新空库恢复与新包迁移]
  C --> D[数据/权限/规则/审计比对及真实登录]
  D -->|全部通过且另获切换授权| E[受控短暂停写与分组切换]
  D -->|失败| F[停止推进；保留旧系统]
  B --> G[另一空库恢复并使用对应旧包]
```

新库失败不会破坏旧库；回退依靠已验证的旧包和相应快照，不依赖生产迁移倒执行。

## 受控 PostgreSQL 备份/恢复操作模板

仅供审批后的专用环境使用。先核对 PostgreSQL 客户端/服务端均为 18、源/目标库和包 SHA；目标由 DBA 预先建立为全新空库，检查数据库所有者、表/序列权限、编码及 locale。下列模板不包含建库/覆盖/切换命令，禁止对未知目标执行。连接信息从 `0600` 的受控 libpq service / passfile 读取；不要把口令放在参数或日志中。

```sh
# PGSERVICEFILE / PGPASSFILE 由受控终端预设；备份目录为 0700，umask 为 077。
pg_dump --dbname=service=approved_source --format=custom --no-owner --no-acl --file=/approved-backup/old.dump
pg_restore --list /approved-backup/old.dump
# approved_empty_restore 必须指向另一已核对的空库；不使用 --clean。
pg_restore --dbname=service=approved_empty_restore --exit-on-error --single-transaction --no-owner --no-acl /approved-backup/old.dump
```

逻辑备份采用一致性快照；持续写入会造成备份后差异，因此最终切换仍需单独规划短暂停写或受控增量对账。`--no-owner --no-acl` 不备份集群角色/授权：由 DBA 按已审批的角色清单在新库重建运行权限，禁止直接导入包含真实口令的全局角色转储。密钥、证书和非数据库资产走独立受控备份流程，不能放进交付包、报告或 CI 日志。

恢复后先用对应包 `verify`、`version`、`check`；新版本升级时再显式 `migrate` 并重复执行验证幂等，服务角色本身绝不迁移。比较业务目录记录、稳定实例映射、角色/授权作用域、停用/手工保护规则、版本引用，以及只含固定事件/资源版本/结果码的脱敏审计摘要。不能只比较总行数或健康请求；必须真实登录、读取一个已知目录项，验证只读及跨实例拒绝。已有安装不能再次初始化管理员。

## 私有 CI 证据

### 两种检查与唯一完整演练入口

普通 PR 仅运行 Ubuntu 24.04 的 `离线安装防护` 作业：归档/配置/schema 决策单测、受控假 psql 子进程、容器桥参数回归及诊断注入负例；该作业无 PostgreSQL、容器、浏览器或应用服务。安装脚本专用分支 `feat/issue-21-install-package` 的既有 Backend CI 自动数据库作业也跳过，之前基础提交的成功结果保留，不冒称它们属于新 head；其他开发分支的后端门禁不变。

完整安装/备份恢复作业仅有 `workflow_dispatch` 一种入口。负责人另行批准最终候选后，将现有指定私有验收 ref `feat/integration-product-acceptance-candidate` 固定到完整 SHA，并只执行一次下述模板（本轮没有执行）：

```sh
gh workflow run install-package-ci.yml --repo moeacgx/API-Manger \
  --ref feat/integration-product-acceptance-candidate \
  -f candidate_sha=<批准的40位候选SHA> -f confirm_rehearsal=true
```

先完成无服务 guards：必须为私有仓库、确认值为 true、输入为 40 位小写十六进制 SHA，且与 GitHub 本次 ref 的实际 SHA 完全相同；不相同则失败，尚不创建数据库容器。若分支前移，不能借输入旧 SHA 掩盖差异。后续检出并构建这个确切 SHA（不用合成 merge SHA）；旧应用包仍固定 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c`，两包共用此候选的配方 SHA，应用身份分别记录。工作流不自动重试；负责人需核对是否已有该 SHA 的演练记录后才触发一次。

历史失败 run `46964579322`（head `46f866c30bf0755d94956867029ecff5a0bc7bd6`）保留不变：旧包首个 migrate 失败，未到初始化、真实登录、备份或恢复。后续离线回归从这个确切提交复现 URI 被传入 PGDATABASE 以及错误码被丢弃的行为；修复和离线绿灯不改变这次失败，也不构成 #21 已验收。本轮不手动触发新演练、不重跑旧 run、不替换旧证据。

`packaging/ci_rehearsal.py` 不随包交付。工作流从精确基线与精确候选各构建一次归档，校验、分别解压，从包内入口执行：

候选空库安装是独立 `fresh` 阶段，位于旧包 baseline 与候选 upgrade 之间，仍只在现有私有、显式确认且 SHA 完全匹配的手动 job 内执行，使用同样的 55 秒加 5 秒强制退出上限。它不复用恢复后的旧库，也不复用 negative 的 `package_empty`：固定使用 `package_fresh`、独立持久目录/配置/连接池与回环端口 `18085`。DB 角色仍为受检的 `package_owner`；首管理员为独立的合成 `package_fresh_admin`，使用本次作业单独生成的口令，旧包管理员/只读账号不变。

PTY 诊断将首次创建与重复初始化分别标为 `first` / `repeat`，阶段只使用固定 `login_prompt`、`password_prompt`、`confirmation_prompt`、`credentials_sent`，退出分类只使用成功、预期拒绝、意外成功/失败、信号、超时等固定代码。child 已退出时额外读取 PTY 内核缓冲的尾部输出，再判断既有固定成功/拒绝提示，避免在 waitpid 后遗漏紧邻退出的提示。密码回显时只报告固定安全码，不持久化/输出 transcript、登录名、连接配置或原始错误。ECHO 尚未关闭时不会提前写密码，仍继续观察 child 状态，而不是跳过退出检查。受控离线回归验证模式/阶段/退出码区分和 PTY tail drain；本地 Windows 没有 POSIX PTY，因此没有声称跑过真实 PTY 初始化。

旧托管 run `47104910888` / job `144248136003` 的原始结果“交互初始化结果不符合预期”没有暴露当时 first/repeat 阶段和 child exit；由此只能确认检查结果过于粗糙，不能从该记录断言具体失败发生在哪次初始化。此次对诊断与 tail-drain/termios轮询的窄化，不推断旧 run 的已证实根因，也不覆盖或重跑原证据。

该阶段先用候选归档的版本入口核对应用 SHA 与配方 SHA 均等于本次候选，再核对数据库无用户表，然后显式迁移两次、package check、真实 PTY 初始化以及重复初始化拒绝。两个候选包进程启动后依次验证：匿名目录请求 401、同源 Cookie 登录与会话读取、写入仅用于候选空库的 `.invalid` 合成站点、以返回 ID 和固定字段读取核对唯一站点，然后通过当前候选正式手工入口创建并独立读回未上架分组和模型线路，最后注销 204、再次匿名读取 401。只有 API 和 Worker 都正常退出后才记录成功。

仅 `package_fresh` 的原受保护包外 JSON 增加字面布尔 `finance_read_enabled: true` 与 `traffic_history_enabled: true`；旧包、升级、恢复和负例库的配置保持原字节与语义。仍由候选 `install.py api` 校验清单、配置、schema 并以原独立持久目录启动，不直接运行二进制、不向宿主环境添加变量、不插入目标或许可。Worker 与其他命令是否接收变量继续由安装器原角色白名单控制。

在同一个 fresh API 上，原匿名目录 401 之后增加精确 GET `/api/v1/finance/targets` 和 `/api/v1/traffic/targets`，两者必须为实际 401；正式同源 Cookie 管理员登录之后、目录写入之前，再 GET 两条相同路由，必须分别为实际 200 和完整 JSON `{"items":[],"next_cursor":null}`、`{"items":[],"next":null}`。不允许缺字段、额外字段、非空目标或非空游标，不以健康检查、字符串包含或创建假登记代替。失败按内部固定步骤返回 `FRESH_FINANCE_UNAUTHENTICATED_FAILED`、`FRESH_TRAFFIC_UNAUTHENTICATED_FAILED`、`FRESH_FINANCE_TARGETS_FAILED` 或 `FRESH_TRAFFIC_TARGETS_FAILED`，不转发响应和异常原文；立即停止后续业务请求，保持原服务上下文退出和 always 清理。

成功证据仅在所有原目录/注销/双进程退出断言通过后增加两个固定小对象 `finance_targets` 与 `traffic_targets`，各为 `{"unauthenticated":401,"authenticated":200,"empty":true}`，不保存配置、URL、ID、Cookie、口令或响应。仍为原有一次 fresh 步骤与原 55 秒外限，不新增作业、阶段或执行次数。离线回归只证明该计划与拒绝断言；实际包外配置→安装器→路由→Cookie→空清单的证据必须由最终同 SHA 获批私有演练提供。本片没有真实验收通过，也不证明任一外部来源许可、账本、计费、流量、会话锁等待或浏览器行为，不关闭 #21。

当前候选的 `POST /api/v1/catalog/sites/{id}/groups/manual` 和 `POST /api/v1/catalog/groups/{id}/lines/manual` 是正式 Cookie 管理员同源入口。`fresh` 仅在自身 `package_fresh` 库和回环服务内使用它们：先 GET 对应站点 `/metadata`，核对 kind、精确身份、名称及 `1..9007199254740991` 的安全整数版本（拒绝布尔、浮点和字符串），把这个版本作为 `expected_parent_version` 创建分组；再 GET 新分组 `/metadata`，核对身份、名称及实际版本后才创建线路。请求只包含原三个字段；两次 201 回执都严格核对原八字段 `kind/id/parent_id/parent_version/stable_key/display_name/version/listed`，新对象须为 `version=1`、`listed=false` 且身份不同于祖先，不额外授予上架或绑定能力。

随后独立 GET 站点详情，核对唯一站点→唯一分组→唯一线路的精确 ID、父子关系、名称、线路 model_key 和分组/线路未上架状态；站点/分组版本及分组默认空说明、无分类/确认标签一并核对。当前详情的分组与线路查询包含未上架记录，因此无需 metadata 兜底，更不能以创建回执冒充读回。Line 详情 DTO 没有 version，创建版本由八字段回执验证；分组稳定键由回执核对，不虚构详情中的 upstream_key。缺项、额外对象、移组/跨站或上架漂移都立即失败，不执行后续业务请求，仍由既有服务上下文及 always 清理路径收尾。

原 `catalog_write/catalog_readback` 站点证明保留，固定证据增加 `group_write=201`、`line_write=201`、`catalog_detail_readback=200`、`site_readback/group_readback/line_readback=true`、`manual_children_unlisted=true`。诊断仍用现有脱敏机制，仅增加内部固定步骤码 `FRESH_SITE_METADATA_FAILED`、`FRESH_GROUP_WRITE_FAILED`、`FRESH_GROUP_METADATA_FAILED`、`FRESH_LINE_WRITE_FAILED`、`FRESH_DETAIL_READBACK_FAILED`；不记录 ID、URL、响应或异常原文，不新增工作流作业/步骤/阶段，不增加原 55 秒上限。此接线只为最终同 SHA 的获批私有真实演练补充断言，离线 mock 不代表候选实装、合成导入、用户旧库迁移或生产切换已通过。

`fresh` 只持久化候选 SHA 与固定场景状态；不记录口令、Cookie、目录 ID、URL 或响应正文。任何阶段异常统一为对应固定 `FRESH_<步骤>_FAILED`，不转发异常文本。私有作业状态中的合成口令/配置随既有 always 清理删除；清理数据库白名单包含且仅新增 `package_fresh`，其他旧包/升级/回退/负例库的作用与流程不变。离线 mock 只证明顺序、隔离和失败门禁，不能算真实安装成功；新阶段仍须在最终固定候选获批后的单次托管演练中执行，旧失败 `46964579322` 保留。

- 空库迁移、重复迁移、真实 PTY 首管理员初始化和再次初始化拒绝；密码不回显、进程参数无秘密。
- 同源 Cookie 登录、合成目录与两个同名但不同 ID 的实例、停用规则；只读账号仅见已授权规则，越权读取/写入返回 403。
- `pg_dump -Fc` 真正备份，`pg_restore` 分别恢复到升级空库与回退空库；摘要一致后分别用新包/旧包再次登录及业务读取。原库摘要保持不变。
- 静态入口与 API 同一监听，拒绝源码/未知 API；错误 Origin、坏校验、外来文件、未迁移 schema、篡改迁移校验、管道初始化均拒绝。
- 每阶段 `timeout 55s + kill-after 5s`，编译单独执行；每个数据库操作、请求和子进程均有更短内部超时。阶段失败即停止后续演练，不反复开环境重试。
- `always()` 清理合成口令、配置、备份、解压安装目录、数据库及专用角色；服务在上下文退出中 SIGTERM 并等待结束。仅成功后保留私有 CI 正常构建归档、外部 SHA-256 和固定字段 `installation-evidence.json` 七天；runner 销毁清除构建缓存和工作区。无浏览器、无真实业务密钥。

## 目录身份、模型与人工确认的恢复判据

基线在初始化成功后创建两个合成 `.invalid` 站点，主站两个分组、对照站一个分组，每组一条不同模型线路。上架状态包含“组和线路均上架”“组未上架而线路上架”“组上架而线路未上架”；只有主站的指定分组通过真实 Cookie classification 请求人工确认为 codex 分类和合成标签，其他分组的确认集合必须为空。站点/标签走正式写接口；固定旧包 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c` 没有后续候选新增的 `/manual` 入口，其历史分组/线路创建路由受 `cfg(test)` 限制。因此旧包基线仍在演练数据库内使用原确定性合成 SQL 写入，不改旧包或打开开发入口。当前候选的正式手工创建仅接入独立 fresh，不能倒推成旧包能力，也不重写旧包升级/回退的目录关系合同。

固定写入规格和创建返回的站点 ID 组成预期事实，写入私有状态，不从升级后的两份响应相等来推断正确。每次旧包基线、候选双 migrate 后、独立旧包恢复登录，都读取完整站点列表及两个站点详情：精确比较站点 ID/名称/入口/状态/版本/分组数量，分组 ID/名称/说明/上架/分类/版本/人工确认集合，模型 ID/稳定键/名称/上架、站点与分组关系及共同状态。缺少、多出、重复、移动到其他组或站点、把标签附到错误分组都失败。Line DTO 两版均没有 version，所以线路版本由 SQL 摘要覆盖；候选新增来源历史、建议字段不作为旧版公共 DTO 字段比较，报价实时计算结果也不混入此静态恢复判据。

有序摘要新增 `catalog_groups`、`catalog_lines`、`catalog_group_tags` 和分类/标签定义的明确白名单字段。分类/标签在候选新增的规则字段不混入跨版本摘要，旧字段完整保留；分组/模型持久版本参与比较。升级前独立恢复、候选两次迁移后、另一空库用旧包恢复、最后原旧库未变四处均要求摘要相等，原授权/规则/作用域/审计检查和角色拒绝保留。基线先通过精确业务读取才生成两个摘要和备份，避免备份一个从未核实的空夹具。

新增失败仅输出 `CATALOG_SEED_FAILED`、`CATALOG_READ_FAILED` 或固定字段码 `CATALOG_SITES_MISMATCH`、`CATALOG_SITE_MISMATCH`、`CATALOG_GROUPS_MISMATCH`、`CATALOG_LINES_MISMATCH`、`CATALOG_TAGS_MISMATCH`；成功证据只增加固定布尔结果，不输出 ID、URL、SQL/响应正文或认证资料。私有 fixture 状态随既有清理移除。离线替身只验证比较与流程门禁，不证明真实安装、迁移或恢复成功，也不解释/覆盖历史 PTY 失败。

该补充不涉及 legacy import、真实外部绑定、供应商/受管绑定或下游写入。仍须另行批准最终固定候选同 SHA、同配方及包的单次私有演练和完整业务组合验收；工作流在默认分支的可达性由协调者确认，本轮未联网核查或触发，不能因 registry 显示 active 就推断可调度。

## 与 #31 的衔接和正式切换

#31 `1b3076f008b4ea384173cf19da453c5f727961e1` 只有已脱敏 v1 快照的离线预演契约；来源稳定实例 ID、严格白名单、确定性冲突清单和停用草稿不构成 apply。当前候选已将包内预演结果接到私有安装作业的专用合成往返阶段。同一固定 SHA 需要实跑并逐项记录审批后的应用、重复导入、冲突隔离和批次回退。标准包不包含隔离写入口、旧库读取器或凭据转移工具。离线预演不能代替数据库应用与回退，见[同候选包的合成往返演练](legacy-migration.md#同候选包的合成往返演练)。

正式步骤需在另行授权后逐项执行：

1. 保留旧系统独立服务；新系统影子运行只用获准数据，不执行真实下游变更。按稳定来源键比对数量、内容、版本、保护状态与作用域，冲突全部落入人工处置账本。
2. 定义可核验的切换门槛：目录、试测、绑定、监测、财务和 Agent 的组合证据齐全；密钥恢复可用；每组数据对账为零未知差异；负向权限验证通过。缺任一项不签收 #21。
3. 提前约定停写窗口、负责人、可接受差异和回退时限。短暂停写后取最终一致性备份并核对增量差异；在独立恢复位置重验后才切换第一小组。
4. 分批分组切换，批次绑定旧/新稳定键、来源快照、规则版本、迁移计划和回退点；核对真实成功/失败回执及审计。不得按展示名称合并身份，不默认恢复人工停用或手工保护项。
5. 发现权限扩大、身份/金额/规则差异、未知失败、关键密钥缺失、登录或读取错误即停止后续批次。回退先停新系统写入，再按批准的批次账本将流量/写权退回旧系统；处理切换后新写入的受控补偿，不默认丢弃它们或让两个系统同时写。

这里只记录可审查的操作顺序，未执行影子运行、真实备份/恢复、停写、流量切换或生产部署。

## 同 SHA 候选包的无数据库预演自检

既有私有安装演练在 `negative` 后、`if: always()` 的 `cleanup` 前增加固定 `planner` 阶段，
使用原入口的 `GITHUB_ACTIONS=true` 与 `PACKAGE_PRIVATE_CI=1` 双开关。
阶段从既有演练状态读取候选解包位置 `new_root`，从既有 `CANDIDATE_SHA` 读取完整
40 位小写十六进制 SHA，调用 `packaging.ci_rehearsal.planner_self_check(root, candidate_sha)`。
调用有独立 55 秒外限（沿用 5 秒强制退出宽限）；旧恢复、业务检查和其他阶段的顺序与超时不变。
普通 push/PR 仍只做离线防护；没有新增输入、权限或真实演练入口。
root 必须是已解包候选；函数再次核验所有包成员和应用/配方 SHA 均等于 candidate_sha，
随后仅调用包内绝对路径 `bin/api-manger-migration-plan dry-run`，总预算 10 秒。
使用代码内固定合成白名单 DTO，核验确切站点投影、摘要及计划 ID、重复输出一致，
再检查 sanitized=false 严格拒绝（退出码 2、空 stdout、唯一 MIG_CONTRACT 换行）。
不接受安装配置参数，不继承 PATH/HOME、代理、数据库或凭据环境，不调用 db/sql。
返回值只含固定命令相对路径、阶段、状态、计数及拒绝证明，不保存原记录或完整计划。
成功通过既有 `emit` 写入 `planner` 项，仅包含固定的 command、stage、status、summary、
deterministic、rejection 字段；失败统一输出 `INSTALLATION_STAGE_FAILED:planner:PLANNER_STAGE_FAILED`，
包括读取状态、包身份和子进程异常，不转发原始错误。失败不写成功项，既有 always 清理仍执行，
不得替代、覆盖或跳过旧恢复结果。
未调用此函数不能声称候选包预演自检通过；本机 Rust 进程测试也不证明 Linux 归档可运行。
这仍是合成只读工具检查，不是旧系统迁移、真实业务验收或 #21 完成证明。

## 同包预演与隔离应用连接

`legacy-roundtrip` 在原 `negative` 后、原 `planner` 前新增；它内部先核验候选包并调用
包内真实规划器，再把同一固定 dossier 的计划身份传给预编译的候选隔离测试体。
原 `planner` 与原 `cleanup` 仍紧邻，所有原有步骤及脚本保持不变。新增专用清理在原清理后
以 `always()` 独立执行，即使原清理失败也处理本阶段资源。

该测试体只在本次拥有的 `migration_ledger_fixture` 使用现有隔离 HTTP 装配，顺序覆盖预演、
精确批准、逐步应用、重放、冲突、回退预演和应用。角色创建使用随机标记，清理核对数据库所有者
与角色标记，不复用共享库。正文仅返回定长摘要、阶段状态及固定计数，成功证据写入既有
`installation-evidence.json` 的 `legacy-roundtrip` 项；原 fresh/upgrade/recovery/planner 证据独立保留。

运行须同时满足原私库显式授权、完整 SHA 匹配、包完整性、源码与测试体身份和完整正文证据。
预编译不计入 55 秒执行预算，执行缺少环境必须失败，不能沿用旧测试的无环境早退作为通过。
本机未运行隔离 PostgreSQL 正文或 Linux 打包演练，实际成功仍待同 SHA 的获准私库工作流确认。
