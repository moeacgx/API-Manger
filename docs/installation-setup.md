# 空库后的安装设置与只写凭据

本片基于正式 Cookie 草稿 #29 的 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c`，Refs #12。本机 `--init-admin` 仍是唯一首个管理员初始化入口；不增加初始化 HTTP、静态令牌、SQL 或种子 HTTP。正式生产用途默认关闭，下面的受信组装端口不表示厂商连接已经实现。

设置 schema 追加迁移为 `202612070112_installation_setup.sql`。`202612070001` 已由分类历史使用，因此不复用或改写该版本；后续 `202612070113_taxonomy_scoped_source_fingerprint.sql` 让分类资格校验只依赖与分析上下文一致的有界、分组相关来源证据。

## 从空库到业务授权

1. 部署者本机执行已有迁移和交互式 `--init-admin`；安装管理员通过同源登录取得 HttpOnly Cookie。
2. `GET /api/v1/access/setup` 取得人员、实例、目标、授权及版本快照。仅当前安装管理员可读；不会延长会话寿命。
3. `POST /api/v1/access/setup/commands` 登记实例、创建独立人类账号。实例名称只是显示文案，支持同名；`object_id` 和 `stable_key` 都由服务端分配。外部调用不能更换稳定键。
4. 单独提交 `instance_grant`，明确给人员授予指定实例的 read、configure 或 approve_bind。安装管理员也必须这样授权。角色和授权取交集：reader 不能配置，configurator 不能审批，approver 不能配置。
5. 根据用途登记目标并独立提交 `credential_grant`，随后由有 configure 基础授权、正确角色及用途授权的人员录入候选。

```mermaid
flowchart LR
    A[本机初始化安装管理员] --> B[同源 Cookie 登录]
    B --> C[登记实例：服务端 ID 与稳定键]
    B --> D[创建独立人类账号及角色]
    C --> E[显式实例授权]
    D --> E
    E --> F[独立对象及用途授权]
    F --> G{服务端是否登记受信验证器}
    G -->|没有| H[阻断录入与轮换]
    G -->|已实现且登记| I[事务外验证候选]
    I --> J[事务内复核会话、授权和版本后保存引用]
```

登记实例与取得业务权限是两个独立、分别审计的动作。

## 管理端 DTO

所有请求使用同源 Cookie；所有 POST 都要求精确 `Origin`，不信任 Authorization、角色请求头或客户端声明。所有成功和失败响应均为 `Cache-Control: no-store`。请求字段严格拒绝未知值，错误不回显 JSON、密码、候选或数据库异常。

安装设置命令的共用字段是 `command`、`expected_version`。创建实例/人员要求版本 0；更新要求当前版本。授权命令使用**被授权人员的 version**，不是会话版本或实例版本；该人员任一授权变化都会更新这个聚合版本。目标创建使用实例版本并更新实例版本，回执包含 `target_id`，新目标自己的版本为 1。

| command | 其他字段 | 版本所属对象 |
| --- | --- | --- |
| create_instance | display_name | 新实例，expected_version=0 |
| update_instance | instance_id, enabled | 实例 |
| create_user | login, password, role | 新人员，expected_version=0 |
| update_user | user_id, role, enabled | 人员 |
| reset_password | user_id, password | 人员 |
| instance_grant | user_id, instance_id, permission, granted | 人员 |
| create_target | instance_id | 实例 |
| update_target | target_id, enabled | 目标 |
| credential_grant | user_id, instance_id, target_id, purpose, granted | 人员 |

`role` 仅 administrator、reader、configurator、approver。`permission` 仅 read、configure、approve_bind；不暴露 Agent 写权限。`purpose` 仅 upstream_admin、model_test、downstream_admin。前两个用途必须指定该实例登记的 target_id；downstream_admin 必须为空。授权撤回即使对象已经禁用也允许执行。

成功回执示例（数字仅为合成示例）：

```json
{"status":"succeeded","operation_id":31,"object_kind":"instance","object_id":7,"version":1,"stable_key":"instance-7","target_id":null}
```

