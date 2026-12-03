# API-Manger

渠道运营与模型质量管理系统。首发为**单组织独立安装、可连接多个 NewAPI 下游实例**；本阶段包含 API、Worker 与管理端应用，各自职责和启动步骤见下文。

本文按源码基线 `41f5a284a67fda89926a0c8024eccaa0130ce9a4` 的入口核对。已存在 Cookie 身份、安装设置、目录、发现、模拟入库审批、质量排程及受限运营接口；默认挂载不代表已获外部许可或真实业务可用，具体开关和写入所有权见 [架构说明](docs/architecture/README.md)。本次文档核对不构成统一启动、安装恢复或正式验收。

## 从干净克隆启动

前置工具：Git（示例克隆另用已登录的 `gh`）、Rust **1.99.1**（见 [工具链](rust-toolchain.toml)，含 rustfmt/clippy）、已有的 PostgreSQL **18** 本机工具、Node.js **24 且 ≥24.15.0** 与 pnpm **10.20.0**（见 [管理端说明](apps/admin-web/README.md)）。Windows Rust 使用 MSVC 工具链，需要相应 C++ 构建工具。不要使用生产或共享数据库；不要求全局安装 SQLx CLI，也不要求 Docker/WSL。`Cargo.lock` 和 `apps/admin-web/pnpm-lock.yaml` 分别锁定两端依赖。

```powershell
gh repo clone moeacgx/API-Manger
Set-Location API-Manger
rustup show active-toolchain
cargo build --workspace --locked
```

### 独立本机开发数据库（Windows PowerShell）

需要 PostgreSQL 18 的 `initdb`、`pg_ctl`、`psql`、`createdb` 已在 PATH。未安装时先按本机批准的工具安装流程准备；不要把现有生产数据库改为开发用途。下面以独立数据目录和回环端口 55432 运行，不注册系统服务、不修改系统环境变量。密码仅是本地样例。

```powershell
New-Item -ItemType Directory -Force .local | Out-Null
Set-Content -Path .local/pg-password -Value 'local_dev_only' -NoNewline
initdb -D .local/pgdata -U api_manger_dev --auth=scram-sha-256 --pwfile=.local/pg-password
if ($LASTEXITCODE -ne 0) { throw '初始化失败，请先核对目录；不要覆盖已有数据库' }
Remove-Item -LiteralPath .local/pg-password
pg_ctl -D .local/pgdata -l .local/postgres.log -o '-h 127.0.0.1 -p 55432' -w -t 10 start
if ($LASTEXITCODE -ne 0) { throw '数据库启动失败，请核对专属日志及端口' }
$env:PGPASSWORD = 'local_dev_only'
createdb -h 127.0.0.1 -p 55432 -U api_manger_dev api_manger_dev
$createDatabaseExit = $LASTEXITCODE
Remove-Item Env:PGPASSWORD
if ($createDatabaseExit -ne 0) { throw '建库失败，请先核对原因，不继续迁移' }
$env:DATABASE_URL = 'postgres://api_manger_dev:local_dev_only@127.0.0.1:55432/api_manger_dev'
cargo run --locked -p api-server --bin api-server -- --migrate
if ($LASTEXITCODE -ne 0) { throw '迁移失败，停止后续启动' }
```

这里使用的密码仅为独立本地合成样例，不能复用于正式安装。所有 `$env:` 赋值只作用于当前终端；应用不自动加载 `.env`。`createdb` 失败时先核对原因，不能直接继续迁移；上述开发角色不是正式安装的最小权限模板。

仅首次初始化和创建数据库；已有 `.local/pgdata` 时只运行 `pg_ctl ... start`。`.local/` 被忽略，数据保留供日常开发。当前迁移已包含业务表；`--migrate` 运行内嵌 SQLx 迁移并回填目录报价排序键，整体 30 秒超时。超时先核对迁移状态，不推断全部回滚。API crate 的 `build.rs` 追踪迁移目录，新增 SQL 后须重新构建。每次升级由一名负责人显式迁移，两个服务不自动迁移；已有迁移不得改写。

### 首个管理员：本机终端初始化

迁移成功后，在同一仓库根目录、本机交互终端执行：

```powershell
$env:DATABASE_URL = 'postgres://api_manger_dev:local_dev_only@127.0.0.1:55432/api_manger_dev'
cargo run --locked -p api-server --bin api-server -- --init-admin
```

按提示输入本地测试登录名与两次独立测试密码（12–1024 字节，不回显）。没有默认账号；密码不能通过参数、环境变量、管道或脚本传入。该入口只接受本机回环数据库且 URL 不含查询串，已有安装禁止再次初始化；不要删除初始化标记。详见 [身份合同](docs/admin-access.md) 与 [安装设置](docs/installation-setup.md)。显式 `--bin api-server` 选择现有服务二进制，不启用内部 `m2-seed` 夹具。

