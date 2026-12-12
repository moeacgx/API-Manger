# 公开站点发现与授权导入

当前有 Rust 授权 JSON 导入和管理端固定路径刷新 API；没有 Vue 刷新界面、调度器或 PriceAI / Veridrop 生产自动同步。`crates/discovery` 的管理端导入仍接收结构化 JSON；新增 `fetch::Fetcher` 只接受可信代码预登记的来源 ID 与操作号，发出的私有 `Collected` 只能由已预留操作并经过 `Discovery` 权限复核的事务写入。报价比较与收录门禁继续使用[目录契约](operations-catalog.md)。公开证据不会创建正式报价、渠道分组、上架线路、令牌、试测任务或下游绑定。

```mermaid
flowchart LR
    A[管理员提交获准 JSON] --> B[运维配置来源和许可]
    B --> C[授权的管理员导入]
    B --> N[原站 HTTPS 固定定价路径]
    N --> C
    C --> D[同一事务写目录快照和操作回执]
    D --> E[按来源稳定 ID 优先定位]
    E --> F[明确官网匹配已有站点]
    E --> G[独立候选与复核证据]
    D --> H[失败回执保留上次成功]
```

## 许可与获取方式

所有来源默认不存在、默认不抓取。运维可通过 `API_MANGER_DISCOVERY_SOURCES_JSON` 配置最多 32 项，配置文本最多 32 KiB。格式错误、重复 ID 或不合法配置使整份来源配置关闭；请求体不能修改来源配置。

```json
[
  {
    "id": "approved_original",
    "kind": "original_new_api",
    "enabled": true,
    "permission": "approved_export",
    "permission_reference": "internal-grant-2026-001",
    "acquisition": "administrator_import"
  }
]
```

- `kind`：`price_ai`、`veridrop`、`original_new_api`、`administrator`，每个配置 ID 对应一份独立获准来源，不能复用 ID 表示另一家来源。
- `permission`：`approved_export`、`administrator_owned`、`missing`。管理员自有数据只能用于 `administrator` 类型；前两项仍须提供非空许可依据编号。这里保存许可登记摘要，不自动验证法律授权。
- `enabled` 默认 `false`。结构化 HTTP 导入只接受 `administrator_import`；固定服务器端刷新仅接受可信启动配置生成的 `server_fetch`，HTTP 请求不能提交该来源模式或触发任意地址。
- PriceAI 的 `DATA_LICENSE.md` 限制未经许可把生产渠道和报价作为商用数据源。已有公开入口 200 不是使用许可。本模块没有使用 PriceAI 源码、复制页面或抓取其运营数据；只有独立获准导出才能导入。
- 先前任务记录用户指定的 `https://veridrop.org/relays` 返回 403；本轮只读官方仓库文档，未访问运行站点。官方 README 路由清单列出 `.app/leaderboard`，故当前公开导航引用该路径；不使用第三方抓取、代理、验证码规避或私有接口。可导入独立获准 feed / 导出，不宣称生产已连通。

### 可核验上游资料与当前允许范围

以下仅只读 GitHub 官方仓库文档，不访问提供方网站，不请求其生产业务接口：

- PriceAI 仓库 `dimthink/PriceAI` 的 `DATA_LICENSE.md`（核对提交
  `6fd41703cede991046cc52ab285b3cc828f41dad`）说明源码许可证不许可生产
  数据、报价历史、渠道清单或图标批量复用，公开网站只允许正常终端用户访问。
  本项目没有生产数据 feed 的许可依据，故 `price_ai` 保持结构化授权导入，
  `network_collectable=false`。官网：`https://priceai.cc`。
- Veridrop 仓库 `canarybyte/veridrop` 的 README（核对提交
  `ef4c075d7174814a1c957bc2e1db33e1f8283a00`）描述公共检测榜单、检测结果及
  需要 `base_url + api_key + model` 的主动探测，但未公布本项目可采集的授权
  feed 合同。检测模型不等同在售声明，也不能据此请求检测目标端点，故
  `veridrop` 保持结构化获准资料导入，`network_collectable=false`。
  仓库 README 同时列出 `https://veridrop.org` 和 `https://veridrop.app`，且将
  `/leaderboard` 列为公开榜单路径；因此文档链接使用
  `https://veridrop.app/leaderboard`。用户指定的 `.org/relays` 路径并未出现在
  这版 README 的公开路由清单中，不能当作已核验 feed。两个主机列于项目 README
  不代表允许商业导出。本系统不抓取运行站点，也不请求主动检测功能。
