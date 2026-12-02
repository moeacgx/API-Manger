# 管理员身份与实例权限接口

本片对应 M2 / #12 的管理员后端第一片。单套安装属于一个组织，可以登记多个下游实例。`crates/access` 提供应用接口与 PostgreSQL 适配器，`apps/api-server/src/auth.rs` 提供管理端 HTTP 契约；纯领域规则在 `domain.rs`，不依赖 Axum 或 SQLx。

**本片没有保护目录、入库、审批或下游业务路由。** 后续调用者必须装配权限判定与事务边界；角色信息不能由浏览器自行解释成业务授权。Vue 页面、Agent 身份签发、多组织、生产部署均未实现。服务端凭据片见下文。

## 首次安装

1. 配置专用 PostgreSQL 的 `DATABASE_URL`，不要把真实值写入仓库、命令回执或聊天。
2. 执行显式迁移：`cargo run --locked -p api-server -- --migrate`。
3. 在本机交互终端执行 `cargo run --locked -p api-server -- --init-admin`。
4. 交互输入登录名与两次密码。密码使用 `rpassword` 不回显读取；不接受参数、环境变量或管道输入密码。登录名限 1–64 字节的小写字母、数字、点、横线和下划线，密码限 12–1024 字节。
5. 配置精确的 `AUTH_ORIGIN` 后正常启动 API。默认 `https://localhost`，默认监听仍为回环，启动不会执行迁移或初始化。

初始化命令仅接受主机为回环 IP 或 `localhost`、且没有查询参数的数据库 URL；拒绝 SQLx 查询参数覆盖主机的绕行路径。命令不启动 HTTP，也没有对应 HTTP 初始化路由，没有默认账号。不要通过录屏或终端日志采集密码输入。

初始化事务获取 PostgreSQL 事务级 advisory lock `1481201`，检查永久 singleton 标记及已有用户，插入首个 `administrator` 和审计后一并提交。并发初始化只能成功一次；账号被删除也不能再次初始化。30 秒超时返回固定错误，超时后需核对数据库标记，不能推断事务一定未提交。只有本地安装命令调用 `Access::initialize`；它不是远程管理接口。

密码采用锁版本的 RustCrypto Argon2id 0.5.3：v19、19 MiB 内存、2 次迭代、1 个通道，随机 128 位盐，保存 PHC 编码。密码与 PHC 的应用包装类型不实现 `Debug` 或 `Serialize`，释放时清零。内存清零不能清除操作系统、HTTP 框架或驱动内部副本，因此任何请求正文、cookie 和 SQL 参数都禁止进入日志。

## HTTP 契约

| 请求 | 成功 | 失败 |
| --- | --- | --- |
| `POST /api/v1/auth/login`，JSON `login` / `password` | 200 `{"status":"authenticated"}`，仅通过 `Set-Cookie` 返回随机会话 | 错误密码、未知/停用账号统一 401 `unauthenticated`；429 `try_later`；503 `unavailable` |
| `GET /api/v1/auth/session` | 200 `{"id":1,"login":"admin","role":"administrator"}` | 无 cookie、重复/无效 cookie、过期/注销/撤销会话均 401 |
| `POST /api/v1/auth/logout` | 204，并清除 cookie；有效格式但已不存在的会话可以重复注销 | 缺少/无效 cookie 401；同源失败 403；数据库失败 503，不伪报成功 |

所有身份响应包含 `Cache-Control: no-store`。错误只返回固定 `status`，不回显输入、驱动错误或账号存在性。登录请求体最多 4096 字节，未知字段或 JSON 错误返回固定 400。接口不接收开发 Bearer，也没有静态管理令牌兜底。会话查询返回当前角色，不返回密码摘要、会话摘要或授权令牌。

正式 cookie：`__Host-api_manger_session=<64位十六进制>; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=43200`，不设置 Domain。令牌来自操作系统随机源的 256 位随机数，数据库只保存 SHA-256 摘要。每次登录签发新值，忽略原 cookie，身份完全由此次凭据决定；其他设备的有效会话不会因为一次登录被注销。

### 同源与本机 HTTP 例外

登录和退出必须携带一个与 `AUTH_ORIGIN` **完全相等**的 Origin（协议、主机、端口）。缺失、`null`、重复或其他 origin 均拒绝；若有 `Sec-Fetch-Site`，仅接受 `same-origin` 或 `none`。仅接收 JSON 登录，不启用跨域 CORS。严格 Origin 校验保护包括登录 CSRF 在内的状态变更，不能通过 cookie 属性替代该校验。

正常安装要求 HTTPS origin 和 Secure cookie，TLS 终止/代理部署是后续验收内容。本机 HTTP 调试必须同时设置：

```text
HTTP_ADDR=127.0.0.1:8080
AUTH_ORIGIN=http://127.0.0.1:8080
AUTH_INSECURE_LOOPBACK=1
```

