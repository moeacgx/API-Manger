# 授权知识条目列表

正式知识 Router 提供只读定位列表，帮助已有知识界面找到历史入口。此接口不自动安装知识登记或证据适配器，不新增授权、写入或来源披露能力。未装配时仍返回 `503 knowledge_not_configured`。

## 请求与分页

```http
GET /api/v1/ops/knowledge/enrolled/entries?limit=10
Origin: https://localhost
Cookie: __Host-api_manger_session=<浏览器现有同源会话>
```

示例中的 `enrolled` 和下列条目均为合成数据，不代表实际登记、账号或权限。浏览器使用现有同源 Cookie；不要将 Cookie、身份、实例或目标放进查询参数。GET 无请求体，沿用知识接口的 Origin、Sec-Fetch-Site 和认证头规则。

参数只有 `limit`、`after`，每个最多一次。`limit` 缺省为 10，只接受原始十进制字符串 `1` 至 `10`；拒绝 `01`、`+1`、`1.0`、百分号编码数字等。`after` 是不透明条目键，解码一次后必须符合知识 Id：1–96 字节 ASCII 字母、数字、下划线、短横线或冒号。参数名不接受编码别名；拒绝异常百分号编码、非法 UTF-8、加号、重复参数、空游标、未知参数及空参数片段。原始查询串上限 320 字节。

精确响应仅包含 `items` 和 `next`；每项只有 `entry` 和正整数 `head`：

```json
{"items":[{"entry":"A","head":2},{"entry":"B","head":1}],"next":"B"}
```

上例是请求 `limit=2` 且还有后续条目的响应。下一页沿用当前 selector，将服务返回的 `next` 编码一次：

```http
GET /api/v1/ops/knowledge/enrolled/entries?limit=2&after=B
```

```json
{"items":[{"entry":"Z","head":1}],"next":null}
```

合法空列表或最后一个条目之后的页：

```json
{"items":[],"next":null}
```

`next` 非空时必为本页实际返回的最后一个键，绝不是用于判断有无后续的隐藏行。不要自行按显示名称排序或构造游标；服务端按 `id COLLATE "C"` 稳定 keyset 分页。分页不是冻结快照：每页重新检查当前会话、登记、实例 Read 和精确四段知识 Read；版本头可能变化，撤权后不能继续翻页。仅可用已返回键调用既有历史接口，列表不提供修订详情、来源许可或操作资格。

## 状态与缓存

| 状态 | 错误代码 | 含义 |
| --- | --- | --- |
| 200 | 无 | 已授权的列表，包括合法空列表 |
| 401 | `unauthenticated` | Cookie 缺失、无效、会话到期或失效；拒绝 Authorization 头 |
| 403 | `forbidden` | Origin/Fetch 头不符合规则、Agent、登记或当前读取权限不足 |
| 405 | `method_not_allowed` | 列表不支持该方法 |
| 422 | `invalid_input` | 非法路径、查询、请求体或当前授权范围内不存在的正版本游标 |
| 503 | `knowledge_not_configured` | 组合根尚未显式装配知识服务 |
| 503 | `knowledge_unavailable` | 数据库不可用或有界事务失败 |

所有上述知识响应保持 `Cache-Control: no-store`、`Vary: Cookie, Origin, Sec-Fetch-Site`。错误不回显输入，固定封套如下：

```json
{"error":{"code":"invalid_input","message":"知识操作未完成，请核对会话、权限、登记或版本"}}
```

身份与 Origin 检查优先，未装配检查先于查询解析。游标不存在与游标位于其他范围，均在权限核验之后返回同一固定 422；当前权限失效则首先返回对应 401/403。前端不能依靠状态码探测其他范围的条目。

## 事务与迁移

读取顺序沿用知识服务：当前 Cookie 人类身份 → 受信登记及实例 Read → 登记返回的实例、渠道、分组、模型四段知识 Read → 游标存在性及列表共享锁 → 提交前时效复核。授权栅栏保持到事务结束。目标只能由登记生成，URL selector 和游标均不构成权限。

数据库沿用 3 秒锁超时、5 秒语句超时。列表 SQL 使用四段等值条件、`head > 0`、C 排序和 `LIMIT limit + 1`，不读取历史、证据、来源许可，不刷新会话活动，不写领域表、账本或审计。

新迁移 `202612070229_ops_knowledge_entry_scope_index.sql` 只增加部分索引：

```sql
CREATE INDEX ops_knowledge_entry_scope_index
    ON ops_knowledge_entries(instance_id, channel_id, group_id, model_id, id COLLATE "C")
    WHERE head > 0;
```

候选迁移共 38 份，最高版本 202612070229。原有 37 份迁移不改；迁移执行逻辑不变，固定清单和校验值合同包含新迁移。

## 验证入口与限制

离线测试位于 `knowledge_http` 单元测试、既有 `knowledge_boundary` 和 `migration-apply` 合同测试。已有 CI `knowledge-api` 目标选择 `knowledge_postgres`，其中：

- `enrolled_cookie_entry_index_scope_keyset_revocation_and_no_writes` 使用真实候选迁移及合成数据，覆盖精确范围、C 排序、逐页读取、无效游标等价拒绝、登记变化、撤权/到期、Agent 拒绝、读取无活动更新或领域写入，以及等待共享锁后提交前到期。
- `enrolled_cookie_knowledge_uses_candidate_transactions_and_durable_history` 的既有会话回归同步检查列表入口，覆盖无效、注销、版本失效等 Cookie 情况。
- 来源披露独立撤销后，列表仍只返回键和头，历史继续隐藏整段 `details`，不改变原有历史语义。

本次本机不启动数据库、服务、浏览器或容器；PostgreSQL 用例仅预编译和列名，尚未执行。实际命令与结果见交付仓 `.tmp/` 报告；编译通过不能替代数据库执行或真实业务验收。
