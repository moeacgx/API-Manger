# M2 实测执行器契约（第一片）

本模块是独立逐线路/逐模型执行器；M1 模拟结果和资格规则保持不变。它不接入 intake Worker、应用装配、管理端或密钥仓，不读取数据库，不自动入库。当前轮即使测项全通过，`qualifies_for_intake` 仍为 `false`。真实调用只能由服务端实现 `AuthorizedTargetPort`，从运营预登记和后续目的限定密钥端口取得 HTTPS 目标与密钥；调用授权端口前必须结束任何数据库事务。浏览器 DTO 不得携带 URL、Key 或覆盖模型映射。

```rust
let executor = QualityExecutor::new(2)?; // executor 实例是跨线路的全局并发闸门
let evidence = executor.run_round(
    &authorized_target_port,
    registered_binding, // line_id / request_model / expected_model / mapping_version
    versioned_plan,
    bounded_limits,
).await?;
```

执行器固定向已预登记的 OpenAI 兼容 `/chat/completions` 路径发送非流式低 token 请求，只取唯一 choice 的完整 `stop` 答案。请求名取自受信 `ModelBinding`；上游自报 `model` 不参与判定。HTTPS 目标禁重定向、禁系统代理，禁 URL 凭据、query 与 fragment；只有 CI 回环夹具能使用 HTTP。请求次数上限 128、执行器并发上限 8、每轮时限上限 55 秒、单请求上限 10 秒、响应正文上限 64 KiB。401、403、429、429 后预算耗尽、缺模型、超时、协议不支持、上游错误分别使用封闭原因码；不会把错误正文写进证据。

每份轮证据绑定稳定线路 ID、分组 ID、请求模型和期望标准模型、精确映射版本、计划与轮次版本、样本库版本、来源、观察窗口、样本数、起止时间、配置的 `maximum_duration_ms` 与整轮 `duration_ms`。样本分别记录样本起止、并发许可等待时长、是否实际发出请求、请求起止和 HTTP 状态；`latency_ms` 仅对成功请求有值，失败/超时为 `null`。`attempted` 按 `request_attempted` 统计，不依赖是否收到 HTTP 状态。缓存延迟阈值只汇总成功且有定义延迟的请求样本。`ProtocolFixture` 是合成协议来源，不能代表授权实测、站方声明或真实流量。成功、失败、证据不足、未配置、不适用和预算耗尽为不同状态。必测但未配置、样本不足、观察窗口不足均不能算通过。每个结果和样本互相隔离，不聚合同组模型。

| 测项 | 第一片行为 | 状态边界 |
| --- | --- | --- |
| 可用性 | 实际发送兼容非流式请求，要求唯一完整答案 | HTTP 成功才通过；令牌拒绝、权限、限流、缺模型、超时、协议及上游错误分别失败 |
| 糖果 | 确定性整数算题；题库 `candy-integer-v1` 固定 | 仅精确匹配单一规范整数可得 100；解释句/文本中碰巧出现正确数字为 0 分 |
| 缓存稳定性 | 多次实发并采集 cached_tokens、prompt_tokens、延迟统计 | 缺少服务商缓存字段是未知；少于三份成功样本、缓存命中/延迟不达计划都不通过 |
| Veridrop | 不配置安全接口 | 未配置明确为 `not_configured`，没有模拟回执 |
| HTML 绘画 | 只有能力声明和受限作品证据契约 | 接口适配仍待办；不执行后台同源 HTML |
| 生图 | 只有能力声明和受限作品证据契约 | 接口适配仍待办；缺模型能力可标 `not_applicable` |
| 模型验真 | 离线 `LocalFingerprintDetector` 只消费已采集的脱敏答案 | 非三样本完整排名、未知、非模型、覆盖缺失都不能通过；候选和分数不是身份保证 |

Veridrop、绘画和生图必须由后续独立授权适配器接线；能力缺失可标不适用，但必测配置缺失不能报通过。作品端只保存 SHA-256、受限存储引用、媒体类型、题项/规则版本与来源等 `RestrictedArtifactEvidence` 字段；端口不得把任意 HTML 正文放入同源后台 DOM 执行。

## `lmfpd` 离线接线

已固定 `Ikaleio/lm-detector` Rust crate `lmfpd` 至提交 `59ce13d1d206f29d980a9c2f8e494d7dee36402a`（SDK 版本 0.2.1，源码 MIT）。`LocalFingerprintDetector::load` 必须提供运营登记的本地目录、`unified_bank.json` 与 `shared_detector.bin` SHA-256、登记版本和独立审过的样本许可批准标记。实现先核摘要，再用 `Detector::load` 的单个本地非 URL `sources`；不使用默认来源、不启用缓存或后台刷新。固定摘要只证明文件与登记相同，不证明样本许可。MIT 源码许可不覆盖模型参考样本库的分发许可；样本库文件不提交到本仓。

模型验真消费同一线路、同一分组、同一请求/标准模型映射及版本、同一测项和已同意/脱敏样本，不调用 `detect`、`request_sample` 或 SDK 网络路径。仅使用非空、限长、无控制字符且唯一的样本 ID；跨线路/分组/映射或测项样本排除。去重过滤后不足三份即为证据不足；`used_samples` 与持久化的 `sample_ids` 精确对应实际提交给分析器的三份文本。完整三样本排名时保存 decision、预测映射、覆盖型号、候选及分数；SDK 的排名/校准仍被标记 `insufficient_evidence / ranked_candidates_only`，交给人工多轮复核。原始响应文本不出现在 `Debug` 表示中。样本库未登记、摘要错误、许可未批准、预期模型不在登记覆盖、样本不足或结论未知均不得落为通过，也不会按站点名猜型号。

## 阶段接线与验收

后续接线方实现 `AuthorizedTargetPort`（预登记线路授权 + 目的限定密钥端口），在无 DB 锁状态下调用 `run_round`，保留 `RoundEvidence`，另行完成多轮预算、管理员显式授权、复核批准和仅绑定达标模型的资格签发。M1 Intake Job 必须原样保留 `simulated=true` 语义，不能把本模块的单轮结果直接回写为 `passed_pending_confirmation`。

CI 质量 crate 测试使用进程内合成回环上游，不运行外部服务、数据库、浏览器、Docker 或 WSL。覆盖实际 HTTP 构建、两模型独立、401/403/上游错误、糖果文本反例、缓存字段不足、预算和限流、未配置、不适用、精确模型请求映射及 Key/响应原文脱敏。测试和正式构建分开执行，测试运行限时 60 秒。草稿 PR 的 CI 只按当前 HEAD 识别；不合并 PR、不部署、不关闭 Issue #17，也不代表完整产品联调完成。