设置快照字段：`users[{id,login,role,enabled,version}]`、`instances[{id,stable_key,display_name,enabled,version}]`、`targets[{id,instance_id,enabled,version}]`、`grants[{user_id,instance_id,target_id,capability}]`。旧内部种子登记但未映射的实例 stable_key 为 null，不能按名称自动补映射。此接口只返回安装管理需要的安全字段，不含密码哈希、会话、连接地址或密钥。

固定错误码：400 invalid_request、401 unauthenticated、403 forbidden、409 stale_version / last_administrator、429 try_later、503 unavailable。409 后重新获取快照并由操作者确认要修改的对象；不要自动将旧命令改为新版本重试。角色修改、禁用、密码重置递增会话版本，使该人员已有浏览器会话失效；至少保留一位启用且具有登录密码的安装管理员。不能将 Agent 身份转换、重置密码或用人类管理端授予 Agent 执行权。

## 凭据只写端点

`GET /api/v1/access/credentials?instance_id=7&target_id=11&purpose=model_test` 只对已获该用途授权的配置人员返回元数据，downstream_admin 省略 target_id。响应为 `status: empty | present | revoked`、`reference: null | {id,purpose,scope:{instance_id,upstream_target_id},version}`、`write_status: validator_unconfigured | enabled`。不存在取回候选正文、密文、nonce、密钥版本的 HTTP 或 Agent 接口。

`POST /api/v1/access/credentials` 支持：

```json
{"command":"create","scope":{"instance_id":7,"upstream_target_id":11},"purpose":"model_test","expected_version":0,"candidate":"仅一次提交的合成输入"}
```

- rotate：提交 `reference`、与 reference.version 一致的 `expected_version`、一次性 `candidate`。
- revoke：提交 `reference` 和一致的 `expected_version`，没有 candidate；即使验证器未配置也能撤销已有引用。
- 成功只返回 `status: succeeded`、`operation_id`、新 `reference`。写入/轮换操作号属于 access_credential_operations；撤销操作号属于 access_setup_audit，不应跨表当成全局操作 ID。
- 失败只返回固定 `status` 与可空 `operation_id`。未配置验证器返回 503 unproven，元数据明确显示 validator_unconfigured。拒绝候选为 422 rejected；超时为 504 timed_out；版本冲突为 409 stale_version；权限/会话失败为 403/401。
- Vue 发出请求后必须立即清空候选与密码输入，不写 localStorage/sessionStorage、不保留重试副本、不放入诊断或遥测；失败时由人重新输入。后端 Secret 使用自动擦除容器，不实现 Debug/Serialize。此片只交付 DTO，实际输入控件清空由后续 Vue 接入验证。

撤销保留单调递增的版本墓碑，旧引用失效；不能用 create 覆盖撤销槽位。重新启用必须基于撤销版本执行验证后的 rotate。失败、超时、撤权期间验证失败均保留原凭据；旧版本仍可用于先前已授权的正确业务用途。三用途使用不同槽位、授权与 AAD，永不互借。

## 锁序、审计与连接接点

业务仍使用：用户共享锁 → 会话更新锁 → 实例 → 基础授权 → 目标/用途授权 → 凭据槽位锁及凭据行。安装管理使用专属事务锁串行化，再一次性按 ID 对操作者和受影响人员取更新锁，随后复核会话并操作实例/目标/授权；不从用户共享锁升级。锁等待后重检数据库时钟和会话版本，过期会话不能续命。

验证网络动作始终在事务外。提交时重新锁定当前会话、角色、实例启用、目标启用、基础及用途授权、凭据预期版本，并比对验证开始时的人员管理版本、实例版本和目标版本。撤权后再重授、目标停用后再启用也不能让在途旧候选复活。安装设置事务成功与 access_setup_audit 同时提交，记录操作者、对象、实例、目标、被授权人、固定操作/能力码、expected_version 和 committed_version；名称、密码与候选不入审计。凭据写入沿用已存在的脱敏操作审计。

`TrustedValidators::register(purpose, validator)` 和 `router_with_trusted_credentials` 是服务端进程组装端口。只有实际实现了 `Validator` 的受信连接模块才能显式登记对应用途；普通 router、运行二进制和 `CredentialCommands::closed` 不登记任何用途。本片没有厂商适配器、恒真生产验证器、从目录 URL 自动联网或客户端选择验证器入口。合成验证器仅在集成测试源文件中存在，按固定 scope、purpose 和候选检查。

