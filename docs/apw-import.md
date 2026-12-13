# ApiPanelWatch 个人目录导入

`apw-import` 由服务器安装管理员单独构建运行。通过标准输入读取来源工位只读导出的脱敏文件，数据库连接只指向目标安装。无 HTTP 写入口，不调用上游、旧迁移服务或 Worker。CLI 使用安装环境提供的 `DATABASE_URL`，运维方负责限制可执行文件、环境和输入文件的访问。批次记录个人归属，实际执行人由服务器操作日志核对。

## 输入 apw.catalog.v1

单个 UTF-8 JSON 对象，不带 BOM，最多 64 MiB。所有字段必须显式给出，含可空字段，禁止重复键及额外字段。顶层有 `schema`（固定 `apw.catalog.v1`）、`source_instance`（来源安装稳定键）、`source_revision`、`snapshot_id`、`exported_at`（UTC RFC3339）、`counts` 和下表十个数组。`counts` 是以十个数组名为键、实际行数为整数值的对象，空数组也填 0。每个数组至多 100000 项，渠道 1–2000 条。主键、引用和来源标识均为字符串，主键和来源标识限 1–128 个 ASCII 字母、数字或 `_-.:`，文本最多 2048 UTF-8 字节且不含控制字符。`?` 表示值可为 null，`[]` 表示字符串数组。启停、可用和是否已折算为布尔值。金额、倍率和余额比例使用十进制字符串，保留 `"0"` 与 null 的区别。

| 数组 | 每项字段 |
| --- | --- |
| channels | id, parent_channel_id?, name, platform, enabled, base_url?, balance_scale? |
| group_rates | id, channel_id, upstream_id?, code?, name, rate?, available |
| token_entries | id, channel_id, enabled, group_id?, group_name?, main_model?, selected_models[], manual_rate_multiplier? |
| model_prices | id?, channel_id, model, platform_model?, unit?, currency?, input_price?, output_price?, cache_write_price?, cache_read_price?, image_price? |
| tags | id, name, color? |
| channel_tags | channel_id, tag_id |
| token_tags | token_id, tag_id |
| model_links | channel_id, group_rate_id, model_key, relation, token_entry_ids[], evidence_ref |
| group_confirmations | channel_id, group_rate_id, category_key, target_tag_keys[], source_tag_ids[], review_ref |
| quote_reviews | channel_id, group_rate_id, model_key, nominal_multiplier, already_effective, paid_cny?, credited_usd?, currency, billing_unit, checked_at, valid_until, evidence_ref |

导出方仅投递已清理的字段。禁止夹带密码、密钥、运行令牌、登录资料、原始响应或私人链接。地址仅允许安全的 HTTP(S) 站点入口，去除用户信息、查询、片段、反斜杠、百分号和空白等有疑义内容前须确认身份，无法确认时整项地址给 null。保留渠道与分组，显示地址待核对。平台、分组文本和模型键按原值提供。缺源价格 ID 时按渠道、模型、平台模型、单位、币种联合去重。多个同站渠道只共享站点，分组稳定键绑定来源、渠道、分组 ID。已有站点按规范入口或确认别名复用，保持原状态。

末三组无独立证据时均填 `[]`。`group_id` 是来源文本。`model_links` 每分组模型一行，明确提供分组 ID 和证据编号。`main` 和 `selected` 要求非空同渠道令牌记录集合且每条主模型或选中清单匹配，`explicit` 用于独立证明。模型键不超过 200 字节，无首尾空格。`group_confirmations` 每组一行，使用已启用的分类和同类目标标签，非空目标标签须有对应来源关联。`quote_reviews` 是管理员逐条核验的有效报价，需关联已有 `model_links`，使用 `CNY`、`token_reference` 和已核对、未到期的时间窗。已折算时充值两项必须为 null。输入文件本身不能证明外部事实，管理员核准前需核对证据编号。仅原始倍率、价格、可用标志不会产生线路、有效报价、授权、上架或下游分发。

## 在来源 Ubuntu 主机导出

`packaging/apw_export.py` 使用 Python 3.10 及以上标准库、Docker CLI 和 `apipanelwatch-postgres` 容器中的 `psql`。运行账户需要该容器的执行权限。`APW_DB_USER` 指定已获准在容器内无交互连接 `apipanelwatch` 的只读角色。`APW_SOURCE_INSTANCE` 是来源安装不变的标识，`APW_SOURCE_REVISION` 填实际来源版本，`APW_SNAPSHOT_ID` 每次新快照唯一。三者按上文标识格式填写。`APW_DIR` 指向本次授权的、尚未创建的绝对目录，父目录应由操作者控制。参数中不传密码、连接串或令牌。

