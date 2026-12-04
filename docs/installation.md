# Linux 安装包：私有候选安装与证据范围

本片为 #21 的安装包草稿。唯一支持目标是 **Ubuntu 24.04 / Linux x86-64、PostgreSQL 18**；只有对应 SHA 的 `Private Linux install package` CI 全部通过，才可称该归档完成安装演练。它不是 GitHub Release，也不声明已有真实试测、绑定、监测、财务、Agent 或完整业务验收能力。最终签收必须使用最终同一候选包的组合证据。本次没有生产部署、读取旧生产库或实际迁移业务数据。

Windows 保留 README 的源码开发方式；Windows/macOS/其他 Linux 发行版、ARM 不在已验证安装平台内。安装前由运维另行审批准备 Linux 主机、专用非 root 运行账号、Python 3.12+、PostgreSQL 18 客户端与专用数据库服务。本入口不会安装系统依赖、创建主机用户、注册服务、卸载旧版或自动改已有数据库。

## 包身份与完整性

构建使用 `packaging/toolchain.json`：Rust/Cargo 1.99.1、Node 24.15.0、pnpm 10.20.0，Cargo `--locked` 和 pnpm `--frozen-lockfile`。两个运行角色显式编译，禁用默认特性，不编译 `m2-seed` / `isolated-fixture`。Vue 只交付入口、favicon 与允许的编译 assets。包中没有源码、迁移 SQL 原文、锁文件原文、`.env`、日志、浏览器 trace、数据库、备份、凭据、合成口令或 CI 演练程序。

文件名：`api-manger-<应用版本>-<40位应用SHA>-linux-x86_64.tar.gz`。`manifest.json` 包含应用版本、实际源码 checkout SHA、打包配方 checkout SHA、工具版本、平台、锁文件 SHA-256、迁移 SHA-256/SQLx SHA-384 和每个交付文件 SHA-256。`SHA256SUMS` 还涵盖清单自身；归档旁另有 `.tar.gz.sha256`。这些是**完整性散列，不是发布者签名**。必须从已核实的私有 CI run、head SHA 与 artifact 获取归档和散列；不能把攻击者一并提供的包和散列当作身份认证。

PR 工作流明确 checkout `pull_request.head.sha`，不用 GitHub 合成 merge 提交表示构建源码。历史对照包固定应用 SHA `d5d988acdbe61204d88a4709f2a8a85f7a5de63c`，配方 SHA 则为当前草稿头；这两个事实分开记录，绝不声称新安装脚本存在于旧应用提交。候选包两者相同。初始基线尚无已发布前一版本：此演练是 `0.1.0@旧SHA → 0.1.0@候选SHA` 的包身份升级，固定旧树有 11 个 SQL 迁移，本次接线基点 `be4a28e3743242f30ed61962201eb2542be673c2` 有 30 个，原 11 个 blob 未改、其余为追加；最终以确切候选清单复核，不冒称跨正式发布版的兼容承诺。

## 显式安装步骤

以下路径仅作布局示例；先由运维在受控流程准备所有目录和文件，切勿直接把示例当作修改主机的自动脚本。

1. 专用运行账号拥有独立持久目录（例如 `/var/lib/api-manger`，权限 `0700`）。数据库数据目录由 PostgreSQL 专用账号管理，不能放在应用包目录；每个版本的包放在独立目录，保留旧包。包文件宜由部署账号管理、运行账号只读。
2. PostgreSQL 18 仅监听本机回环，禁止公网数据库端口。通过受控 DBA 流程创建空专用数据库及独立登录角色；角色不能为 superuser、CREATEDB 或 CREATEROLE。数据库和表归专用角色所有；如分离迁移/服务角色，需由 DBA 赋予服务角色必要读写权限，且两个配置均须通过检查。不要借用已有业务数据库。准备 SCRAM 认证和受控密码，禁止 `trust`；CI 的 trust 只用于独占容器初始化，端口仅映射 runner 回环。
3. 从可信私有 CI 下载包与对应散列，在全新空目录解压前，执行 `sha256sum -c <归档名>.sha256`。检查 `tar -tzf <归档名>` 仅有单一根目录与允许文件，不含链接；以非 root 用户解压 `tar --no-same-owner -xzf <归档名> -C <新空目录>`。不要覆盖旧安装目录。
4. 在包外手工复制 `config.example.json` 为绝对路径配置文件，设置所属用户和 `0600`。通过受控编辑器填入 `DATABASE_URL`，不用命令行、shell 历史或日志传输秘密。安装器采用下述无歧义 URI 子集，`dedicated_database` 必须匹配。运行目录必须存在且为该用户的 `0700` 独立目录，配置与运行目录均不在包内。示例配置故意不能直接运行。
5. `HTTP_ADDR` 是回环监听，例如 `127.0.0.1:8080`。正式 `AUTH_ORIGIN` 必须是浏览器实际访问的精确 HTTPS origin，包括非默认端口，不带尾斜杠/路径；`isolated_loopback` 必须为 `false`。只有 CI 合成夹具才允许显式回环 HTTP，且 origin 端口与监听端口一致。不能为远程初始化或 CI 放宽正式程序终端限制。
6. 以运行账号从包目录执行下列命令。`verify` / `version` 不访问数据库；其他入口先验证所有交付文件、配置和 PostgreSQL 身份。`migrate` 是唯一显式 schema 变更入口，检查已有 SQLx 版本和校验、拒绝未知表/其他用户 schema/更高版本及校验分歧，然后执行二进制内嵌迁移与复核。服务入口要求所有迁移已经完成。