- #15 上游管理授权接点：保存此处登记的 instance_id 与 target_id，外部站点 ID 只能作附加映射；不能按网站名称、URL 或报错内容绑定凭据。
- #17 ModelTest 接点：复用同一已登记 target_id，单独申请 model_test 引用与用途授权，不接受 upstream_admin 引用替代。
- #4 下游登记/审批接点：使用服务端 stable_key 映射的 instance_id 以及 downstream_admin 引用；实际审批和下游写入仍由相应模块完成，不由本片设置命令代行。

本片只建立稳定身份和受信调用契约。外部连接目标批准清单、真实厂商验证、审批提交与 Vue 的组合路径仍待对应模块装配和候选门禁；不能把合成测试通过视为真实授权或部署完成。

## 安装包与运行密钥契约

安装方可在包外、专用账号持有且权限受限的 JSON 中显式设布尔 `operations_consultation_enabled: true`，仅由 `install.py api` 向 API 子进程注入固定开关；省略或 `false` 保持关闭，数字、字符串、`null` 和未知字段被拒绝。该配置不传密钥、许可或任意 Provider，不是普通用户设置项；只装配同一正式池的 `TrustedConsultation::registered_quality`，知识写入、Agent 和动作接口仍未启用。它不表示已登记、已获准或已验收：真实实例 Read、知识 Read、精确目录试测登记/激活、质量披露与操作历史的独立授权仍分别核验，管理员会话不能造目标，正式目标仍须另经批准的登记流程提供；许可失败或撤销沿用现有合同。

安装包不携带任何密钥，示例继续省略 `upstream_pat_keys_file`，缺省关闭。安装方可在已有包外 JSON 中显式增加该字段，值只能是非空绝对路径（UTF-8 最多 4096 字节）；`null`、空串、非字符串、相对路径、父级跳转和控制字符均拒绝。沿用配置文件的专用账号所有权、受限权限与包外门禁。只由 `install.py api` 将路径白名单注入独立变量 `API_MANGER_UPSTREAM_PAT_KEYS_FILE`；其他角色和命令不注入，宿主同名变量、`CREDENTIAL_STORE_KEYS`、`CREDENTIAL_STORE_KEYS_FILE` 一概不继承。安装器只检查元数据和可读性，不读取文件正文、不记录路径、不把密钥传入 argv/env。

Linux 是当前安装包目标。密钥文件必须位于安装目录外，为服务账号所有、可读且无 group/other 权限的普通文件（例如 0600/0400），最大 4096 字节；从文件到根目录的整个父链不得有符号链接，目录只能属于 root 或服务账号，且不能允许组或其他身份写入。可被其他身份修改的目录（包括带 sticky 位的共享临时目录）不合格。部署者仍须确认 ACL、挂载及主机管理权限不会允许非受信身份替换文件；不得通过运行在 root 下绕过专用服务账号的安装要求。服务按可信根目录逐层持有目录句柄并无链接打开；验证真实打开文件的普通类型、所有者、权限、单链接数和大小后，将同一个句柄交给 KeyRing 读取，绝不检查路径后重开。无法检查、路径不存在、非普通文件或权限不符均拒绝。此入口在非 Linux 平台拒绝显式启用，不声称验证 Windows ACL。

API 仅在 serve 模式、绑定监听前读取此独立选项。Linux 上调用 `protected_file::open_external_file`，将同一个已验证的文件句柄交给 `KeyRing::from_opened_file`。文件内容仍为 `活动版本;版本:64位小写十六进制密钥,...`，最多 16 版、4096 字节，活动版本必须存在；末尾可有换行。未配置不加载密钥、使用原标准 router；有效配置调用原 `router_with_installed_upstream_pat`，两条路径均继续应用已有咨询开关、同源 Cookie 认证、财务配置、冷启动门禁与关闭逻辑。迁移和初始化不读取该选项。文件无效、内容错误或装配失败仅给固定 `UPSTREAM_PAT_INSTALLATION_INVALID`；安装器路径/元数据拒绝为 `CONFIG_UPSTREAM_PAT`，不输出输入或原始错误。此入口不调用 `KeyRing::from_env`，没有明文环境回退。