```sh
umask 077
mkdir -m 700 -- "$APW_DIR"
python3 -B packaging/apw_export.py \
  --db-user "$APW_DB_USER" --source-instance "$APW_SOURCE_INSTANCE" \
  --source-revision "$APW_SOURCE_REVISION" --snapshot-id "$APW_SNAPSHOT_ID" \
  --output "$APW_DIR/snapshot.json"
```

脚本只执行一次 `docker exec -i apipanelwatch-postgres psql -X -v ON_ERROR_STOP=1 -qAtw -U "$APW_DB_USER" -d apipanelwatch`，以 `REPEATABLE READ READ ONLY` 同一事务读取 `public` 下七张表的指定列。输出目录须归当前用户所有、权限 0700 且路径无符号链接。写入文件权限 0600，原子发布，不覆盖已有文件。错误返回非零，成功仅输出 `counts`、`stats`、字节数及文件 SHA-256。核对渠道、分组、令牌元数据、模型价格、标签和两类关联数，交接后比较文件摘要与目标 `preview` 的 `batch`。

地址只留通过检查的 HTTP(S) origin。路径、参数、用户信息及不合规地址记入 `unresolved_origins`，名称等字段触发敏感模式时隐藏并记录 `redacted_fields`。价格列保留十进制原文，单位和币种为 null。分组快照只在内存中解析，取可用项，按 Id 或 Code 去重。无可用项时使用 GroupId 与 GroupName，解析失败或已有快照未匹配时保留未解。限定同一渠道，先比上游 ID，再比 Code 与上游 ID，最后比名称。NewApi 精确匹配，其他平台忽略大小写。同级冲突或多个候选组跳过关联。只把唯一分组下明确选中的模型写入 `model_links`。核对 `unmapped_tokens`、`conflicts`、`multiple_groups`、`unmapped_selections`、`invalid_snapshots` 和 `invalid_selections` 等统计，缺项视为零。确认分类和报价数组始终为空。

确认目标已接收且无需再保留来源副本后，仅清理本批文件与空目录。

```sh
rm -- "$APW_DIR/snapshot.json"
rmdir -- "$APW_DIR"
```

## 部署和执行

合并个人模式 `202612070233` 和本功能 `202612070235` 后从同一提交构建 API、管理端和单独的 CLI。CLI 不在默认安装包内。由同一安装的迁移负责人按现有升级流程备份并执行一次迁移。标准输入文件由受控目录提供，以下命令用于 Linux 服务器。

```sh
cargo build --release --locked -p api-server --bin api-server
cargo build --release --locked -p api-manger-catalog --bin apw-import
pnpm --dir apps/admin-web install --frozen-lockfile
pnpm --dir apps/admin-web build
target/release/api-server --migrate
target/release/apw-import preview < snapshot.json
target/release/apw-import apply "$PLAN" < snapshot.json
```

`PLAN` 取预演输出的 `plan`，`BATCH` 取 `batch`（原文件字节 SHA-256）。先核对 `counts`、新增/复用站点、待核对渠道、分组、模型线路、报价和逐项回执数。预演为只读事务。写入要求个人视图恰有一行，复核归属、输入、计划与目标版本，在单事务内提交。建议在低写入时段执行，锁等待上限 3 秒，单语句上限 45 秒。冲突或错误停批，提交结果不明时用原文件再次预演。原批次重放返回 `already_applied`，相同快照 ID 不得换内容，同来源一次只允许一个有效全量快照。

管理员在「目录 → 来源渠道」核对父子、停用、无组及待核对渠道，展开查看分组原倍率。原始价格、标签关联与令牌元数据保存在 `catalog_apw_facts`。按 `(batch,kind,ordinal)` 与 `catalog_apw_receipts` 对账，`ordinal` 从 1 开始，对应原数组位置。回执记录逐条摘要、目标 ID 和 `created/reused/archived/unresolved`。`catalog_apw_batches` 保存归属和计数。要核对处置数量可在 psql 中设置变量 `batch` 后执行以下只读查询。

```sql
SELECT kind, disposition, count(*) FROM catalog_apw_receipts
WHERE batch = :'batch' GROUP BY kind, disposition ORDER BY kind, disposition;
```

## 回退

```sh
target/release/apw-import rollback-preview "$BATCH"
target/release/apw-import rollback "$BATCH" "$ROLLBACK_PLAN"
```

`ROLLBACK_PLAN` 取回退预演的 `plan`。人工修改、额外子项、外部引用、归属变化或原始记录漂移时停批。回退只删除本批来源事实及新建目录对象，保留复用站点、不可变回执、对象写后快照、发布历史和回退墓碑。回退后的同一快照不可复活。CLI 不修改实例或权限。