```sh
python3 -B install.py verify
python3 -B install.py version
python3 -B install.py migrate --config /etc/api-manger/installation.json
python3 -B install.py check --config /etc/api-manger/installation.json
python3 -B install.py init-admin --config /etc/api-manger/installation.json
```

`version` 是两个角色共用的版本命令，返回应用版本、应用 SHA、配方 SHA 和架构；不从运行目录名推测版本。`init-admin` 最终执行包内原有 `api-server --init-admin`，仍要求 stdin/stderr 为本机交互终端、回环数据库无 query；手工输入并确认密码，不接受参数、管道或远程数据库。重复初始化必须失败，不用删除初始化标记解决失败。CI 的合成 PTY 只测试这条原有路径，不交付模拟终端工具。

## 启动、TLS 与核验

先迁移、初始化并核对 schema，再在独立终端启动 API，然后 Worker：

```sh
python3 -B install.py api --config /etc/api-manger/installation.json
python3 -B install.py worker --config /etc/api-manger/installation.json
```

两者为前台进程；用 SIGTERM 正常关闭并等待退出。入口不会后台化或安装 systemd。服务管理器需单独审批，以同一专用运行账号、包的绝对路径启动；不要直接启动包内二进制跳过检查。`ADMIN_WEB_ROOT` 由入口固定到当前包的 `web`，同一 API 进程发布 `/`、`/assets/` 和 `/api/v1/`，不另开 Vite/开发代理。

包外、专用运行账号持有且权限受限的 JSON 可省略 `operations_consultation_enabled`，或设为布尔 `false`（示例值），均保持咨询读取关闭；只有布尔 `true` 才由 `install.py api` 向 API 子进程白名单注入 `API_MANGER_OPS_CONSULTATION_ENABLED=true`，不继承宿主同名变量。数字、字符串和 `null` 返回固定 `CONFIG_TYPES`，未知字段返回 `CONFIG_KEYS`；旧配置及包配方无需补此字段。Worker、check、migrate、init-admin 与 psql 均不接收此开关。独立二进制的 serve 入口只接受未设置、精确 `false` 或精确 `true`，其他值含无效系统字符串在监听前以固定 `OPS_CONSULTATION_CONFIG_INVALID` 拒绝，不回显输入；迁移和初始化不解释该开关。

开启仅在同一正式数据库池和既有同源 Cookie 路由上安装固定 `Registered + LocalResponder` 只读咨询层，并继续受全局冷启动门禁约束。它不表示已登记、已获准或已验收；真实实例 Read、知识 Read、精确目录试测登记/激活、质量披露和操作历史的独立授权仍分别从数据库核验，未登记、许可失败或撤销沿用现有合同，管理员会话不会生成目标。有权的正式目标须由另经批准的登记流程提供；此项不创建许可，不接受 URL、任意 Provider 或外部工具，也不启用知识写入、Agent 身份、动作预览/执行或其他来源。配置仅供安装方受控编辑，不向普通用户提供开关；本次接线不执行真实安装或启用现有环境。

## 财务与流量历史只读安装开关

仅候选 `format: 2` 包可在上述受保护包外 JSON 中分别添加可选布尔字段 `finance_read_enabled` 和 `traffic_history_enabled`。原示例文件不修改、不要求旧配置补字段；两者缺省或字面 `false` 均关闭，互不隐式开启。需要启用时由安装方受控编辑，例如以下仅为追加字段片段，仍须保留所有原必填配置：

```json
{
  "finance_read_enabled": true,
  "traffic_history_enabled": false
}
```