- 原站 New API 固定路径仅在部署者依据书面许可、字段文档与定价读取授权，
  通过可信 Rust 配置创建 `OriginalSiteGrant` 后可用。许可依据标识写入
  `permission_reference`，字段文档引用另存为 `permission_evidence_reference`；
  本仓库不会因为发现 API 地址而登记授权。PriceAI、Veridrop
  自身从未预登记到这个通用原站端口。

来源能力清单可通过 `GET /api/v1/discovery/sources` 查看。其记录分开列出
公开来源能力和可采集状态；图标另需许可登记。完整 New API 字段合同仍以
本文件“字段映射”中已有的版本固定源码审阅为依据。以上许可只作运维声明，
不构成法律授权判断。

## 受控服务器采集端口

部署组合方仅在可信服务端代码创建 `OriginalSiteGrant`：配置须为已启用的
`original_new_api`，引用许可及文档依据；origin 必须精确 HTTPS origin，
非特殊公开域名。固定只请求 `/api/pricing`。图标 `/...` 路径必须在创建时
另行指定同源精确候选和图标许可依据；没有这两个登记值时不发图标请求。
端口不暴露接受 URL、路径、来源类型、JSON payload 或 HTTP 请求头的客户端
接口。

网络实现关闭代理并拒绝自动重定向，使用 identity 编码，只发 GET，忽略任何
凭据。先解析最多 16 个 DNS 地址；若有任意一个属于环回、私网、链路本地、
共享地址、文档地址、协议转换/特殊 IPv6 或其他非全球单播范围，则拒绝本次
请求。HTTPS socket 连接 pin 到这组地址，并再次核对实际连接 peer 与解析结果
及公网地址。不可用的 DNS、证书、TLS、状态码或错误正文只映射为枚举错误码，
绝不把 URL、header、响应正文或网络库错误写入来源记录、日志或回执。

每会话最长 15 秒、每请求 5 秒，两并发会话；每会话最多两次 GET（定价一次、
许可图标一次），无重试、分页、扫描或后台队列。New API JSON 最多 1 MiB，
图标传输最多 256 KiB、512×512 像素和 8 MiB 解码分配，并拒绝压缩传输。
定价必须返回 HTTP 200 与 JSON，且经过既有 `prepare` 结构校验；任何失败只
得到无正文的失败状态，写回时沿用现有 `Discovery::import` 原子回执/最近
成功语义。字段不全仍依照现有映射留未知，端点或报价本身不授权、收录、试测。

图标仅接受获准同源路径的 PNG / JPEG；完整解码后重编码为无元数据 PNG，再
进入有界摘要缓存。返回的 `discovery-icon:<sha256>` 是可信缓存引用，
而非远端 URL。失败时只提供首字 fallback，图标失败不会令已校验的定价证据
失败。组合方后续若服务图标，必须将缓存字节作为固定 `image/png` 静态内容，
不得转发上游 HTTP header 或加载第三方 HTML、SVG。

部署组合调用示例（库 API，不是新 HTTP 端点；正式入口由 API 自动执行这些
操作步骤）：

```rust
let grant = OriginalSiteGrant::new(config.clone(), stable_id, name,
    "https://origin.example.org", "https://docs.example.org/pricing")?;
let fetcher = Fetcher::new(vec![grant])?;
let version = fetcher.config_version("registered_source_id").unwrap();
let reservation = discovery.reserve_fetch(&config, "operation_one", &version).await?;
if reservation.should_execute()
    && discovery.start_fetch(&config, "operation_one", &version).await? {
    let collected = fetcher.collect("registered_source_id", "operation_one").await?;
    let receipt = collected.import(&discovery).await?;
}
```

上例为合同示意，并不含真实站点、真实许可或默认生产配置。