该例外要求 origin 为回环 IP 或 localhost、监听为回环 IP，且两者端口一致；正式与开发 cookie 名不同。开发 cookie 为 `api_manger_local_session`，保留 HttpOnly/SameSite=Strict，仅移除 Secure。正式模式从不读取开发 cookie。移除 `AUTH_INSECURE_LOOPBACK` 后才能使用 HTTPS 配置。不要在外部代理上开启这个例外，也不要将本机服务通过公网隧道暴露。

## 会话、撤权与限流

- 空闲期限为 30 分钟，绝对期限为登录后 12 小时；二者使用数据库时间。成功会话查询/权限判定刷新空闲时间，但不能延长绝对期限。浏览器 cookie 尚在不表示服务端会话有效。
- 注销原子删除摘要并写审计；提交后下一次查询立即失效。数据库失败时事务不提交。
- 每次查询连接最新用户记录，要求 `enabled=true` 且会话版本等于 `session_version`。停用账号立即拒绝；撤销全部会话应增加该版本（包括密码重置、停用后重启等操作）。登录哈希验证后的签发事务再次检查版本、启用状态与密码摘要，防止并发撤权后签发旧凭据会话。
- 角色变更、实例停用、实例授权删除在提交后下一次权限判断生效，没有进程内权限缓存。已完成判定的在途业务操作无法被追溯撤回，后续敏感命令必须在自己的事务/并发控制边界复核权限。
- 账户、角色、授权与版本变更的管理命令/UI 不在本片。测试通过 CI 隔离数据库夹具模拟这些事实变化；不能把测试 SQL 作为对外管理接口。
- 所有副本共用 PostgreSQL 原子登录预算：单组织每固定 60 秒窗口最多 10 次尝试，正确与错误凭据均计数，耗尽统一返回 429，`Retry-After: 60`。不信任客户端 IP 或代理头，不按账号名称返回不同预算。每个应用实例最多同时执行两个密码哈希，过载立即拒绝，不累积无界 CPU 队列。
- 未知/停用账号也执行同成本 Argon2 工作。共享预算保护猜测和哈希资源，但攻击者可能暂时占满整个安装的登录预算；后续对外发布可增加受信入口流量治理，不能削弱当前校验。
- 过期/旧版本会话在该操作者下次登录时清理，未登录用户的历史摘要保留但无法使用；审计保留策略与定期维护属于部署运营工作。

## Rust 调用边界

入口组装 `Access::new(PostgresStore::new(pool))`；应用服务只调用 `Store` 端口。`current(token)` 返回当前操作者；`authorize(token, instance_id, permission)` 同时检查会话、最新角色、实例存在且启用、明确的实例授权。不接受外部传入 Actor 快照作为授权证据。

| 角色 | 允许的权限类别（还必须具有该实例的明确授权） |
| --- | --- |
| `administrator` | read、configure、approve_bind、agent_execute |
| `reader` | read |
| `configurator` | read、configure |
| `approver` | read、approve_bind |
| `agent` | agent_execute |

每一类别独立授权；写权限不自动授予读权限。首个管理员不自动获得全部下游实例访问权。未知实例、未授权实例默认拒绝，`display_name` 不参与身份判定；同名实例使用不同 bigint ID。`AgentExecute` 仅定义权限边界，不允许将浏览器会话原文传给 Agent；Agent 专用凭据签发另行实现。

后续业务装配必须先明确目标实例并调用 `authorize`，然后在业务命令层处理事务、并发撤权、版本、幂等和审计。当前查询接口不能单独证明未来业务写入与权限检查的事务原子性。本片不暴露实例登记/授权管理 HTTP；实例与授权表归 access 模块所有，后续应通过该模块新增应用命令维护，不能由其他模块直接写表。

## 数据、迁移与验证

追加迁移 `202612050001_admin_access.sql`，不改历史迁移。access 独占用户、永久初始化标记、实例身份、实例授权、会话摘要、登录预算与审计表。审计只含服务端时间、操作者 ID、固定事件、installation 作用域和 schema 版本；事件为 initialized、login_succeeded、login_failed、logout，不记录输入登录名、密码、cookie、摘要、IP 或请求正文。失败登录不写账号 ID，避免泄露存在性。预算拒绝不逐条写审计，避免攻击放大存储。

API/Worker 仍使用统一启动和原健康语义：live 表示进程可响应，ready 仅表示数据库 `SELECT 1` 成功，不声明 access 迁移完成。升级时先执行迁移再启用身份功能；缺表时身份接口返回固定 503。当前仅支持迁移 202612050001 的 schema，没有旧业务 schema 兼容或自动修复路径。

本机只编译和运行无数据库测试，绝不启动 Docker、WSL、浏览器或数据库。既有 Backend CI 在作业隔离 PostgreSQL 上显式迁移两次，再以 `postgres-integration` 执行真实适配器回归；缺少 DATABASE_URL 必须失败。编译与测试执行分开，执行上限 60 秒。

