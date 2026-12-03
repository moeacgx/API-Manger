# 管理端（admin-web）

API-Manger 的 Vue 3 管理端。入口是正式管理员登录（HttpOnly cookie 会话）；登录后可切换“运行状态”“运营首页”“渠道与分组”“渠道入库”“模型测试”“财务核对”“流量历史”页面（默认落点仍是“运行状态”，“运营首页”是只读入口），管理员另有“设置”入口；登录前只有登录入口和运行状态页可见。

## 技术栈与固定版本

依赖版本全部精确固定，锁文件 `pnpm-lock.yaml` 已提交。

| 项目 | 版本 | 说明 |
| --- | --- | --- |
| Node.js | 24（`.nvmrc`），要求 ≥ 24.15.0 | Vitest 5 与 jsdom 31 的运行要求 |
| pnpm | 10.20.0（`packageManager`） | `.npmrc` 开启 `engine-strict` 与 `save-exact` |
| Vue / Vite | 3.5.46 / 8.4.1 | |
| Tailwind CSS | 4.3.5（`@tailwindcss/vite`） | 语义色变量在 `src/styles/main.css` |
| 组件 | shadcn-vue 约定 + Reka UI 2.12.0 | 组件源码在 `src/components/ui`，配置见 `components.json` |
| 图标 | `@lucide/vue` 1.86.0 | 唯一的图标库；`lucide-vue-next` 已被官方弃用，不使用 |
| TypeScript | 5.9.3 | `vue-tsc` 3.3.14 尚未在 TypeScript 7 上验证，因此固定在 5.9 |
| 测试 | Vitest 5.1.2 + jsdom 31 + Vue Test Utils | |

## 本地命令

以下命令都在 `apps/admin-web` 目录下执行。

```sh
pnpm install --frozen-lockfile   # 按锁文件安装，锁文件与 package.json 不一致会直接失败
pnpm dev                         # 开发服务器 http://127.0.0.1:5173，/api 代理到后端
pnpm test                        # Vitest 一次性运行；当前 CI 按下面三片执行，每片限制 60 秒
pnpm typecheck                   # vue-tsc 类型检查
pnpm build                       # 类型检查 + 生产构建，产物在 dist/
pnpm preview                     # 预览构建产物 http://127.0.0.1:4173，同样带 /api 代理
```

## 登录与会话

按源码基线 `41f5a284a67fda89926a0c8024eccaa0130ce9a4` 核对，[认证入口](../api-server/src/auth.rs) 和 [完整 API 组合](../api-server/src/lib.rs) 已挂载正式 Cookie 路由及业务门禁，不再是等待后端接入的前端分片。身份、权限与安装设置分别见 [访问合同](../../docs/admin-access.md)、[安装设置](../../docs/installation-setup.md)；这些合同保留的早期分片说明须与当前组合代码及后续章节区分。管理端通过同源请求调用：

| 请求 | 管理端行为 |
| --- | --- |
| `GET /api/v1/auth/session` | 启动时与登录成功后各读一次；角色、账号只取这个响应。200 才算已登录，401 显示登录入口，503、网络失败、超时显示“无法确认登录状态”并提供重试 |
| `POST /api/v1/auth/login` | JSON `login` / `password`，由服务端 `Set-Cookie` 建会话。凭据错误（401）、限流（429，读取 `Retry-After`）、服务不可用（503）、网络/超时分别提示；成功后必须重读会话，读不到就提示“登录未生效” |
| `POST /api/v1/auth/logout` | 先结束本页会话代际并卸载受保护页面，再请求服务端；204（或 401：会话本已失效）才显示“已退出”。其他结果显示“服务端退出未确认”，可重试退出或重新检查登录状态 |

前端规则：

- 浏览器代码不读取、不存储 cookie 值；账号和密码只在登录框里存在，提交即清空密码框，不进入 URL、存储、日志、错误提示或长寿命状态。
- 目录与入库请求只带同源 cookie，不再有管理员访问令牌输入，也没有 `Authorization` 头或任何可在工作台打开的兼容入口。
- 受保护页面（目录、入库）只在服务端确认身份后挂载，并绑定会话代际：401 会取消同代际的所有在途请求、卸载页面并回到登录；重新登录或重新检查得到新代际，页面重新创建并重新取数据。迟到的旧响应与旧 401 按代际丢弃，不会写进新会话，也不会让新会话掉线（`src/api/session-guard.ts`、`src/api/http.ts`）。
- 403 保留会话并显示“没有执行这个操作的权限”，不提供无意义的重试。
- 页面上显示的角色只作展示，浏览器不会据此放行或隐藏实例操作；授权始终由后端判定。
- 登录后只回到已登记的内部页面（`src/lib/app-pages.ts` 的 `resolveLandingPage`）；不读取 URL、查询串或任何调用者给的跳转目标。

