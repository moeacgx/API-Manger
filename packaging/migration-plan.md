# 旧数据只读预演（候选包 format 2）

本工具只读取 stdin 中已白名单脱敏的 v1 JSON；不读取数据库、不调用上下游、
不应用变更，不接受文件名、连接串或 apply。它不读取安装配置和凭据接口。
先核对归档外部 SHA-256 及可信来源中的应用/配方 SHA，再从解包目录执行：

```sh
python3 install.py verify
python3 install.py version
python3 -c 'import json; s={k:[] for k in "channels group_rates tokens model_prices tags channel_tags token_tags targets rules destinations sub2_bindings gateway_bindings".split()}; s.update(instance="example",code_revision="d48bb323d70a0d3a25480d10c682bbeb9b6aeb06"); print(json.dumps(dict(version=1,sanitized=True,sources=[s],review={k:[] for k in "tag_mappings prices rule_tags target_mappings candidates".split()})))' | env -i ./bin/api-manger-migration-plan dry-run
```

示例只有一个空的合成来源，仍会列出管理员映射待审核及凭据/验证码/统计跳过项；不是导出器，不连接任何旧系统。
实际输入必须先在受控流程中脱敏，`sanitized: true` 只是声明，不能代替脱敏。
来源版本固定为示例中的旧 DTO revision，与安装包对照源码 SHA 不同。
保留稳定来源实例和对象键；禁止凭据、连接串、原始正则正文、未列入 DTO 的字段。
上限为 1 MiB、每列表 256 项、累计数组元素 4096、嵌套深度 12，投影线路最多 4096。
未知/重复字段及非法值被拒绝；具体 DTO 以对应源码版本的 contract.rs 为准。

成功仅输出确定性 JSON 计划，退出码 0，mode 为 dry_run_only；失败退出码 2，
仅输出固定 MIG_SIZE、MIG_CONTRACT、MIG_VERSION、MIG_URL、MIG_LIMIT 或 MIG_IO。
不要把输入、计划正文或原始日志上传到公共证据中；计划仍可能包含脱敏后的业务标识。

计划分别记录站点/账户、分组、模型线路、标签映射、停用规则草稿及绑定来源。
confirmable 表示可准备复核，review 表示待审核（含明确冲突原因），skipped 表示跳过；
它们均不表示已迁移。冲突不得自动合并，人工停用与保护不得自动解除。
绑定来源及 remote_id 不证明当前远端所有权；仍需独立所有权、版本、审批及权限门禁。
本包不包含迁移应用入口、旧库读取器或凭据转移工具。

format 1 仅用于固定旧对照 d5d988acdbe61204d88a4709f2a8a85f7a5de63c，
只交付原 API/Worker，不含本工具或本指南。不得往旧包混装候选程序。
SHA-256 清单是完整性核验，不是数字签名或可信来源的替代。