### 同端口页面与 Cookie：本机开发登录路径

先在第三终端从仓库根目录构建管理端：

```powershell
Set-Location apps/admin-web
pnpm install --frozen-lockfile
pnpm build
```

终端一回到仓库根目录，使用与浏览器完全一致的本机 origin 启动 API：

```powershell
$env:DATABASE_URL = 'postgres://api_manger_dev:local_dev_only@127.0.0.1:55432/api_manger_dev'
$env:HTTP_ADDR = '127.0.0.1:8080'
$env:AUTH_ORIGIN = 'http://127.0.0.1:8080'
$env:AUTH_INSECURE_LOOPBACK = '1'
$env:ADMIN_WEB_ROOT = (Resolve-Path apps/admin-web/dist).Path
cargo run --locked -p api-server --bin api-server
```

页面和 `/api` 均由这一 API 进程提供，打开 `http://127.0.0.1:8080/`，不要换成 `localhost` 或 Vite 端口。`ADMIN_WEB_ROOT` 必须指向包含 `index.html` 的构建目录；未设置时不会提供页面。仅发布入口、favicon 和允许的 assets，不提供任意文件或通用 SPA 路径回退。修改前端后重新构建，必要时按运行流程重启 API。

终端二在仓库根目录启动独立 Worker，使用同一开发库：

```powershell
$env:DATABASE_URL = 'postgres://api_manger_dev:local_dev_only@127.0.0.1:55432/api_manger_dev'
cargo run --locked -p worker
```

Worker 同时运行模拟试测、模拟绑定和质量队列；正式质量验证器默认 `Unconfigured`，没有自动调用真实模型或下游的默认配置。不要用测试特性、假授权或旧静态令牌替代正式配置。

浏览器使用刚初始化的账号登录；前端在登录后读取 `/api/v1/auth/session` 确认身份，退出通过 `/api/v1/auth/logout` 撤销服务端会话。退出请求失败会显示“服务端退出未确认”，不能把页面清空当成注销成功。管理员登记实例后仍须分别授予实例权限；空库没有合成站点、质量证据或账单。人员、实例及分用途凭据边界见 [安装设置](docs/installation-setup.md)。

此 HTTP 例外仅供本机独立开发：必须显式为 `1`，origin 和监听均为回环且端口一致，使用 `api_manger_local_session`。正式模式移除此变量，使用精确 HTTPS `AUTH_ORIGIN` 和 Secure 的 `__Host-api_manger_session`。不得把本机例外用于公网隧道或外部反代。正式包安装、同源 HTTPS 反代及独立备份恢复按 [安装文档](docs/installation.md) 和 [升级恢复合同](docs/upgrade-recovery.md)，不能以本机步骤代替正式验收。

### Vite 开发代理：界面开发与健康探测

若只需前端热更新和公开健康探测，第三终端改用：

```powershell
Set-Location apps/admin-web
pnpm install --frozen-lockfile
pnpm dev
```

Vite 默认访问 `http://127.0.0.1:5173`（`pnpm preview` 为 4173），`/api` 代理到 `http://127.0.0.1:8080`；前端不接收 `DATABASE_URL`。代理目标可用服务端配置 `ADMIN_API_PROXY_TARGET` 调整，见 [管理端说明](apps/admin-web/README.md)。

Vite 页面 Origin 仍为 5173/4173，代理不会使它变成 API 的 8080。登录、退出和受保护请求必须满足真实同源合同；把 `AUTH_ORIGIN` 改成 5173 而监听仍为 8080 也不符合回环例外。纯 Vite 代理探测不能证明 Cookie 登录可用；登录联调采用上面的同端口静态构建路径。

### 停止与恢复

按 Ctrl+C 正常停止角色，再用 `pg_ctl -D .local/pgdata -m fast -w -t 10 stop` 停止专属数据库。Windows 也支持 Ctrl+Break；Linux 支持 SIGTERM/SIGINT。需要移除本地数据时，先确认数据库已停止并核对 `.local` 的绝对路径，再手动删除，不能删除共享数据库目录。

## 健康检查契约

| 路径 | HTTP | JSON | 含义 |
| --- | --- | --- | --- |
| `GET /api/v1/health/live` | 200 | `{"status":"live"}` | 进程存活，与数据库无关 |
| `GET /api/v1/health/ready` | 200 | `{"status":"ready"}` | PostgreSQL 可执行 `SELECT 1` |
| 同上，数据库故障/超时 | 503 | `{"status":"not_ready"}` | 依赖未就绪，响应不含驱动错误或 DSN |

Content-Type 为 `application/json`，就绪探测最多 2 秒。已运行的 HTTP 服务在数据库中断时仍应 live 200、ready 503，恢复数据库后重试可重新得到 ready 200；ready 不证明 schema、权限、会话或业务可用。