### 正式 API 合同

所有路由挂在正式 Cookie 会话保护和同源管理 API 下。写请求需管理员角色；
会话、角色与安装级授权在数据库业务事务重新检查，刷新请求还必须与已激活
的来源授权版本一致。服务器配置由 `API_MANGER_DISCOVERY_FETCH_GRANTS_JSON`
提供；缺省、格式错误、重复来源 ID 或超限会关闭该批配置。启动时只激活
可信服务端登记项，并撤销数据库中已不在当前配置的来源版本。不得由浏览器
提交 origin、路径、权限/版本声明、header 或完整发现 payload。

一个安装配置项的形状如下；URL 与许可依据只存在服务器配置中，生产默认没有此
环境变量，来源默认关闭。`permission_expires_at` 可省略；设置后过期即阻止提交。

```json
[
  {
    "source": {
      "id": "approved_origin",
      "kind": "original_new_api",
      "enabled": false,
      "permission": "approved_export",
      "permission_reference": "grant-record-2026-001",
      "permission_expires_at": null,
      "acquisition": "server_fetch"
    },
    "stable_id": "origin-entry-1",
    "name": "合成原站",
    "origin": "https://origin.example.org",
    "documentation_reference": "https://docs.example.org/pricing"
  }
]
```

```text
GET  /api/v1/discovery/sources
POST /api/v1/discovery/sources/{source_id}/imports
GET  /api/v1/discovery/sources/{source_id}/receipts
POST /api/v1/discovery/sources/{source_id}/refresh
GET  /api/v1/discovery/sources/{source_id}/operations/{operation_id}
GET  /api/v1/catalog/sites/{site_id}/sources?source_id=discovery%3A...&limit=10&cursor=...
GET  /api/v1/catalog/sites/{site_id}/icon
```

刷新请求只接受 `{"operation_id":"refresh_20261207_01"}`。首个 POST 在事务
中写入唯一预留回执并审计，随后用一个短事务把状态改为 `unknown`，事务提交
后才发 GET。相同来源与操作号永不再发网络；`reserved` 可安全继续，因为尚
未开始发送；`unknown` 表示可能已发送，保持未知且阻止同版本来源再刷新；只有
固定失败或结果成功才终结。操作频率每来源至少间隔 60 秒。状态为 `reserved`、
`unknown`、`succeeded`、`failed`、`disabled`、`missing_permission`、
`rate_limited` 或 `blocked_unknown`；失败只保存固定枚举，没有错误正文。

最终导入再次在同一目录事务锁定当前 Cookie 角色/会话、来源配置版本、来源
权限有效期和操作执行人。启动时的新来源配置版本会使旧在途请求在最终写入前
失败关闭。网络始终在预留事务之外。`Discovery::import` 的人工授权 JSON 路径
仍可用，但不能借它伪装成 `server_fetch`。

核对锁定的 reqwest `0.12.28` 源码可见默认策略会对协议 NACK 最多重试两次；
固定适配显式设置 `reqwest::retry::never()`，因此单次定价预算仍为一次 GET，
图标另占一次。应用层也不重试。其他约束沿用前节的 DNS/连接 peer 双重校验。

站点详情保留旧 `sources` 形状，每个稳定来源只返回最新摘要与该来源 `history_count`，
并增加 `source_history_count` 总数。独立历史接口每页默认 10、最大 10 条，
游标保存固定 `watermark-before_order`；只在站点与可选来源范围内查询，按全局
单调 `snapshot_order` 倒序，之后新增快照不进入已开始的页序列。历史项目保留
真实来源 ID、稳定 ID、记录地址、采集时间、复核状态及结构化证据。

安全 PNG 写入 `discovery_icon_cache`，以重编码 PNG 的 SHA-256 为键，并由
`catalog_site_icons` 绑定站点、来源与授权版本。数据库缓存最多 128 个对象，
每个最多 256 KiB；更新时移除没有站点引用的旧对象。`GET .../icon` 只返回
匹配当前仍启用来源授权版本的缓存字节，固定 `image/png` 和 `nosniff`；许可
撤回或无缓存时返回首字 fallback。服务重启后从 PostgreSQL 读回，不依赖进程
内存缓存。图标持久化单独失败不改变已完成的定价刷新。

