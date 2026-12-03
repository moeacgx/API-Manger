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
pnpm test                        # 单元测试（一次性运行，整体应在 60 秒内完成）
pnpm typecheck                   # vue-tsc 类型检查
pnpm build                       # 类型检查 + 生产构建，产物在 dist/
pnpm preview                     # 预览构建产物 http://127.0.0.1:4173，同样带 /api 代理
```

## 登录与会话

契约基准是 #22 的 `apps/api-server/src/auth.rs` 与 `docs/admin-access.md`（`d624a2a`），管理端只通过同源请求调用：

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

### 切换到正式会话（给整合者）

- 候选分支（`feat/integration-m1-candidate`）当前的 api-server 没有 `/api/v1/auth/*` 路由，目录与入库仍按 M1 的 Bearer 令牌鉴权。本页面只实现 Vue 一侧：正式登录与授权必须在同一候选里接入 #22 的认证路由，并让目录与入库的受保护处理器改认会话 cookie 后，才能做真实联调。本片没有做这件事，也没有运行过真实后端。
- `e2e/m1-path.mjs` 仍然在页面上输入令牌（`loadToken`）并用 Bearer 调后端夹具接口，不适用于本页面：整合时需要改为在登录页以夹具账号登录（`#login-account`、`#login-secret`、“登录”按钮），后端夹具调用同步改用登录得到的 cookie；Bearer 路径只应保留在已隔离的自动化夹具里。
- 浏览器经 Vite 代理访问时 Origin 是 `http://127.0.0.1:4173`（预览）或 `5173`（开发）。后端要求登录与退出的 Origin 与 `AUTH_ORIGIN` 完全一致，而本机 HTTP 例外还要求 `AUTH_ORIGIN` 的端口等于 API 监听端口，因此 `vite preview` 加代理无法通过后端的登录检查（会得到 403，页面提示“登录请求被拒绝”）。真实联调需要由同一个入口同时提供页面与 `/api`（例如让网关/静态服务占用 `AUTH_ORIGIN` 的端口），或由整合者另行决定代理方案。
- 正式 cookie 是 `__Host-api_manger_session`（要求 HTTPS）；本机 HTTP 例外使用 `api_manger_local_session`。管理端不关心 cookie 名，两者都只靠浏览器自动携带。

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

工作流为仓库根目录的 `.github/workflows/admin-ci.yml`，仅在 `apps/admin-web/**` 或该工作流自身变更时运行：

1. `pnpm install --frozen-lockfile`（冻结锁文件）
2. `pnpm test`（该步骤限时 1 分钟）
3. `pnpm build`（类型检查 + 构建）

Node 主版本取自 `.nvmrc`，pnpm 版本取自 `packageManager`；GitHub Actions 均固定到具体版本。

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