只有字面 JSON `true` 才由 `install.py api` 分别向 API 子进程注入固定字符串 `API_MANGER_FINANCE_READ_ENABLED=true` 或 `API_MANGER_TRAFFIC_HISTORY_ENABLED=true`。两者均支持独立关闭或开启的四种组合；数字、字符串、`null`、数组、对象以原固定 `CONFIG_TYPES` 拒绝，未知配置键仍为 `CONFIG_KEYS`。不继承宿主同名环境变量；Worker、迁移、初始化、检查、psql 版本探测及查询均不接收这两个变量。原知识/咨询、PAT 和 Worker ModelTest 文件配置仍按各自角色白名单独立生效。

固定旧应用 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c` 使用当前配方生成 `format: 1` 包。旧包在任一新字段显式为 `true` 时，以登记到安装器错误码白名单的 `CONFIG_READ_FEATURES_FORMAT` 拒绝：先完整校验包清单与散列，再读取并校验受保护配置，在任何数据库/schema 检查或二进制执行之前拒绝，不静默忽略开启意图。原配置缺省或显式 `false` 保持兼容；旧演练无需改动。`verify/version` 仍只验证和报告清单，不读取配置或执行数据库/服务，不能把它们成功当作启用配置验证完成。

这些开关仅打开现有正式读取面，不创建目标、许可或登记。API 继续核验正式同源 Cookie、实例 Read 和当前精确授权登记；未登记、过期或撤权沿用既有拒绝合同。开启财务不生成账单或 verifier，开启流量历史不启动采集，也不授予上游/下游权限或写入能力。不得直接运行二进制绕过安装包预检。本片只完成离线包配置/角色隔离回归，不读取或写入真实来源，不代表安装、正式财务/历史业务读取或 #21/#18/#19 已验收；最终仍需另行批准同一固定候选的私有真实验收。

## PostgreSQL 连接子集与固定诊断

安装器明确只支持 `postgres://` 或 `postgresql://` 的以下子集，原有 Rust 二进制接收同一未经改写的 URI。这是 Rust 支持范围的收紧，不是扩大初始化边界：

- TCP 主机仅接受字面 `127.0.0.1` 或 `[::1]`；不接受 `localhost`、其他名称、缩写/整数 IPv4、映射 IPv6、zone ID、多主机或 Unix socket，避免 DNS、解析器和容器边界产生不同目标。
- 端口省略时固定为 `5432`；显式端口只能是 `1–65535` 的十进制、无前导零，不接受空端口。
- 用户名为 `[A-Za-z_][A-Za-z0-9_.-]{0,62}`；密码为 1–1024 个 ASCII 字母、数字或 `._~-`，例如受控生成的随机十六进制值。专用库名为 `[a-z][a-z0-9_]{0,62}` 且与配置一致，不接受 `postgres/template0/template1`。
- 拒绝任何百分号编码（包括合法编码）、Unicode、空字段、空格/控制字符、query/fragment（即使为空）和额外路径。无转义子集中解码字段等于原始字段，libpq 与 SQLx 不会在百分号解码时产生差异。已有不符合这个安装合同的连接需先按受控流程准备兼容账号，不能静默截断、换库或自动修改口令。

预检将字段分别传为仅该 `psql` 子进程消费的 `PGHOST/PGHOSTADDR/PGPORT/PGUSER/PGPASSWORD/PGDATABASE`；`PGDATABASE` 只含库名。完整 URI 和认证值都不进入 argv；版本检查子进程不接收认证资料。不会修改父进程环境或保存临时凭据文件；应用角色仍按原合同在自身受限子进程环境接收 `DATABASE_URL`，不写全局/服务管理器环境。预检固定连接超时 3 秒、SQL 超时 5 秒、锁超时 2 秒，禁用用户启动文件（`-X`）及密码交互（`-w`），屏蔽继承的 libpq 覆盖配置与 passfile。口令不因认证失败而打印或提示输入。

安装器失败只写一个白名单固定码；CI 安装子命令包装层只接受整条 stderr 恰好为该码及单个换行、且 stdout 为空的非零退出。阶段/命令均从固定集合取得；任意前后缀、额外行、未知文本或输出混入统一变成 `INSTALL_UNKNOWN_ERROR`，超时为 `INSTALL_TIMEOUT`，信号退出为 `INSTALL_EXIT_SIGNAL`。负例必须失败且码与预期相同，不能“任何非零都算通过”。诊断不转发原始驱动输出、用户/路径或连接参数。