## HTTP 契约

沿用现有管理员门禁；未配置或错误管理员身份返回 401。正式会话由 #12 后续装配，本片不引入新会话或登录逻辑。

- `POST /api/v1/discovery/sources/{id}/imports`：导入一次操作，最大请求体 1 MiB、100 个站点，每站最多 500 个模型、100 个分组；处理最多 20 秒，超时取消事务。此结构化入口本身没有网络请求或 URL 下载。
- `GET /api/v1/discovery/sources/{id}/receipts`：通过同一 SQL 语句、同一数据库快照返回 `latest` 与 `last_success`，尚无记录时为 `null`。新操作按持有导入锁时分配的服务端 `import_order` 排序；锁直到提交才释放，因此可见顺序对应串行化提交顺序。序号允许空洞，不用客户端观察时间、操作号字典序或墙上时钟判断先后。
- 来源 ID 必须预配置，否则 404。操作 ID 为小写字母开头、仅小写字母/数字/下划线、最多 64 字符；稳定 ID 最多 500 字节。同批稳定 ID 重复拒绝。
- 相同来源与操作号、相同结构化内容的重放返回原回执；观察时间和列表顺序不参与操作指纹。复用操作号提交不同内容返回 409。修改许可或启停后需新操作号；旧操作回执不可改写。
- 结构化有效请求返回 200 和来源级回执。`status` 为 `success`、`forbidden`、`rate_limited`、`missing_permission`、`disabled`、`invalid_data` 或 `failed`，HTTP 200 不代表导入成功。非 `success` 请求不得含 items。禁用或缺许可覆盖请求的成功状态，不写目录；字段校验失败产生 `invalid_data` 回执，整批不写目录。不可解析的 JSON / 类型错误为 400/422，不产生回执。
- 成功快照和回执同事务提交；数据库失败不会留下半批数据。失败回执不修改站点健康、授权、资料或上次成功快照。回执只保留来源配置摘要、时间、状态和快照 ID，不保存请求原文、响应原文或错误日志正文。

以下所有域名、站点和模型均为虚构测试数据：

```json
{
  "operation_id": "import_one",
  "captured_at": "2026-12-01T00:00:00Z",
  "status": "success",
  "items": [{
    "stable_id": "original_one",
    "detail_url": "https://fiction.example.test/api/pricing",
    "record": {
      "kind": "original_new_api",
      "name": "虚构原站",
      "website_url": "https://fiction.example.test",
      "api_url": "https://fiction.example.test/v1",
      "pricing_url": "https://fiction.example.test/api/pricing",
      "pricing": {
        "success": true,
        "data": [{
          "model_name": "fiction-model",
          "quota_type": 1,
          "model_price": 0.25,
          "enable_groups": ["default"]
        }],
        "group_ratio": {"default": 2},
        "group_names": {"default": "标准组原名"}
      }
    }
  }]
}
```

来源报告 403 的请求示例：`{"operation_id":"attempt_two","captured_at":"2026-12-01T01:00:00Z","status":"forbidden"}`。这是管理员记录的结果，不是后端真实发出请求的证明。

## 字段映射与出处

`detail_url` 是该条证据的详情地址；`website_url` 是官网身份；`api_url` 是调用端点；`pricing_url` 是定价资料地址，四者分别保存。来源时间来自 `captured_at`，表示管理员声明的观察时间；服务端回执另存插入时的 `recorded_at` 作审计时间，并以 `import_order` 排序。URL 只用于证据，拒绝非 HTTP(S)、用户信息凭据和超长地址；不会访问这些地址。

| 来源类型 | 输入字段 | 规范含义 |
| --- | --- | --- |
| `price_ai` | `name`, `website_url`, `api_url`, `pricing_url`, `facts` | 独立获准导出格式，非 PriceAI 官方接口契约 |
| `veridrop` | `label`, `homepage`, `endpoint`, `detected_models`, `facts` | 检测模型只进入 detected_models，不推断在售模型 |
| `original_new_api` | `name`, 三类地址, `pricing` | 本机已提交 NewAPI 响应契约的结构化投影 |
| `administrator` | `name`, 三类地址, `facts` | 管理员自有结构化资料 |