**冷启动与运行中断不同**：API 先绑定 HTTP 并安装启动门禁，再在后台激活发现授权；激活成功提交前，live 仍为 200，ready 和已挂载业务 API 返回固定 503，静态入口保持可访问。激活每次最多等待 5 秒，失败后串行等待 1 秒再试；修复数据库并显式完成迁移后，自动重试成功才开放业务路由。若数据库是在激活后短暂中断，ready 会返回 503，数据库恢复后探测可再次返回 200；进程本身退出时需先修复原因再重启。Worker 的三条业务循环使用各自退避和租约，不再是历史 M1 的 30 秒探测器。

```powershell
curl.exe -i http://127.0.0.1:8080/api/v1/health/live
curl.exe -i http://127.0.0.1:8080/api/v1/health/ready
```

需要手动验收依赖中断时，仅停止上述专属开发数据库，确认 live 200/ready 503，再启动它确认 ready 200。日常代码检查不用启动数据库或浏览器。

管理端运行状态页将固定 503、超时、网络失败及响应不符显示为不可用，并提供重试。重试按钮在检查中保持同一个可聚焦元素，用 `aria-disabled` 阻止重复触发；结果回到 200 或仍为 503 时焦点不丢失。组件合成测试不等于真实键盘验收：最终同一候选还需核对 Tab、Enter/Space、登录/退出、已知数据读取和正常停止，不能只看健康码或旧 CI 绿灯。

## 检查与测试

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked --no-run
cargo build --workspace --locked
# 先完成编译，再将实际测试执行限制为 60 秒。
$test = Start-Process cargo -ArgumentList @('test','--workspace','--locked') -WindowStyle Hidden -PassThru
if (-not $test.WaitForExit(60000)) {
    taskkill /PID $test.Id /T /F
    throw '测试超过 60 秒，已停止本次测试进程树'
}
if ($test.ExitCode -ne 0) { throw '测试失败' }
```

以上是默认工作区检查入口，先编译再把执行限制为 60 秒；本次文档任务没有执行这些命令。真实 PostgreSQL、权限和业务测试按当前工作流的精确矩阵参数运行，要求独立数据库及对应迁移/隔离标记；不要直接把 `--all-features` 当作普通本机启动配置或无数据库测试集。迁移控制组还要求专属库名和隔离标记，详见 [旧元数据迁移合同](docs/legacy-migration.md)。

管理端检查在 `apps/admin-web` 执行冻结安装、`pnpm typecheck`、`pnpm build`；测试按当前 CI 分成以下三条，每片限制 60 秒，不以单一整套命令替代当前门禁：

```sh
pnpm exec vitest run --shard 1/3
pnpm exec vitest run --shard 2/3
pnpm exec vitest run --shard 3/3
```

| 工作流 | 当前选择与证据范围 |
| --- | --- |
| [backend-ci.yml](.github/workflows/backend-ci.yml) | PR、main/Worktree/feat 推送及手动入口；独立静态作业和十组测试矩阵，PostgreSQL 18，精确参数先编译；执行 55 秒加 5 秒宽限，默认组检查迁移与两个角色退出，最终 backend 汇总必须全成功。 |
| [admin-ci.yml](.github/workflows/admin-ci.yml) | PR 按管理端/本工作流路径筛选，push 按文件中列出的候选分支和路径筛选；三个 Vitest 分片、类型检查、构建。 |
| [m1-path-ci.yml](.github/workflows/m1-path-ci.yml) | 历史 Bearer 与假授权网页流程，文件仍有自动触发条件；不适合作为当前 Cookie 候选的成功证明，也不能通过重新开放假接口使其通过。 |
| [m2-path-ci.yml](.github/workflows/m2-path-ci.yml) | 实际执行仅限私有仓库、列明 ref、显式手动输入与运行 SHA 相等的候选；内部种子和浏览器路径是隔离证据，不是安装初始化或外部许可。 |
| [install-package-ci.yml](.github/workflows/install-package-ci.yml) | PR/指定 push 的离线防护；完整安装、备份及恢复仅显式手动确认且候选 SHA 相符时运行。 |

这只是工作流静态选择说明，不报告本候选检查结果。本轮不触发任何工作流；历史 M1 或其他 head 的结果不覆盖当前候选。正式发布、外部接入和最终同一候选的真实验收仍须各自获准并验证。

阅读 [业务规则索引](docs/README.md) 和 [架构与开发约定](docs/architecture/README.md) 后再增加业务模块。

规则 CRUD、只读预览、规则和手动入队、模拟证据查询详见 [入库 API 契约](docs/intake-api.md)；正式质量任务及尚未安装的提供方能力见 [质量排程](docs/quality-scheduler.md)。存在受控外部适配端口不等于默认启用，也不证明已经完成真实调用或 NewAPI-Mao 验收。
