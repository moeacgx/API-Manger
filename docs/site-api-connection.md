# 站点 API 连接

站点 API 连接按站点和账号分别保存。任一可见账号保存登录后，站点即为已收录。站点收录、账号只读同步、试测与下发分别核验许可。

## 安装许可

默认关闭。Linux 部署通过 `API_MANGER_SITE_CONNECTION_KEYS_FILE` 指定包外受保护密钥文件，格式与既有凭据密钥环一致：`active_version;version:64位小写十六进制密钥,...`。文件应由服务用户持有，不得向组或其他用户开放。缺失或不符合要求时，仍可查看已保存连接的脱敏信息，不允许测试或保存。

可信安装流程使用 `api_server::site_api_connection::{install_grant, revoke_grant}`；没有浏览器许可写入口。站点和账号创建后，将许可清单放在安装包外的受保护 JSON 文件，设置 `API_MANGER_SITE_CONNECTION_GRANTS_FILE`，再运行 `api-server --install-site-connections`。文件上限 64 KiB，每次登记 1–100 项；未知字段或任一无效许可会使整批回滚。按精确站点 ID、平台、HTTPS 基址、方式登记；许可依据为空或过期则不可用。有效期上限 31 天。撤销与重发生成新的代次，旧测试回执不能用于保存。撤销不清除旧连接。

- `sub2api` / `account`：获准 HTTPS 根地址上只发正常 `/api/v1/auth/login`，账号字段传上游邮箱。测试不会使用或保存登录返回的令牌；没有访问令牌或挑战处理方式。
- `new_api` / `authorized`：接入测试在获准 HTTPS 根地址上使用既有 New API 管理 PAT 合同 `GET /api/token/{proof_token_id}`，限定可信登记的远端用户 ID 和只读证明 ID。不接受模型调用 Key 代替管理 PAT。
- `new_api` 或 `openai_compatible` / `key`：仅模型调用能力。HTTPS 根地址固定验证 `/v1/models`；包含路径的完整基址只验证该前缀下的 `/models`。只为确认认证，不发模型调用。

## 测试与保存

连接测试不修改已保存配置。回执最长有效 120 秒，且不跨站点、会话、版本、许可代次或草稿复用。保存不请求上游，在同一事务中核对授权、替换密封凭据、增加连接版本并记录固定审计结果。不会把凭据、上游响应正文和内部错误返回给管理端。

迁移 `202612070232_site_api_connection.sql` 为旧站点级槽。增量迁移 `202612070233_personal_scope.sql`、`202612070235_apw_catalog.sql`、`202612070236_catalog_vendor_attribution.sql` 与 `202612070237_catalog_accounts.sql` 追加个人安装范围、来源归档、经证据确认的厂商归属、稳定账号/组链接和 account_id 作用域。迁移 `202612070244_account_sync.sql` 增加账号只读许可和同步快照。迁移合同校验每份 SQL 的版本与校验值。PostgreSQL 集成合同默认忽略，不连接未批准数据库。

站点账号连接调用必须显式带所选 account_id（GET 通过查询参数，POST/PUT 同时通过参数和正文绑定），服务端对二者做精确一致校验，并在连接/grant/audit 查询中以 `(site_id,account_id)` 限定。密文 AAD 包含 account 标记和账号 ID；旧 `account_id IS NULL` 连接保留站点级 AAD 并拒绝改写。只有管理员明确选择一个账号确认唯一归属时，才迁移该唯一旧槽的关联行；不复制、不按名称猜测、不回落到其它账号。APW 导入账号只提供历史来源归属，默认没有连接或许可。

## 账号只读同步

安装时在已有 `new_api` / `authorized` 许可记录中指定 `account_id`，按获准范围启用下列布尔字段。两项默认均为 `false`，旧许可仍只用于接入测试。

- `read_catalog` 允许读取 `/api/user/self/groups` 的账号分组和原始倍率，再用 `/api/user/models?group=…` 逐组读取模型成员。
- `read_tokens` 允许分页读取 `/api/token/` 的令牌元数据，并在需要时读取账号可用分组及自动组范围。仅保留编号、显示名称、状态和规范化的分组键，不读取或持久化令牌密钥。显式组、继承组和自动组均按上游账号范围映射。完整读取返回空数组时数量为 0，缺少证据时数量未知。

许可清单由可信安装进程读取，不是站点连接凭据。以下字段需替换为实际站点、账号、HTTPS 主机和 31 天内的到期时间；未启用的资源保持 `false`。

```json
[
  {
    "site_id": "<站点 ID>",
    "account_id": "<账号 ID>",
    "api_base_url": "https://api.your-domain.com",
    "platform": "new_api",
    "method": "authorized",
    "expected_user_id": 42,
    "proof_token_id": 17,
    "permission_reference": "<许可记录编号>",
    "expires_at": "<RFC 3339 到期时间>",
    "read_catalog": true,
    "read_tokens": true
  }
]
```

保存连接后，API 服务在后台按获准范围读取。已有账号追加许可后，可在「渠道管理 → 站点 → 账号与接入」主动刷新。读取失败时保留同一连接版本和许可代次的上次成功快照，页面显示失败原因与时间。连接替换、撤权或许可到期会使旧结果失效。

「分组」选择具体账号后显示最近的上游快照。展开组名并点击模型可查看该账号提供此模型的分组。折算倍率仅使用同一账号中已明确关联的组和模型、原始倍率匹配且仍有效的核验报价。「令牌」可单独展开 APW 导入历史。