每类 record 可设置 `ambiguous: true`。`facts` 可选字段为：

- `category`：分类原名，仅证据，不覆盖已确认分类。
- `declared_models`：`name`、`price`、`model_ratio`、`completion_ratio`、`billing_unit`、`currency`、`groups`。金额与倍率用十进制字符串；缺值为 `null`，不填默认倍率或币种。
- `groups`：`key`、`name`、`multiplier`，分组标识、展示原名与倍率分开。
- `recharge`：`paid`、`paid_currency`、`credited`、`credited_currency`，不自动换算到有效倍率。

统一快照对官网/API/定价地址、分类、声明模型、检测模型、分组和充值口径分别包装为 `{state,value,source_url,captured_at}`；缺项 `state=not_published,value=null`，来源报告的值为 `reported`。容器中的每个模型/分组继承容器出处和时间，内部 `null` 字段同样表示未公开；同批数据必须来自同一详情页/导出条目，不支持伪装混合来源。快照还保存 `claimed_name`、`claimed_entry_url`，管理员可查看身份变更证据。

NewAPI 字段核对依据为本机仓库已提交源码 `16e54faa7cd9f00bbdba719dffd18f9e55a32d9a` 的 `controller/pricing.go` 和 `model/pricing.go`，只读取源码核对契约，没有请求运行站点：

- `success` 为 false 时记录无效数据回执；缺 `data`、分组倍率或名称时保留未知状态。
- `data[].model_name`、`enable_groups`、`model_ratio`、`completion_ratio`、`model_price`、`model_price_unit` 独立映射。
- `quota_type=0` 表示倍率型按量口径，默认单位标记 `token_ratio`；`quota_type=1` 使用 `model_price`，无显式单位时标记 `request`。显式 `model_price_unit` 原样保留。未知 quota_type 拒绝；缺值不推断计价类型。
- `group_ratio` 与 `group_names` 按分组 code 联结；仅有倍率不编造展示名，仅有名称不编造倍率。
- 源码响应还存在 vendors、图标、描述、动态表达式、缓存/图像/音频倍率、路由价格变体等字段，本期不采纳，不保存原文。复杂计价暂不能转换为完整报价，币种和充值口径未知；这些快照始终不是正式可比价。
- NewAPI 响应中的扩展字段在解析时丢弃；其他自定义导入对象拒绝未知字段。字段长度和数量有限制，不接受任意 payload 存储。

## 身份与去重

目录在原身份事务锁内先解析 `(source, stable_id)`。已有来源始终关联首次站点，入口变化或歧义重放只追加结构化复核证据，不创建无来源候选，不重挂来源，也不修改旧站的管理员资料、收录、授权或分类。

新来源只有明确、无冲突的规范官网入口才可合站。规范化沿用目录 URL 规则：主机大小写与默认端口统一、去除末尾斜杠，保留路径和子域；目前带查询参数或 fragment 的官网需管理员先提供无歧义规范入口，不能猜测删除业务参数。名称和共享 API 端点不作为自动合并依据。官网/API 不同 origin 自动进入复核，不推断跨域关系。缺官网的站点使用来源隔离的 `unconfirmed.invalid` 占位身份，仅用于候选展示，不能作为实际网址或授权依据。

同名异址独立保留并提示复核；相同明确官网的多来源可以附于同站。歧义候选不会登记为确认身份，也不能直接授权或通过入库门禁；须管理员调用已有身份复核入口确认。已收录站点只补来源，不重新出现在未收录列表。管理员别名仍由目录显式确认；本期不自动根据公开字段新增别名。

内容 SHA-256 版本不包含刷新时间、操作号或列表顺序。重复内容不新增快照；来源时间保留首次成功写入该版本的时间，新尝试时间看操作回执。目录入口也对相同结构化内容去重，不依赖调用方换版本号；身份冲突即使复用旧版本号仍可保存复核证据。

## 验证与剩余范围