### 本机 Cookie 登录：API 同端口静态构建

先按 [根 README](../../README.md) 创建独立本机数据库，显式执行 `--migrate`，再在本机交互终端执行 `--init-admin`。没有默认账号；初始化只允许无查询串的回环数据库 URL，密码不能放在参数、环境变量或管道里。已初始化的库不可重复初始化，不用内部 `m2-seed` 替代安装步骤。

在本目录完成 `pnpm install --frozen-lockfile` 和 `pnpm build` 后，从仓库根目录运行 API。终端已设置专属开发 `DATABASE_URL`，再设置：

```powershell
$env:HTTP_ADDR = '127.0.0.1:8080'
$env:AUTH_ORIGIN = 'http://127.0.0.1:8080'
$env:AUTH_INSECURE_LOOPBACK = '1'
$env:ADMIN_WEB_ROOT = (Resolve-Path apps/admin-web/dist).Path
cargo run --locked -p api-server --bin api-server
```

另一个根目录终端用同一专属库启动 `cargo run --locked -p worker`。在浏览器打开 `http://127.0.0.1:8080/`，以刚创建的测试账号登录；确认会话后才能进入受保护页面。退出必须等服务端撤销结果，失败保留“服务端退出未确认”及重试入口。首次安装的实例授权、凭据验证器和业务证据不会由登录自动生成。

[静态资源入口](../api-server/src/static_assets.rs) 在显式设置 `ADMIN_WEB_ROOT` 时发布 `/`、`index.html`、`favicon.svg` 和允许的 assets，与 `/api` 共用监听端口；它不是另开的 Vite 服务，也不读取任意源码或作通用 SPA 回退。前端改动后需重新构建。

本机 HTTP 例外必须显式为 `1`，origin 与监听均为回环、端口一致，且浏览器协议/主机/端口与 `AUTH_ORIGIN` 完全相同。开发 cookie 为 `api_manger_local_session`，仍保留 HttpOnly/SameSite=Strict。正式安装移除此例外，由 HTTPS 反代统一转发页面及 `/api`，使用 Secure 的 `__Host-api_manger_session`，详见 [安装文档](../../docs/installation.md)。浏览器不读取或保存任何 cookie 值。

### Vite 代理与历史网页脚本的边界

`pnpm dev`（5173）和 `pnpm preview`（4173）用于界面开发、构建预览及公开健康探测。即使 `/api` 代理到 8080，浏览器 Origin 仍为 5173/4173；后端登录/退出要求精确 Origin，本机例外还要求 API 监听与 origin 端口一致。这种纯代理配置不能作为 Cookie 登录路径，不能靠改 Origin、关闭校验或恢复静态令牌解决。需要登录时用上面的同端口构建路径。

`e2e/m1-path.mjs` 与 [M1 工作流](../../.github/workflows/m1-path-ci.yml) 是历史 Bearer/假授权流程，仍有触发条件，但不能证明当前 Cookie 候选可用。[M2 工作流](../../.github/workflows/m2-path-ci.yml) 使用内部隔离种子、同端口构建及 `e2e/m2-path.mjs`，只在私有仓库、允许 ref 和固定 SHA 相等的显式手动运行中执行；不能把种子或旧 run 当成正式初始化、部署或本次验收。本次只核对源码和文档，没有启动浏览器、服务或触发任何工作流。

### 功能可见与后端可用

设置、目录、发现、入库审批与质量路由已经挂载；默认 Worker 的试测/绑定为模拟，质量提供方默认未配置。财务与流量历史分别受 `API_MANGER_FINANCE_READ_ENABLED=true`、`API_MANGER_TRAFFIC_HISTORY_ENABLED=true` 控制，默认关闭；还需要真实授权及受信目标/来源登记，开关本身不生成数据。知识/咨询路由需要服务端显式装配，默认不可用；凭据元数据可查询，但创建/轮换默认没有验证器。页面存在不能作为这些能力已经接通、取得真实许可或完成部署的证据，详见 [架构边界](../../docs/architecture/README.md)。

## 后端就绪接口契约

管理端只通过同源请求调用后端，没有写死任何后端地址。

`GET /api/v1/health/ready`

