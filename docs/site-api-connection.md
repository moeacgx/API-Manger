# 站点 API 连接

站点 API 连接按目录站点精确 ID 单独保存。它不修改站点入口、身份、收录、来源许可或旧凭据。现有作业没有读取这份配置的授权入口；「已保存连接」不表示任何作业已经改址。

## 安装许可

默认关闭。Linux 部署通过 `API_MANGER_SITE_CONNECTION_KEYS_FILE` 指定包外受保护密钥文件，格式与既有凭据密钥环一致：`active_version;version:64位小写十六进制密钥,...`。文件应由服务用户持有，不得向组或其他用户开放。缺失或不符合要求时，仍可查看已保存连接的脱敏信息，不允许测试或保存。

可信安装进程使用 `api_server::site_api_connection::{install_grant, revoke_grant}`；没有浏览器许可写入口。按精确站点 ID、平台、HTTPS 基址、方式登记；许可依据为空或过期则不可用。有效期上限 31 天。撤销与重发生成新的代次，旧测试回执不能用于保存。撤销不清除旧连接。

- `sub2api` / `account`：获准 HTTPS 根地址上只发正常 `/api/v1/auth/login`，账号字段传上游邮箱。测试不会使用或保存登录返回的令牌；没有访问令牌或挑战处理方式。
- `new_api` / `authorized`：获准 HTTPS 根地址上只用既有 New API 管理 PAT 合同 `GET /api/token/{proof_token_id}`，限定可信登记的远端用户 ID 和只读证明 ID。不接受模型调用 Key 代替管理 PAT。
- `new_api` 或 `openai_compatible` / `key`：仅模型调用能力。HTTPS 根地址固定验证 `/v1/models`；包含路径的完整基址只验证该前缀下的 `/models`。只为确认认证，不发模型调用。

## 测试与保存

连接测试不修改已保存配置。回执最长有效 120 秒，且不跨站点、会话、版本、许可代次或草稿复用。保存不请求上游，在同一事务中核对授权、替换密封凭据、增加连接版本并记录固定审计结果。不会把凭据、上游响应正文和内部错误返回给管理端。

迁移 `202612070232_site_api_connection.sql` 为旧站点级槽。增量迁移 `202612070233_personal_scope.sql`、`202612070235_apw_catalog.sql`、`202612070236_catalog_vendor_attribution.sql` 与 `202612070237_catalog_accounts.sql` 追加个人安装范围、来源归档、经证据确认的厂商归属、稳定账号/组链接和 account_id 作用域。schema contract 固定 44 份迁移并校验每份 checksum；它从 232 之后继续追加，因此相同数字的旧迁移文件不得改写。PostgreSQL 集成合同默认忽略，不连接未批准数据库。

站点账号连接调用必须显式带所选 account_id（GET 通过查询参数，POST/PUT 同时通过参数和正文绑定），服务端对二者做精确一致校验，并在连接/grant/audit 查询中以 `(site_id,account_id)` 限定。密文 AAD 包含 account 标记和账号 ID；旧 `account_id IS NULL` 连接保留站点级 AAD 并拒绝改写。只有管理员明确选择一个账号确认唯一归属时，才迁移该唯一旧槽的关联行；不复制、不按名称猜测、不回落到其它账号。APW 导入账号只提供历史来源归属，默认没有连接或许可；自动 Worker 当前未消费此 UI 配置。
