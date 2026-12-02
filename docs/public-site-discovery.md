# 公开站点发现与授权导入

当前实现是 Rust 授权 JSON 导入，不是 PriceAI / Veridrop 生产自动同步。`crates/discovery` 由 `apps/api-server` 的管理员导入入口调用，转换结构化字段后交给目录。报价比较与收录门禁继续使用[目录契约](operations-catalog.md)。公开证据不会创建正式报价、渠道分组、上架线路、令牌、试测任务或下游绑定。

```mermaid
flowchart LR
    A[管理员提交获准 JSON] --> B[运维配置来源和许可]
    B --> C[独立来源字段映射]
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
- `enabled` 默认 `false`。`acquisition` 当前只接受 `administrator_import`，没有 HTTP 抓取模式、定时任务或隐含默认生产地址。
- PriceAI 的 `DATA_LICENSE.md` 限制未经许可把生产渠道和报价作为商用数据源。已有公开入口 200 不是使用许可。本模块没有使用 PriceAI 源码、复制页面或抓取其运营数据；只有独立获准导出才能导入。
- Veridrop 的公开 `/relays` 本机先前返回 403；不使用第三方抓取、代理、验证码规避或私有接口。可导入独立获准 feed / 导出，不宣称生产已连通。

## HTTP 契约

沿用现有管理员门禁；未配置或错误管理员身份返回 401。正式会话由 #12 后续装配，本片不引入新会话或登录逻辑。

- `POST /api/v1/discovery/sources/{id}/imports`：导入一次操作，最大请求体 1 MiB、100 个站点，每站最多 500 个模型、100 个分组；处理最多 20 秒，超时取消事务。没有网络请求或 URL 下载。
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

后续具名余项：运维许可的原站公共 HTTP 读取、完整 SSRF/DNS/重定向与解压响应体边界、logo 下载与展示、正式会话与管理员授权、管理端、复杂 NewAPI 计价字段及人工跨域确认体验。HTTP 和 logo 本期没有实现，因而没有真实来源刷新、浏览器、Docker/WSL、本机数据库或密钥访问。`202612060001_discovery_operations.sql` 为追加专属回执迁移，已有迁移保持不变。

## 来源写入边界与历史接口建议

已移除无外部业务调用者的 `POST /api/v1/catalog/snapshots`，请求返回 404，不解析或写入快照。HTTP 客户端只能通过受配置、许可与回执约束的导入入口写受管来源，不能自定 `Snapshot.source` 抢占 `discovery:<配置 ID>`。内部目录入口和隔离测试夹具保留。

目录详情目前仍一次返回全部来源快照；本片没有改变该响应契约。正式来源页应使用独立、带最大页大小的历史查询接口，按不可变快照游标分页并支持来源筛选；目录详情只给最新摘要和历史总数。分页边界、并发新增时的游标语义和兼容迁移留给后续任务，不在本片增加实际 HTTP 获取、图标、凭据、正式会话或 Vue。

追加迁移 `202612060002_discovery_operation_order.sql` 为历史回执按已有 `recorded_at` 回填稳定序号，再为新插入使用数据库序列，并把审计时间默认值改为 `clock_timestamp()`。旧版没有记录真实提交顺序，迁移无法修复历史事务起点倒序或同时间戳的真实先后；历史回填仅是现有信息下的展示顺序，不宣称重建过去的提交顺序。新操作的提交顺序保证从该迁移起生效；原回执 JSON、观察时间与操作重放内容保持不变。

本轮有界修复的失败证据：测试提交 `2a30649` 在隔离 PostgreSQL run `46939300337` 同时复现两个问题：并发读取的 latest 为 operation_0、last_success 已为 operation_4；先启动后写入的 a_second 被旧实现排在 z_first 后。旧 HTTP 入口的本地回归也先失败，收起路由后通过；新的隔离 HTTP 回归同时验证导入前后伪造来源均无站点、来源和证据副作用，受许可导入仍原子保存身份与回执。