| 后端响应 | 管理端判定 | 界面 |
| --- | --- | --- |
| `200`，JSON `{"status":"ready"}` | 已连接 | 绿色“已连接”标记，提供“重新检查” |
| `503`，JSON `{"status":"not_ready"}` | 后端未就绪 | “不可用”，说明依赖暂不可用，提供“重试” |
| 5 秒内无响应 | 超时 | “不可用”，提供“重试” |
| 网络失败、连接被拒 | 无法连接 | “不可用”，提供“重试” |
| 200 或 503，但内容不是约定的 JSON，或状态码与 `status` 字段矛盾 | 响应不符合约定 | “不可用”，提供“重试” |
| 其他状态码 | 意外状态码 | “不可用”，显示状态码，提供“重试” |

约定细节：

- 状态同时用文字和图标表达，不只靠颜色。
- 界面不展示、也不记录后端返回的原文和异常详情；后端同样不应在响应里暴露驱动错误或凭据。
- 点击“重试”会中止仍在进行的上一次请求；只有最新一次检查的结果会写入界面，过期响应被丢弃；离开页面时在途请求会被中止。
- 请求不使用缓存（`cache: no-store`）。
- 重试按钮在 503、检查中和恢复 200 时保持同一元素；加载时 `aria-disabled` 阻止重复激活但保留焦点。合成组件测试覆盖 503→200 和 503→503 的焦点与再次操作，见 `ReadinessPanel.focus.test.ts`。同一候选的真实 Tab、Enter/Space、焦点可见性和登录/退出仍须另行验收，不把 jsdom 点击等同于真实键盘操作。

客户端见 `src/api/health.ts`，状态管理见 `src/composables/useReadiness.ts`。

## 开发代理

- 默认把 `/api` 代理到 `http://127.0.0.1:8080`。
- 需要改后端地址时，在本目录创建 `.env.local`（已被忽略，不会提交），参考 `.env.example`：

  ```sh
  ADMIN_API_PROXY_TARGET=http://127.0.0.1:8080
  ```

- 变量名不带 `VITE_` 前缀，因此不会被注入浏览器代码。
- 只接受 `http`/`https` 的“协议 + 主机 + 端口”，拒绝账号密码、路径、查询和片段；校验失败的报错不会回显原始输入，避免把密码写进日志。
- 代理只用于本地开发和预览；生产环境由部署网关把 `/api` 转发给后端。

## 持续集成

工作流为 [admin-ci.yml](../../.github/workflows/admin-ci.yml)。PR 按 `apps/admin-web/**` 或该工作流自身变更筛选；push 另有明确的 main/候选分支及后端质量、入库等路径清单，以工作流实际选择为准：

1. `pnpm install --frozen-lockfile`（冻结锁文件）
2. `pnpm exec vitest run --shard 1/3`、`--shard 2/3`、`--shard 3/3`，每片限时 1 分钟
3. `pnpm typecheck`
4. `pnpm build`（类型检查 + 构建）

Node 主版本取自 `.nvmrc`，pnpm 版本取自 `packageManager`；GitHub Actions 均固定到具体版本。

上述是静态核对的执行入口，不表示这些检查已经对当前候选执行或通过。后端 PostgreSQL 矩阵与安装恢复流程见根 README；最终真实启动验收必须绑定同一候选，不能沿用历史 M1 或其他提交的结果。

## 目录结构

```text
src/
  api/health.ts              就绪检查客户端（超时、取消、响应校验）
  api/auth.ts                会话查询、登录、退出客户端
  api/http.ts                同源传输层（无令牌、按会话代际取消与丢弃）
  api/session-guard.ts       会话代际与 401 通知
  composables/useReadiness.ts  检查状态与重试，丢弃过期响应
  composables/useSession.ts  会话状态机（检查中/未登录/已登录/退出未确认）
  components/auth/           登录页、会话状态页、登录前的运行状态页
  components/shell/          应用外壳与就绪面板
  components/ui/             Button、Badge、Alert（shadcn-vue 约定）
  lib/                       类名合并、状态文案
  styles/main.css            Tailwind 入口与语义色变量（含深色模式）
vite.proxy.ts                代理目标解析与校验
```

## 界面约定

- 提示和控件使用产品内组件，不使用浏览器原生 `alert`、`confirm`、`prompt`。
- 颜色只通过语义变量引用，不在组件里写十六进制；浅色和深色两套正文对比度均不低于 4.5:1。
- 键盘焦点始终可见；提供“跳到主要内容”；尊重系统的“减少动态效果”设置；窄屏下侧栏收为顶部条。
- 导航里只放已经可用的页面。新页面上线时再加入入口，不放点击后没有反应的链接。
- 登录页：独立大标题、一个主按钮、错误提示紧贴表单；账号与密码使用标准标签和自动填充属性，允许粘贴与密码管理器；凭据错误时焦点回到密码框，其他错误聚焦错误提示；一屏可见，390px 宽度不横向滚动。模型线路装饰图只在宽屏显示，流动动画遵循“减少动态效果”。