CI 的 psql 桥仅转交这些已认可环境字段及超时设置；固定夹具为容器内 `127.0.0.1:5432`、`package_owner` 和五个专用演练库（旧包、升级、恢复、负例、候选空库 `package_fresh`）。runner 发布端口与容器内目标对应同一 PostgreSQL 服务；桥拒绝不同主机/端口/角色/库名，不以容器默认管理员或 socket 代替应用角色。容器管理员仅供演练脚本建立/删除专用库与备份，安装器身份及最小权限检查仍原样执行。离线桥接测试证明实际传递字段和 argv 边界；它不声称已完成真实认证或整包恢复验收。

由可信反代终止 TLS，完整代理该同一 origin 的所有路径至回环 API；限制主机防火墙，阻止直连应用端口。反代覆盖而非信任客户端转发头，保留正确 Host；不改写 Origin，不移除 Secure/HttpOnly/SameSite=Strict Cookie，不缓存认证响应。正式 Cookie 为 `__Host-api_manger_session`，必须走 HTTPS；TLS 私钥与证书使用主机专用权限和轮换流程，不能复制进包或 CI。

`check` 只证明包、配置和 schema。HTTP 200 / 健康检查也不等于验收：必须在实际 HTTPS 入口成功登录，确认 Cookie 与同源拒绝行为，读取已知目录项，核对只读角色和跨实例拒绝，再确认服务正常停止。本片私有 CI 无浏览器地验证原始 HTTP 登录及目录/规则权限；公网 TLS、浏览器和完整业务流程留给最终同一候选的**单次**隔离验收，不能重跑旧网页脚本充数。

## 密钥和持久资产

包外 JSON 可选 `upstream_pat_keys_file`，省略保持关闭，示例不增加该字段。唯一显式选择是非空绝对路径（UTF-8 最多 4096 字节），`null`、空串、非字符串、相对路径、父级跳转及控制字符均拒绝。配置继续要求专用运行账号所有且无组/其他权限。目标必须在包外，是该账号可读的普通文件且无 group/other 权限（0600/0400）、不超过 4096 字节；文件及全部父目录不得是符号链接，父链仅允许 root 或服务账号所有且无组/其他写权限，共享临时目录即使有 sticky 位也拒绝。部署方还须保证 ACL、挂载与主机管理权限维持受信父链，防止检查后替换。无法验证即失败。

安装器不读密钥正文，不输出路径，只在 `install.py api` 的子进程环境白名单注入路径变量 `API_MANGER_UPSTREAM_PAT_KEYS_FILE`。宿主同名变量、`CREDENTIAL_STORE_KEYS`、`CREDENTIAL_STORE_KEYS_FILE` 不继承，其他命令和角色不注入；不存在明文环境回退。Linux API 在监听前沿受信父目录打开文件，检查实际句柄的所有者、权限、硬链接数与大小；`KeyRing::from_opened_file` 从同一已验句柄读取密钥，不再次按路径打开。文件格式、版本和大小边界见 `docs/installation-setup.md`（源码文档）。不配置保留标准 router；配置有效才接通原安装 PAT router，之后仍保留咨询开关、认证、财务、冷启动门禁和关闭行为。迁移、初始化不读取此变量。安装器拒绝为固定 `CONFIG_UPSTREAM_PAT`；服务路径/内容/装配失败为固定 `UPSTREAM_PAT_INSTALLATION_INVALID`，均不回显原始错误或输入。当前包目标为 Linux，非 Linux 显式启用被拒绝，Windows ACL 未经验证。

启用不产生权威安装登记、人员授权、目标或供应商请求。`upstream_admin` 仍须先有精确有效的独立权威安装许可及用途授权；缺失、过期、撤销或不匹配仍拒绝核验和写入。这项 PAT 配置只用于 `upstream_admin`，不会启用 `model_test` 或 `downstream_admin`。试测 Worker 如需使用 `model_test`，走独立的受保护安装与当前许可；三用途不能相互替代，浏览器和 Agent 的权限不扩大。真实登记、供方许可和正式部署验收仍须独立完成。

数据库备份不包含完整主机恢复条件。凭据仓密钥、所有仍被历史密文引用的密钥版本、TLS 私钥/证书、反代配置、服务管理配置和非数据库资产须按受控流程独立加密备份、访问审计与恢复。历史密钥版本只解密；不能仅恢复最新版本或因轮换删除旧版本。密钥文件及主机父链使用最小权限，不把路径或材料加入示例，不通过包内明文、CI artifact 或打印环境变量解决注入。当前变更不执行真实安装、不登记许可，也不保管或拷贝真实密钥。

恢复和升级见同包 `UPGRADE.md`；源码仓库对应 `docs/upgrade-recovery.md`。

