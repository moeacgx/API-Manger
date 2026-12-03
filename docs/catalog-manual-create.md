# 手动新增分组与模型线路

管理员在已选定的站点下新增分组，或在已选定的分组下新增模型线路。对象默认未上架，名称可重复，稳定键只在同一父级内唯一。此入口不表示来源发现、官方授权或真实首发。

## 正式接口

- `POST /api/v1/catalog/sites/{id}/groups/manual`：`id` 是站点 ID。
- `POST /api/v1/catalog/groups/{id}/lines/manual`：`id` 是分组 ID。

两个入口均使用正式会话 Cookie、精确同源 `Origin` 和当前管理员角色。沿用 metadata 的门禁，包括拒绝重复来源头和不可信 `Sec-Fetch-Site`。测试 Bearer 不能授权。所有经过该门禁的响应带 `Cache-Control: no-store`，不会提前刷新会话活动。

请求必须是 `Content-Type: application/json`，总请求体不超过 **4096 字节**，只允许下面三个字段。额外字段、重复字段、缺失字段、null、错误 JSON 类型及超限请求均拒绝。请求不可携带 `listed`、描述、标签、授权或来源。

```json
{
  "expected_parent_version": 1,
  "stable_key": "vendor/model-v2",
  "display_name": "对话模型"
}
```

- `expected_parent_version`：当前父级资料版本，整数范围 `1..=9007199254740991`。从父级 metadata 响应读取；数据库锁后再比较，过期返回 409。成功不会增加父级版本，即使版本为安全整数上限也允许创建。
- `stable_key`：非空，最多 200 UTF-8 字节，无控制字符和首尾 Unicode 空白。内部空格、大小写、命名空间和 Unicode 字节均原样保留，不 trim、不转小写、不做 Unicode 归一化。`vendor/model-v2` 合法。它不是标签或分类键。
- `display_name`：沿用 `metadata_name`，先拒绝控制字符，再裁掉首尾空白；结果非空，最多 80 个 Unicode 字符且不超过 320 UTF-8 字节。名称不参与唯一性判断。

成功为 **201 Created**。下面是线路的响应形状，示例 ID 仅用于说明；实际 `id` 来自本次插入的数据库返回值。

```json
{
  "kind": "line",
  "id": "created-line-id",
  "parent_id": "selected-group-id",
  "parent_version": 1,
  "stable_key": "vendor/model-v2",
  "display_name": "对话模型",
  "version": 1,
  "listed": false
}
```

分组响应结构相同，`kind` 为 `group`，`parent_id` 为选定站点 ID。分组使用数据库已有的空描述默认值。响应不附加授权、报价、排名、标签或来源信息；只能返回本次成功事务实际创建的对象。

## 拒绝与重放

沿用现有 `HttpError` 的固定封套，不回显 SQL、稳定键、名称或会话内容：

```json
{
  "error": {
    "code": "conflict",
    "message": "目录记录存在冲突"
  }
}
```

| HTTP | code | 含义 |
| --- | --- | --- |
| 401 | `unauthenticated` | 缺少、无效、过期或已撤销的会话 |
| 403 | `forbidden` | 非管理员，或来源检查失败 |
| 404 | `not_found` | 当前父级不存在，路径父类型不匹配，或锁后已不在读到的父范围 |
| 409 | `conflict` | 同父稳定键已存在、父版本过期或当前父版本不安全；锁父范围期间祖先消失也可冲突 |
| 422 | `invalid_input` | 请求体、字段、稳定键、名称或请求父版本无效 |
| 500 | `unavailable` | 存储、锁超时、审计或提交不可用 |

POST 以外的方法不执行创建；精确路径先经过会话与来源门禁，通过后按现有路由器返回 405。未知路径仍为 404。上述六种业务错误使用统一 JSON 封套。

重复键返回 409，不返回旧对象，也不更新原名称或版本；不同父级可使用同键，同名不同键可并存。403、409 和结果未知时应保留表单，显式刷新父版本或由用户核对，不自动重发 POST，也不能从旧列表猜测某次未知请求已成功。

## 事务与资格

Catalog 专用入口重新锁定当前用户、会话并核验管理员。事务使用现有 2 秒锁超时、5 秒语句超时；目录按站点→分组→线路顺序加锁，父级锁后复核所属关系与版本。插入只用 `INSERT ... RETURNING`，不调用 `insert_group` / `insert_line` 夹具接口，不使用 upsert。

既有 `(site_id, upstream_key)`、`(group_id, model_key)` 唯一约束保证同父同键并发最多创建一条。对象的初始版本为 1、`listed=false`。插入、已有 publication trigger、`catalog_write` 审计以及成功会话活动在同一事务提交。审计记录操作者、真实对象 ID、版本与固定结果 `committed`，不包含用户输入的键、名称或 Cookie。失败、重放、过期、撤权、审计失败均不留业务变更。

分组插入自然产生 `tracking_started` 本地目录状态事件；这不是首发证明。没有自动授权、报价、试测、分类标签、排名、来源绑定、下游绑定或 publication proof。未上架与缺授权的既有资格判断继续生效，不增加迁移、表或历史 SQL 修改。

## 验证边界

纯测试：`catalog_manual_http` 覆盖精确路径、Cookie / Bearer 拒绝、同源和重复头；Catalog 的 `manual_create` 覆盖完整 DTO、字节边界、名称规则、安全整数与领域身份要求。metadata 模块内还验证测试 Bearer 开关不能绕过新路由。

真实 PostgreSQL 合成回归位于 `apps/api-server/tests/support/catalog_manual_create.rs`，由已有 `discovery_application` 目标包含。既有 `backend-ci.yml` 的 `api-core` matrix 已选择该目标及所需特性，无需修改工作流。覆盖读者/撤权、重复与跨父键、同名不同键、父版本、等待锁后的范围复核、并发唯一性、数据库返回值、未上架资格、审计归属、会话活动和 publication 回滚；全部当前 schema 业务表参加副作用比对。

本次本地交付仅编译并列出 PostgreSQL 测试名，**未执行数据库测试体**，没有启动 PostgreSQL、网络服务、浏览器、Docker 或 WSL。纯测试才实际运行，命令使用 `--locked --offline -j2`，执行上限为 55 秒。具体结果与日志放在交付仓库 `.tmp/`。