回归先在隔离 CI PostgreSQL 证实旧实现同一来源四次重放留下四个站点（期望一个）：提交 `b61d6b8`，Actions run `46934426883`。本地只编译和运行不依赖数据库的确定性测试；集成验收交由既有 CI PostgreSQL，编译与执行分开，执行最多 60 秒。

本片提供后台刷新、目录来源摘要与游标历史、持久 PNG 缓存和正式会话 API；不提供 Vue 操作界面或人工账号授权流程。仍待提供者书面许可与上游字段验证、PriceAI / Veridrop 的明确商业导出许可和字段/feed 合同，以及经审核的真实部署配置。没有真实来源配置，本片未向任何真实站点发送请求。CI 沿用隔离 PostgreSQL；本地不启动数据库、浏览器、Docker、WSL 或服务。

## 来源写入边界与历史接口建议

### 专用刷新操作的一致读取

正式刷新 POST 的最终读取和专用操作 GET 共用 `Discovery::fetch_operation`。
它以一个 PostgreSQL `SELECT` 和同一 MVCC 快照读取外层状态、失败码、版本、
开始/结束时间及可选导入回执，通过完整 `(source_id, operation_id)` 做
`LEFT JOIN`。没有操作行仍返回 404，即使同键存在独立导入回执；没有回执则返回
`receipt: null`。查询不取行锁、不触发采集或写入，不改变角色、许可、事务、
审计及刷新状态机；`reserve_fetch` 原有悲观锁读取路径保持不变。

回执非空不代表成功。已提交的失败操作可以有失败证明，也可以没有回执，读取保留
真实存储状态和失败码。无法解码或回执内来源/操作号不匹配时返回固定
`unavailable`，不回显存储内容、解析诊断，也不修改原行。

有限合成合同随既有 `discovery_application` 测试目标自动选中：复用隔离库，
普通写事务在两项写入完成且尚未提交时读取旧状态与空回执，提交后读取新状态、
版本、结束时间及对应回执；另外检查异来源同操作号、带/不带回执的合法失败、
404、固定异常拒绝与读取前后数据不变。直接业务读取另使用只读数据库连接，
HTTP 鉴权保持原会话锁路径。该夹具不用采集器、不发外部请求、没有后台生产模拟。
它证明明确提交边界两侧的可见性，不声称稳定复现旧实现两次查询之间恰好提交的
竞态；消除该间隙的依据是正式路径只有一条含双键连接的查询。此轮 PostgreSQL
目标仅离线预编译和列名，正文执行零次，数据库行为仍待批准的隔离环境验收。

只读核对固定前端边界：`sources.ts` 的刷新与操作查询接收 `FetchOperation`，
`useSources.ts` 按外层 `state` 更新尝试状态，未知时只 GET 同一操作；本轮不改
前端解码或界面。实际 PriceAI / Veridrop 许可、来源数据和最终浏览器/PG 验收
仍须各自的正式证据，合成合同不能代替这些证据。

已移除无外部业务调用者的 `POST /api/v1/catalog/snapshots`，请求返回 404，不解析或写入快照。HTTP 客户端只能通过受配置、许可与回执约束的导入入口写受管来源，不能自定 `Snapshot.source` 抢占 `discovery:<配置 ID>`。内部目录入口和隔离测试夹具保留。

目录详情每个来源只返回最新摘要、来源历史数和有限总计；来源详情走独立、带最大页大小的历史查询接口，使用固定写入序号水位和来源筛选游标。历史页面并发新增时沿用初始水位，不重复返回已分析的旧记录，也不纳入已开始分页之后的新快照。

追加迁移 `202612060002_discovery_operation_order.sql` 为历史回执按已有 `recorded_at` 回填稳定序号，再为新插入使用数据库序列，并把审计时间默认值改为 `clock_timestamp()`。旧版没有记录真实提交顺序，迁移无法修复历史事务起点倒序或同时间戳的真实先后；历史回填仅是现有信息下的展示顺序，不宣称重建过去的提交顺序。新操作的提交顺序保证从该迁移起生效；原回执 JSON、观察时间与操作重放内容保持不变。

