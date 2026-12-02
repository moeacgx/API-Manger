# 管理端（admin-web）

API-Manger 的 Vue 3 管理端底座。目前只有一个“运行状态”页，用来确认后端是否就绪；业务功能、登录和业务数据都还没有接入。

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
  composables/useReadiness.ts  检查状态与重试，丢弃过期响应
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
