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

文本执行器固定向已预登记的 OpenAI 兼容 `/chat/completions` 路径发送非流式请求，普通测项只取唯一 choice 的完整 `stop` 答案。请求名取自受信 `ModelBinding`；上游自报 `model` 不参与判定。HTTPS 目标禁重定向、禁系统代理，禁 URL 凭据、query 与 fragment；只有 CI 回环夹具能使用 HTTP。请求次数上限 128、执行器并发上限 8、每轮时限上限 55 秒、单请求上限 10 秒；文本响应正文仍限制 64 KiB，登记生图测项最多允许 8 MiB JSON，调用方可设更小上限。401、403、429、429 后预算耗尽、缺模型、超时、协议不支持、上游错误分别使用封闭原因码；不会把错误正文写进证据。

每份轮证据绑定稳定线路 ID、分组 ID、请求模型和期望标准模型、精确映射版本、计划与轮次版本、样本库版本、来源、观察窗口、样本数、起止时间、配置的 `maximum_duration_ms` 与整轮 `duration_ms`。样本分别记录样本起止、并发许可等待时长、是否实际发出请求、请求起止和 HTTP 状态；`latency_ms` 仅对成功请求有值，失败/超时为 `null`。`attempted` 按 `request_attempted` 统计，不依赖是否收到 HTTP 状态。缓存延迟阈值只汇总成功且有定义延迟的请求样本。`ProtocolFixture` 是合成协议来源，不能代表授权实测、站方声明或真实流量。成功、失败、证据不足、未配置、不适用和预算耗尽为不同状态。必测但未配置、样本不足、观察窗口不足均不能算通过。每个结果和样本互相隔离，不聚合同组模型。

| 测项 | 第一片行为 | 状态边界 |
| --- | --- | --- |
| 可用性 | 实际发送兼容非流式请求，要求唯一完整答案 | HTTP 成功才通过；令牌拒绝、权限、限流、缺模型、超时、协议及上游错误分别失败 |
| 糖果 | 确定性整数算题；题库 `candy-integer-v1` 固定 | 仅精确匹配单一规范整数可得 100；解释句/文本中碰巧出现正确数字为 0 分 |
| 缓存稳定性 | 多次实发并采集 cached_tokens、prompt_tokens、延迟统计 | 缺少服务商缓存字段是未知；少于三份成功样本、缓存命中/延迟不达计划都不通过 |
| Veridrop | 不配置安全接口 | 未配置明确为 `not_configured`，没有模拟回执 |
| HTML 绘画 | 登记文本适配器后发送版本化画题，将不透明作品交给受限存储端口 | 实际渲染未配置；已有作品仍为 `insufficient_evidence / manual_review_required`，截断作品保存后标失败 |
| 生图 | 登记单图 PNG 适配器后向固定 `/images/generations` 实发请求，验证内联 `b64_json` 静态 PNG | 可解码不等于画题达标；可复核作品保持证据不足，不授予入库资格 |
| 模型验真 | 离线 `LocalFingerprintDetector` 只消费已采集的脱敏答案 | 非三样本完整排名、未知、非模型、覆盖缺失都不能通过；候选和分数不是身份保证 |

Veridrop 仍未配置。绘画、生图的执行器已经可组合，但真实提供者注册、受限存储、独立渲染/人工审阅接线仍未配置；能力缺失可标不适用，适配器或存储关闭则明确未配置。作品证据只保存 SHA-256、受限作品 ID、媒体类型、题项/规则版本、计划/轮次、映射与来源等 `RestrictedArtifactEvidence` 字段。原始 HTML/PNG 只通过不实现 `Debug`、`Serialize`、`Clone` 的 `ArtifactSubmission` 交给受信存储端口；正文不进入轮证据、前端 DTO 或日志。

## HTML 与生图协议执行器

