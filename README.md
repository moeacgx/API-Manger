# API-Manger

渠道运营与模型质量管理系统。首发为**单组织独立安装、可连接多个 NewAPI 下游实例**；本阶段包含 API、Worker 与管理端应用，各自职责和启动步骤见下文。

## 从干净克隆启动

前置工具：Git、Rust **1.99.1**（见 `rust-toolchain.toml`，含 rustfmt/clippy）、已有的 PostgreSQL **18** 本机工具，以及管理端 README 指定版本的 Node.js 与 pnpm。不要使用生产或共享数据库；本仓库不要求全局安装 SQLx CLI，也不要求 Docker/WSL。`Cargo.lock` 和 `apps/admin-web/pnpm-lock.yaml` 分别锁定后端与管理端依赖。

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
Remove-Item Env:PGPASSWORD
$env:DATABASE_URL = 'postgres://api_manger_dev:local_dev_only@127.0.0.1:55432/api_manger_dev'
cargo run --locked -p api-server -- --migrate
```

仅首次初始化和创建数据库；已有 `.local/pgdata` 时只运行 `pg_ctl ... start`。`.local/` 被忽略，数据保留供日常开发。迁移失败必须先处理再启动；初始迁移只初始化 SQLx 迁移记录，无业务表。后续每次升级由一名负责人执行迁移，两个服务不自动迁移。

### API 与 Worker

在两个终端各自设置同一独立开发 `DATABASE_URL`，分别启动：

```powershell
$env:DATABASE_URL = 'postgres://api_manger_dev:local_dev_only@127.0.0.1:55432/api_manger_dev'
# 终端一：默认 127.0.0.1:8080，也可显式设置 HTTP_ADDR 为其他回环端口。
cargo run --locked -p api-server
```

```powershell
$env:DATABASE_URL = 'postgres://api_manger_dev:local_dev_only@127.0.0.1:55432/api_manger_dev'
# 终端二：独立角色，仅执行确定性模拟试测，达标待人工确认。
cargo run --locked -p worker
```

第三个终端启动管理端。Node.js 和 pnpm 版本以 `apps/admin-web/README.md` 为准；配置必须与 `apps/admin-web/pnpm-lock.yaml` 一致。

```powershell
Set-Location apps/admin-web
pnpm install --frozen-lockfile
pnpm dev
```

管理端开发代理目标为 `http://127.0.0.1:8080`。保持 API、Worker 与管理端三个进程运行；所有终端使用同一个独立开发数据库配置。

按 Ctrl+C 正常停止角色，再用 `pg_ctl -D .local/pgdata -m fast -w -t 10 stop` 停止专属数据库。Windows 也支持 Ctrl+Break；Linux 支持 SIGTERM/SIGINT。需要移除本地数据时，先确认数据库已停止并核对 `.local` 的绝对路径，再手动删除，不能删除共享数据库目录。

## 健康检查契约

| 路径 | HTTP | JSON | 含义 |
| --- | --- | --- | --- |
| `GET /api/v1/health/live` | 200 | `{"status":"live"}` | 进程存活，与数据库无关 |
| `GET /api/v1/health/ready` | 200 | `{"status":"ready"}` | PostgreSQL 可执行 `SELECT 1` |
| 同上，数据库故障/超时 | 503 | `{"status":"not_ready"}` | 依赖未就绪，响应不含驱动错误或 DSN |

Content-Type 为 `application/json`。数据库缺配置/配置无效会阻止进程启动；有效配置但数据库不可达时，API 仍启动，live 为 200、ready 为 503。就绪探测最多 2 秒，数据库恢复后再次访问可恢复 200；Worker 最迟下个 30 秒周期重新报告状态。就绪不检查未来业务表或迁移兼容性。

```powershell
curl.exe -i http://127.0.0.1:8080/api/v1/health/live
curl.exe -i http://127.0.0.1:8080/api/v1/health/ready
```

需要手动验收依赖中断时，仅停止上述专属开发数据库，确认 live 200/ready 503，再启动它确认 ready 200。日常代码检查不用启动数据库或浏览器。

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

默认测试覆盖配置、HTTP 精确响应、不可用数据库、握手超时及存活独立性，不依赖真实数据库。真实 PostgreSQL 测试用 `cargo test --workspace --all-features --locked`，必须显式设置独立测试库 `DATABASE_URL`，缺配置或数据库失败直接失败，不忽略、不静默跳过。先用相同参数加 `--no-run` 编译，再以同一 60 秒进程限制执行。

`backend-ci.yml` 在 PR 和相关分支推送时使用一次性 PostgreSQL 18，执行格式、clippy、锁定构建、迁移重复运行、全部测试及两个角色退出检查。CI 只读仓库权限，无部署。Linux 测试执行使用 55 秒超时加 5 秒强制退出宽限。

阅读 [业务规则索引](docs/README.md) 和 [架构与开发约定](docs/architecture/README.md) 后再增加业务模块。

M1 规则 CRUD、只读预览、规则和手动入队、模拟证据查询详见 [入库 API 契约](docs/intake-api.md)。本阶段不真实调用模型或 NewAPI-Mao。