开启只接通 `upstream_admin` 的既有安装验证器，不登记安装许可、不授予人员权限、不生成目标，也不会在启动时发供应商请求。只有已有精确有效的权威安装登记及独立用途授权才可能核验；没有登记、许可过期/撤销、作用域不符均沿用原拒绝行为。`model_test` 与 `downstream_admin` 仍禁用，不能互换三个 Purpose 的凭据；浏览器、Agent 和已有授权边界不变。正式登记仍由下述独立受信流程完成，安装配置本身不是许可。

不得在 README、示例配置、诊断、命令行或浏览器设置中放真实路径或材料。服务持有内存密钥快照，变更须按部署流程重启并验证；不做热切换、云 KMS、批量重加密或旧 AAD 回退。数据库恢复须同时恢复原活动版本及所有仍被历史密文引用的密钥版本；历史版本只解密，不得因轮换删除。密钥由独立受控流程加密备份、最小权限保管和恢复，不纳入安装包、仓库或 CI artifact。本次仅接线及离线合成回归，没有保管、拷贝真实密钥或执行正式部署。

## 验证范围与运行

功能分支正常 Backend push CI 编译测试与执行分开，每次测试执行受既有 55 秒 timeout 限制。新增回归在 CI 的隔离 schema 中从空库初始化，全部实例、人员、授权、目标与凭据通过正式应用服务或同源 HTTP 设置；只有模拟 Agent 和时钟过期故障使用内部 SQL。覆盖同名异实例拒绝、角色交集、撤权与重新授权、最后管理员保护、候选拒绝保留旧版本、三用途隔离、凭据撤销、并发降权和在途撤权无写入、审计版本和候选不回显。已有 Cookie、AAD、并发读、开发隔离回归继续运行。

不启动本机数据库、Docker、WSL、浏览器或真实远端。本片不部署、不合并、不改 Issue 状态，不改共同 CI 门禁。由于建 PR 会自动触发旧 M1 Bearer 网页任务，先交付私有功能分支、确切 SHA 和 Backend CI，草稿待正式候选门禁准备好后创建。


## 上游原生 PAT 安装许可（显式受信装配，默认关闭）

先应用追加的 `202612070223_upstream_pat_installation.sql`，不得更改前 31 份迁移或
重置 `access_pat_install_generation`。安装持有者以既有内部 instance/target ID
调用 `PostgresPatAuthority::install(PatInstallInput)`；该 Rust 配置不是 HTTP DTO，
没有浏览器安装路由，不能由站点导入、用户提交 URL、品牌名称或第三方证明生成。

安全输入清单：

- 明确且有限的外部授权；`explicitly_permitted=true` 不由前端决定。
- 精确内部作用域与规范 `https://host/`，固定 `newapi-mao-16e54faa-pat-v1` 协议。
- 不含秘密的修订标识、预期远端用户 ID、已知非秘密 proof token metadata ID。
- 未来的 UNIX 截止秒，登记时最多 31 天；最多 64 个槽（含墓碑）。
- 不传 PAT、模型 token、任意 header、验证码、账号密码或原始授权证明。

通过 `router_with_installed_upstream_pat` 显式注入现有保护性 `KeyRing`，使用受限
文件及受信父链；主程序仅通过上述包外显式路径启用，默认仍关闭。多目标从同一数据库许可表按
内部 ID 读取，不能使用旧内存配置核验器替代严格安装入口。普通 `Approved` 没有
精确许可回执，严格路径拒绝写入；最终事务复查许可并锁至密文/版本/审计提交。

撤销调用 `PostgresPatAuthority::revoke(scope)`，等待它成功返回再关闭入口；重配或
重新发放许可均生成新代次。更换 origin、远端用户、proof token 或本地身份后须重新
登记，旧核验回执不能复用。回滚二进制前先撤销并停用严格组装，保留迁移、序列、墓碑
及既有加密凭据；不回滚序列、不还原旧许可行、不因相同站名自动重授。若需更小的
授权范围，撤销原许可并重新登记，不改写原回执。撤销不追溯已经发送的请求或已经
完成的提交；历史密文不会被撤销操作清除，后续用途仍须各自的正式授权流程。

本轮只合成验证并编译 PostgreSQL 测试，没有执行迁移、真实安装或生产请求；实际
数据库事务行为、受保护部署密钥与提供方许可仍需独立验收。