服务端授权端口在已有精确 `ModelBinding` 上调用 `with_artifact_adapters`，独立登记 `HtmlAdapter::ChatCompletionsV1` 或 `ImageAdapter::ImagesGenerateBase64PngV1`。未登记即关闭；客户端不能提交适配器、URL、Key 或新模型名。普通 `run_round` 默认使用关闭的存储端口，不会花费请求预算生成无法保留的作品。

```rust,ignore
let evidence = executor.run_round_with_artifacts(
    &authorized_target_port, registered_binding, versioned_plan, bounded_limits,
    &restricted_artifact_store,
).await?;
```

画题分别固定为 `html-scene-v1` 和 `image-scene-v1`：蓝天、草地、红顶白墙小屋、左树、右侧两个黄气球。未知题库版本在发请求前拒绝。HTML 使用文本端口、非流式、最多 2048 输出 token；不会读取标签数量、字符串长度或自报分数来判断质量。截断或被拒绝但仍有内容的 HTML 会保存为失败作品供审阅，缺内容、过大或无法解析的响应不能声称已有作品。

生图子集依据 [官方 Images Generate 文档](https://developers.openai.com/api/reference/resources/images/methods/generate/) 核对（2026-12-03）：固定 `POST <登记基址>/images/generations`，字段为精确登记的 `model`、固定 `prompt`、`n: 1`、`size: "1024x1024"`、`output_format: "png"`。本适配器只适用于已登记为**默认返回 `b64_json` 且支持上述字段**的兼容目标；不发送已弃用且非通用的 `response_format`，不写死厂商模型。响应必须恰好一个 `data` 条目并带 `b64_json`；出现非空 `url` 即拒绝，从不发第二个图片资源请求。

图片验证使用 `base64` 与 `png` 成熟库：JSON 最多 8 MiB、解码后文件最多 4 MiB、宽高各最多 1024、原始像素展开最多 8 MiB、PNG 解码器内部分配限额 16 MiB、最多 4096 个块。只允许 `IHDR/PLTE/tRNS/IDAT/IEND`，拒绝动画、隔行 PNG、文本/ICC/压缩元数据、尾随内容、SVG/HTML 及坏 CRC/坏压缩数据。PNG 库完成逐行解码并验证结束块，逐块/逐行及收尾检查请求截止时间；同步库的单步不能抢占，但输入、尺寸、内存及块数均有硬上限。实际照片 PNG 若含额外元数据将被保守拒绝，后续扩展必须增加资源边界验证，不能放宽为任意格式。

普通测项、HTML 和生图共用同轮授权快照、截止时间、实际付费请求计数，以及执行器实例的并发许可；图片数固定为一。授权、排队、网络、解码、存储都占轮次时限，存储结束前不释放许可。本轮没有自动重试或额外评分网络请求。跨轮/跨模型的货币金额预算仍需排程方实施，当前计数只是实际发送请求次数，不能冒充费用核算。

## 受限引用与人工评分合同

作品 ID 是 `qa-` 加绑定身份摘要，绑定线路、分组、请求/标准模型、映射版本、计划/轮次、题项版本、来源、样本 ID 和正文摘要。同一身份与作品可幂等保存；不同线路不会复用同一作品 ID。`RestrictedArtifactStore::persist` 的 `Ok` 只能在端口已安全保存后返回；存储失败/超时是证据不足，不输出可用引用。实现必须取消安全、幂等，并配置访问控制、保留期和独立下载；当前只交付端口，没有文件系统或公开静态资源实现。

HTML 按不透明数据保存，不解析、不执行脚本、不跟随外链、不请求 CSS/图片/字体。**本轮没有安全渲染器，也没有静态预览生成**；`review.renderer` 始终为 `not_configured`。后续受信渲染端口必须独立安全域、默认关闭、禁脚本、禁网、禁止任意资源访问，仅回传静态预览引用及可解释的分项证据，不能把可连接等同渲染完成。管理端不得将作品正文注入同源 DOM，也不得把受限 ID 当成公开 URL。

`ManualArtifactAssessment` 提供 `scene-review-v1` 四个解释性分项：对象与颜色、空间关系、视觉清晰度、安全静态呈现；每项为未审核/未满足/部分满足/满足。审核必须引用完整绑定证据与摘要，由后续端口验证审核员身份；不接受模型自评分，不从人工记录自动签发资格。图像可解码仅是格式证据，HTML 已存储仅是作品存在证据，二者保持 `insufficient_evidence / manual_review_required`，`score` 为空，`qualifies_for_intake` 始终为 `false`。

目前没有登记任何真实图片提供者、真实 Key、生产存储、沙箱渲染器或人工审批服务。现有 Veridrop、lmfpd、糖果、缓存逻辑不接入这些作品端口；未查询或绕过任何受限接口。协议夹具的来源始终为 `protocol_fixture`，合成纯色 PNG 不声称满足画题质量。

## `lmfpd` 离线接线

已固定 `Ikaleio/lm-detector` Rust crate `lmfpd` 至提交 `59ce13d1d206f29d980a9c2f8e494d7dee36402a`（SDK 版本 0.2.1，源码 MIT）。`LocalFingerprintDetector::load` 必须提供运营登记的本地目录、`unified_bank.json` 与 `shared_detector.bin` SHA-256、登记版本和独立审过的样本许可批准标记。实现先核摘要，再用 `Detector::load` 的单个本地非 URL `sources`；不使用默认来源、不启用缓存或后台刷新。固定摘要只证明文件与登记相同，不证明样本许可。MIT 源码许可不覆盖模型参考样本库的分发许可；样本库文件不提交到本仓。

模型验真消费同一线路、同一分组、同一请求/标准模型映射及版本、同一测项和已同意/脱敏样本，不调用 `detect`、`request_sample` 或 SDK 网络路径。仅使用非空、限长、无控制字符且唯一的样本 ID；跨线路/分组/映射或测项样本排除。去重过滤后不足三份即为证据不足；`used_samples` 与持久化的 `sample_ids` 精确对应实际提交给分析器的三份文本。完整三样本排名时保存 decision、预测映射、覆盖型号、候选及分数；SDK 的排名/校准仍被标记 `insufficient_evidence / ranked_candidates_only`，交给人工多轮复核。原始响应文本不出现在 `Debug` 表示中。样本库未登记、摘要错误、许可未批准、预期模型不在登记覆盖、样本不足或结论未知均不得落为通过，也不会按站点名猜型号。

## 阶段接线与验收

后续接线方实现 `AuthorizedTargetPort`（预登记线路授权 + 目的限定密钥端口），在无 DB 锁状态下调用 `run_round`，保留 `RoundEvidence`，另行完成多轮预算、管理员显式授权、复核批准和仅绑定达标模型的资格签发。M1 Intake Job 必须原样保留 `simulated=true` 语义，不能把本模块的单轮结果直接回写为 `passed_pending_confirmation`。

CI 质量 crate 测试使用进程内合成回环上游，不运行外部服务、数据库、浏览器、Docker 或 WSL。覆盖实际 HTTP 构建、两模型独立、401/403/上游错误、糖果文本反例、缓存字段不足、预算和限流、未配置、不适用、精确模型请求映射及 Key/响应原文脱敏。测试和正式构建分开执行，测试运行限时 60 秒。草稿 PR 的 CI 只按当前 HEAD 识别；不合并 PR、不部署、不关闭 Issue #17，也不代表完整产品联调完成。

新增作品夹具覆盖固定请求路径/字段、同组独立线路及稳定引用、共享请求/并发/等待预算、未登记和默认关闭、未知/超时/过大响应、坏图/尺寸/元数据/动画/尾随内容、无外部资源请求、失败作品保留、存储错误与敏感正文脱敏。本地只运行质量 crate 的合成测试，Cargo 并行度为 2，单次编译/测试进程最多 55 秒并分开执行。后续排程接点为 `run_round_with_artifacts` 与受信端口注入，管理端只消费受限作品证据和人工分项合同；本分支未接线、未建 PR。