本轮有界修复的失败证据：测试提交 `2a30649` 在隔离 PostgreSQL run `46939300337` 同时复现两个问题：并发读取的 latest 为 operation_0、last_success 已为 operation_4；先启动后写入的 a_second 被旧实现排在 z_first 后。旧 HTTP 入口的本地回归也先失败，收起路由后通过；新的隔离 HTTP 回归同时验证导入前后伪造来源均无站点、来源和证据副作用，受许可导入仍原子保存身份与回执。

## 上游管理 PAT 的离线核验端口

`api-manger-discovery::upstream_admin::UpstreamAdminPatValidator` 是可选的受信
`access.credentials.Validator`。服务端只能通过 `TrustedValidators::register`
以 `Purpose::UpstreamAdmin` 注册，并通过已有的
`router_with_trusted_credentials` 组装凭据端口；普通 `router_with_auth` 与
默认 `main` 仍保持凭据验证关闭。部署配置缺失、未启用、许可未明确或目标
身份不合法时，构造器在本地失败，不发生 DNS 或 HTTP 请求。

验证配置必须由服务端安装登记提供：`Scope { instance_id, upstream_target_id }`、
预期 NewAPI 用户 ID、已知非秘密 proof token ID、精确 HTTPS origin、登记版本、
许可启用位及可选到期时间。配置不可由 HTTP DTO 反序列化。UI 只能提交要存储
的 PAT 候选给已有受信凭据流程，不能选择 origin、路径、许可、proof ID 或
validator；浏览器提交的许可声明不构成核验依据。版本/许可变化时须从可信安装
登记重新装配 validator；当前主程序未注入此可选凭据组合根，因此默认仍关闭，
由部署持有者完成可信配置注入后方可启用。该端口只核验管理 PAT，不代表创建、
轮换模型调用 token 的权限，也不改变来源 collected / authorized 状态。

仅接受指定 NewAPI-Mao 提交所用的原生用户 PAT 格式：`GenerateAccessToken` 调用
`GenerateRandomKey(29 + GetRandomInt(4))`，而该提交的 `GetRandomInt(4)` 范围为
0–3、随机字节长度由 `length * 3 / 4` 取整，最终为 21–24 字节的标准 padded
Base64。核验器要求标准 Base64 解码后为 21–24 字节且重新编码完全一致，前置拒绝
dashboard session token、带前缀凭据、点分段字符串及非规范 Base64；格式检查仅
筛除不属于这份固定 dialect 的候选，不构成身份或授权证明，后续仍须严格匹配
官方响应的 `id` 与 `user_id`。固定源码的 `classifyDashboardCredential` 先尝试
`ParseDashboardAccessToken` 并验证被识别的 session，再走 `model.ValidateAccessToken`
PAT 分支；本地格式门禁阻止将其他凭据送入该 PAT 核验流程。

离线核对的 NewAPI-Mao 固定提交为
`16e54faa7cd9f00bbdba719dffd18f9e55a32d9a`：用户 API 路由的 `GET /api/token/:id`
经 `UserAuth` 到 `controller.GetToken`，使用 `model.GetTokenByIds(id, userId)`，
SQL 条件为精确 `id = ? and user_id = ?`，然后返回掩码 token DTO。核验器只
反序列化 `success`、`data.id` 和 `data.user_id`，要求成功和两个正整数均与
安装配置精确匹配；其它 DTO 字段会被忽略，不保存。不得改用
`GET /api/user/self`（其链路包含 affiliate settle），也不调用令牌创建/刷新、
原始 key、模型或验证码接口。本核验只使用合成 HTTP 传输测试，没有访问真实
NewAPI 服务。

生产传输固定使用 HTTPS、固定 `/api/token/{proof_token_id}` 路径、禁止代理、
重定向和 reqwest 自动重试（锁定 reqwest 0.12.28；该版本协议 NACK 默认可能
重试，因此显式设置 `retry(never())`）；DNS 结果与实际连接 peer 都检查为同一组
全球单播地址。会话不超过 8 秒、请求不超过 5 秒、最多 16 个解析地址、响应最多
16 KiB，只接受 JSON。401/403 映射为固定 `Rejected`，其它 HTTP、网络、解析、
超限和重定向结果映射为固定 `Unproven`；响应正文、网络错误与候选凭据不进入
日志、回执或 DTO。现有 `Credentials` 先提交操作占位，再在事务外调用 validator，
最后按原授权版本围栏完成存储，未改变旧轮换保留与并发授权复核路径。