回归覆盖并发首次初始化、删除用户后不可重建、正确/错误/未知登录、cookie 属性与固定响应、退出、账号停用/版本撤销、哈希验证后撤权、空闲与绝对到期、角色降权、实例停用、同名实例越权、并发限流、同源反例、本机 HTTP 例外、脱敏存储/审计/错误及 CLI 禁止管道/参数密码。仅使用假凭据，不接真实下游。

共享合并位置是根 Cargo workspace/lock、`apps/api-server/src/lib.rs` 的 Router 合并和 `main.rs` 的参数分派及初始化入口。其他业务模块应通过各自路由工厂与应用接口收口。后续仍需业务命令授权装配、Vue 会话失效处理和真实路径验收；本片通过 CI 不代表完整 M2 验收完成。

## 服务端凭据引用与轮换（#12 后续片）

`crates/access::credentials` 是当前唯一凭据模块与专用调用入口；尚无 API、管理端、Worker、Agent 或实际上游/下游调用者。它只实现可由未来业务命令装配的服务端接口，不代表既有业务路由已经接权。凭据类型包括 `upstream_admin`、`model_test`、`downstream_admin`。每条记录按用途、access 实例 ID、可选内部上游目标 ID 唯一；下游凭据不绑定上游目标。上游目标由 access 模块分配内部 ID，名称和 URL 不保存于该凭据事实中，也不参与身份比较。

稳定 `Reference` 包含凭据 ID、用途、实例 ID、内部上游目标 ID（下游为无）和版本。创建使用版本 0 的空槽引用，成功返回版本 1；轮换必须提交此前读取到的完整引用和预期版本。新版本替换在单个短事务内完成，槽级事务锁保证并发创建/轮换只有一个版本胜出。错误用途、目标、实例、版本、未启用目标均拒绝。不存在面向匿名、Agent、HTTP 或日志的凭据正文读取 API。

凭据授权由独立 `access_credential_grants` 限定操作者、实例、目标和用途。当前仅管理员能登记内部上游目标和管理该授权；候选创建/轮换与正文读取要求有效服务端会话、configurator/administrator 角色、实例启用、access 权威 `configure` grant，以及用途/目标级凭据 grant。未来业务命令必须自行确定预期用途与作用域，调用 `read_for_command(reference, actual_scope, actual_purpose)`；不得采用客户端传入的作用域作为授权事实，不得把结果放入响应、Agent 上下文、日志或证据。当前 `Agent` 角色无法通过该接口读取正文。access 实例、角色、启用状态或 grant 的撤销在处理期间会被真实行锁协调，并在最终替换事务重新检查；禁止调用方传入伪造 Actor 或 `authorized=true`。

创建/轮换先用独立 `Validator` 端口验证候选。端口只返回固定 `Approved`、`Rejected`、`Unproven`；验证超时按固定超时处理。端口必须在调用者之外实现真实上游/下游验证，目前没有这种适配器，因而不代表能连接线上系统。候选正文和验证请求从不进入数据库事务。验证通过后，短事务重新校验会话、实际 access 用户/角色、实例启用、`configure` grant、用途/对象授权及预期凭据版本，再原子保存信封并写成功操作记录。权限撤回、验证拒绝、超时、不可证明或过期版本均不替换旧信封。失败记录含操作号、可得操作者、用途/作用域、预期版本与固定原因；验证中断在进程崩溃时保留 `validating` 行，作为需人工对账的未决状态，绝不推断成功。

PostgreSQL 仅存随机 96 位 nonce、ChaCha20-Poly1305 认证密文、密钥版本与必要的身份/版本/操作元数据。AEAD AAD 绑定格式版本、凭据 ID、用途、实例、目标、凭据版本和密钥版本，因此跨行交换或篡改都会在认证解密时失败。密钥由唯一入口 `CREDENTIAL_STORE_KEYS` 注入，格式为 `active_version;version:64位小写十六进制密钥[,version:...]`；允许最多 16 个正整数版本，活动版本必须存在。缺配置或格式错误不启动凭据功能，缺失历史密钥、认证失败均固定返回失败，绝不读取/写入明文。内存密钥和解密临时缓冲区清零；密钥轮换只切换新写密钥并保留旧版本解密，整库重加密与 KMS 不在本片实现。测试只构造进程内合成密钥和合成候选，不读本机密钥或真实凭据。

独占迁移 `202612050002_credential_store.sql` 追加凭据目标、用途授权、加密信封、操作记录和固定元数据约束；基础 access 用户、实例、会话及 `configure` grant 仍仅由 access 所有。凭据授权写入只经过 access 应用接口，不直接修改其他模块表。CI 使用隔离 PostgreSQL 执行迁移和集成回归；本机只编译及执行无数据库测试。