## 合成目录恢复的证据边界

旧包基线使用两个独立 `.invalid` 站点、三个不同分组和三条模型线路，混合分组及线路上架状态；只对指定主站分组人工确认一个标签，对照分组必须无确认标签。站点及标签通过真实 Cookie 写入，分组和线路使用演练程序内固定合成 SQL，人工确认使用正式 classification 接口。演练用固定合成 SQL 保持旧包与候选的同一恢复口径，不打开测试专用路由。当前候选另有受管理员和父级版本约束的正式手动新增入口；本段恢复演练没有调用这些入口，不能证明手动新增已验收。手工创建站点的公共接口将其设为 collected，演练按此共同语义核对，不能照搬 DDL 默认值。

种子将创建返回的站点身份和固定写入规格保存在随作业清理的私有状态，摘要覆盖站点、分组、模型版本/上架状态、确认关联、分类/标签定义，以及既有用户、实例、授权、规则、作用域和审计。旧包、候选升级包、独立旧包恢复均须真实 Cookie 读取详情，逐项核对确切身份、关系、模型和人工确认标签；列表出现域名或总数相同不构成通过。该路径只验证合成数据库事实保留，不代表旧系统导入、真实供应商或受管绑定已经验证，也不替代最终同一 SHA 的组合验收。

## 候选包的只读预演工具

新候选使用 format 2：除 API/Worker 外，必须包含同一候选源码、同一 release/locked/
no-default-features 配方构建的 `bin/api-manger-migration-plan` 和 `MIGRATION-PLAN.md`，
两者均进入 manifest 和 SHA256SUMS。候选缺任一成员、校验不符或含额外非法成员均拒绝。
只有固定旧对照 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c` 使用原 format 1；
旧包禁止混入规划器和指南，仍按原 API/Worker 合同校验和恢复。
先执行包内 verify/version 并核对获准 SHA，再按 `MIGRATION-PLAN.md` 的 stdin 示例运行
`api-manger-migration-plan dry-run`。工具不读取数据库、不调用上下游、不应用变更。


## 知识只读安装边界

包外受保护 JSON 的 `operations_knowledge_mode` 缺省或精确字符串 `off` 保持知识关闭（示例为 `off`）；精确 `read_only` 仅开启现有授权条目列表和历史 GET。安装器对非字符串、空值、大小写或空白变体及所有其他值（包括 `human_commands`）返回固定 `CONFIG_OPS_KNOWLEDGE_MODE`，不降格继续运行。该字段不来自浏览器。只有 `install.py api` 显式注入 `API_MANGER_OPS_KNOWLEDGE_MODE=read_only`；所有角色均不继承宿主同名变量，worker、check、migrate、init-admin、psql 不接收该变量。

独立 `api-server` 仅在 serve 分支、监听前解释该变量，接受未设置、精确 `off`、精确 `read_only`；非法系统字符串及 `human_commands` 均以固定 `OPS_KNOWLEDGE_CONFIG_INVALID` 拒绝，不回显输入。迁移、初始化不解释它。标准安装组合根只调用同一数据库池的正式登记/来源端口并收紧为只读；不创建、授予或刷新登记、来源许可、Agent 能力、密钥或业务写权，也不访问外部服务。受信登记由独立安装流程发放。原受信隔离装配仍保留已有命令权限和行为。

只读模式保留既有 Cookie/Origin 拒绝顺序；追加及回退通过请求身份边界后固定返回原 `503 knowledge_not_configured`，在解析正文、调用命令端口和刷新会话前终止，有效、无效或超限正文都不改变该结果。读取继续核验当前实例 Read、知识 Read、精确当前登记/激活；历史详情还受独立披露许可约束，披露到期仅隐藏 `details`，撤权按既有合同拒绝。

完整管理页面路径须同时显式设置 `operations_consultation_enabled: true` 和 `operations_knowledge_mode: "read_only"`，并已有当前目标登记及各自权限。页面先经咨询只读目标列表 `/api/v1/ops/targets` 取得 selector，再访问既有知识条目列表和历史；前端不得猜测目标。知识开关本身不启用咨询，两者及上游 PAT 配置可独立组合。全局冷启动门禁、退出、迁移和初始化语义不变。

本片不允许启用人工命令，不表示真实安装、知识写入或完整 Issue 已完成。以后若另行批准人工命令，仍须逐项证明许可、版本冲突及回退仅追加审计和新修订。`knowledge-api` 现有矩阵内新增只读正式装配用例；本机只预编译、列名 PostgreSQL 测试，不执行数据库体，实际通过情况以本次交付证据为准。