合成测试覆盖匹配、实例/目标/用途/账号/token 不匹配、HTTP 成功但业务失败、
未授权 HTTP、限流、服务端错误、重定向与大响应；验证器每次至多一次传输调用。
安装许可过期会在开始时、DNS 完成而发送 Bearer 前、HTTP 响应返回后及最终批准前
检查；当前时间到达截止秒（`now >= expiry`）即返回 `Unproven`。下述持久安装入口
还会独立复查数据库许可，并把同一回执带入凭据最终事务；普通内存配置核验器本身
不能提供该提交证明。

## 持久安装许可与凭据提交围栏

`PostgresPatAuthority` 是安装侧专用能力，没有对应 HTTP 路由或可反序列化的安装 DTO。
最多登记 64 个精确 `(instance_id, upstream_target_id)` 槽，含撤销墓碑；站名、展示名、
目录来源 URL、浏览器声明和第三方检测结果都不能建立许可。同名实例必须单独登记。
输入必须显式许可、指定固定协议 `newapi-mao-16e54faa-pat-v1`、配置修订、预期远端用户
ID、已知非秘密 token metadata ID 和最长 31 天的有限截止秒。origin 只接受规范小写
ASCII DNS（国际域名须由受信安装方转换为 punycode）的 `https://host/`，无端口、
凭据、路径、查询或 fragment；DNS/实际连接目的地仍复用公网检查。

新增迁移 `202612070223` 维护持久许可表和全局非循环代次序列。每次插入或更新，包括
撤销、原位重配和重发，都由数据库触发器分配新代次；删除再插入也不会复用旧代次。
回执绑定完整作用域、代次、截止时间、canonical origin、协议/修订、远端用户/token
ID，以及本地实例和目标版本。实例或目标禁用、改版或重建后必须重新明确登记。

`InstalledPatValidator` 每次按内部作用域读取数据库，不缓存许可；它在 DNS 前、DNS
返回而发送 Bearer 前、响应返回后和发布 `Approved` 前独立重读并精确比较回执。
仅验证成功才携带不可由 HTTP 反序列化的 `PatPermit`。网络与这些短读查询不处于
持有业务锁的事务。8 秒总核验边界仍覆盖许可读取与 GET；不重试或改换路径。

严格组装的 `Credentials` 不接受缺少回执的普通 `Approved`。`CredentialStore` 最终
事务沿用人类会话、角色、实例、目标、用途授权与凭据版本检查，然后以 `FOR SHARE`
锁定同一持久许可，检查精确代次/身份/截止秒，锁保持到信封、版本及固定审计结果提交。
另一连接池或进程的撤销/重配需要冲突行锁：若它先提交，旧回执被拒；若凭据事务先
获得锁，它先提交，撤销随后生效。撤销不追溯撤回已经发送的数据包，也不能把已经完成
的凭据提交改写成失败。许可到期在提交事务内校验，不能把数据库 commit 完成之后的
墙钟流逝理解为追溯撤销。拒绝轮换保留上次密文与引用，只记固定失败操作结果，不记录
候选、上游原文或解析器错误。

仅显式受信 `router_with_installed_upstream_pat(pool, auth, protected_key_ring)` 组装
启用该用途，沿用原凭据路由与 DTO；默认 router/main 不调用它。旧用途与测试验证器
继续采用原接口，但它们无法在此严格路径绕过回执检查。此许可只证明固定原生 PAT 可
读取指定 metadata，不能授权创建/轮换模型 token、ModelTest、下游写入或站点状态晋升。

本地运行纯合成无数据库回归；PostgreSQL 的独立池撤销、重发、删除再建、提交锁互斥、
旧密文保持和既有凭据路由用例仅编译/列举，尚须在批准的隔离数据库执行。未访问真实
提供方，未启用生产配置，也未修改 PriceAI/Veridrop 许可、目录收录或其它产品规则。
