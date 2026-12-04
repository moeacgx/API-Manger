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
| 模型验真 | 显式登记的固定 SDK 三份独立指纹挑战，经原出站端口采样后本地 strict 分析 | 无登记零请求；完整排名也仅供人工复核、永不证明身份 |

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

## 固定版本的逐模型指纹计划

`model_authenticity` 与 Candy 是独立测项。Candy 仍是固定算题的单个整数，不再作为
指纹输入；旧 `RedactedSample`/任意已采集糖果文本分析入口已移除。默认执行器不装配
指纹登记，计划占位仍未配置。Veridrop 没有独立正式契约，继续未配置。

本机只读核对 Cargo 锁定的 lm-detector 提交
`59ce13d1d206f29d980a9c2f8e494d7dee36402a` 的 Rust README、challenge.rs 和 analysis.rs。
使用 `generate_challenges(3)` 生成三个独立SDK挑战，题目要求数在292～332之间且三题
互异，每题保留自己的 expected_count，不能硬填300。SDK strict 仍可能接受短于完整
题数的回答，因此进入SDK前额外要求恰好expected_count个1～355规范整数，限定ASCII
数字/逗号/空白且总长≤4096；禁止任意文本、负数、零、越界、超量、短样本和截断。
再用固定SDK的parse_numbers交叉校验，最后只调用本地`Detector::analyze(outputs,true)`。
不调用SDK detect/request_sample/build_request、URL源、下载或缓存刷新。

受信装配先用 `ReferenceWorkspace::open_private` 打开Linux安装方专属0700工作区句柄，
再以 `LocalFingerprintDetector::load(ReferenceRegistration, &workspace)` 加载本机只读目录。
样本许可、bank/detector摘要、精确built_at、受限模型表与SDK交叉校验规则见后文“已核验
参考字节与SDK加载边界”。没有合法库/许可或私有Linux工作区时明确缺失/未配置，不声称排名可用。

然后以 `FingerprintRegistration::trusted` 绑定完整ModelBinding、计划key/规范正整数
version、轮次、到期时间、显式max_output_tokens和已批准的token ceiling、cost、
billing_version。正式宿主将其显式挂载到该线路的受信端点，并将该端点交给
`ApprovedRegistration::new`；合成来源不能挂载。最小装配形态如下：

```rust
let endpoint = RegisteredEndpoint::trusted(scope, binding, registration_version,
    Source::AuthorizedTrial, registered_base)?
    .register_fingerprint(fingerprint_registration)?;
let approved = ApprovedRegistration::new(endpoint, model_test_reference, permission)?;
let scheduler = TrustedScheduler::new(jobs, vec![approved], credentials, executor)?;
```

批准模板核对线路/模型映射、计划key、精确规范版本、1～20轮及登记到期不越过模板
期限。持久授权摘要在既有endpoint_digest中追加域分隔的指纹承诺，覆盖完整绑定、计划、
轮次、期限、参考库版本与两个摘要、检测/挑战协议版本、输出上限和逐请求计费口径；
不包含路径或参考/样本正文。无指纹登记时既有摘要逐字节不变，作品摘要仍使用其原有
字段和隔离。

每次 `BackgroundTrial.execute` 都从本次委托端点挑选许可，并要求其完整绑定、计划key/
版本/轮次、有效期、当前snapshot逐请求预算和计费版本精确匹配。执行器视图只替换指纹
许可，继续共享同一HTTP客户端、解析器和Arc并发闸门；不会继承调用方executor上另一个
任务的指纹。其它获准计划版本/轮次可执行既有普通测项，但不启用指纹；缺登记、过期、
预算变化或错线时旧 `model_authenticity` 占位保持未配置，不发指纹样本。每个样本仍经
原持久gate核对登记、凭据、租约与预算，不改变撤销边界或已提交意图的计费。

排程器只对本次精确匹配的旧未配置model_authenticity占位（version=1，bank=fixed-v1）
激活运行时合同，写入 `lmfpd-strict-three-59ce13d-v1` 和受审本地参考版本，不修改持久
计划或其它测项。直接QualityPlan必须明确这两个版本和samples=minimum_samples=3。

在任何指纹请求前检查文本能力、登记/许可/覆盖/期限/版本、三题计数、剩余请求数、响应
上限及预算口径；三题无法覆盖则零意图零请求。指纹输出额外需求只在上述显式登记下
设置1328～2048的批准max_tokens；普通短答的64和HTML的2048保持不变。每题按完整JSON编码的UTF-8
字节数（包含提示/模型转义）+1024协议余量+批准输出上限保守估算，必须≤已有
request_token_ceiling。Guard还要求计划/线路原上限可覆盖三份ceil和cost；不扩大任何
已批准额度，实际可用余额仍由每样本持久gate在原事务串行裁决，竞争/撤销失败立即停止。

三个挑战只经原QualityExecutor目标端口发送：精确模型、排队后重新授权、固定基址与
公网DNS固定解析、单请求/整轮截止和before_request意图/计费都沿用原链。每个样本ID
为绑定线路/计划/轮次/题库版本和SDK随机挑战ID的摘要；同组其它线路、别轮、重复ID
不能填槽。一次短/不完整/拒绝立即停止，不收集替代第四份。超时已提交意图仍保守计费。

挑战和原回答不实现Debug/Serialize，不写存储/日志/DTO。题目用Zeroizing保存；回答经
严格校验后仅存本轮数字序列，轮结束清零原输出槽。SDK分析内部数字副本没有额外持久化。
纯本地同步分析输入有界，调用后复查整轮与登记期限，迟到结果不投影为有效排名。

安全排名附录位于`checks[].statistics.fingerprint`，包含绑定、固定协议/参考版本与摘要、
精确三个sample_ids/used_samples，以及受审的精确标准模型一项、库内rank和有限score/
可选0～1概率。其它SDK显示名、prediction自由文本、内部diagnostics和原文不透传。
quality-jobs展示层重新反序列化白名单并匹配当前binding、测项版本和已尝试样本ID，
未知字段或错线整个附录拒绝。排名始终`insufficient_evidence/ranked_candidates_only`，
不证明模型身份、不签发入库，即使合成控制组成功得出排名也保持qualifies_for_intake=false。

新增测试参考文件完全在任务临时目录中构造，不复制/下载任何真实参考数据；这只证明
固定Rust库、本地严格三题调用、回环请求路径和安全投影可工作。真实参考库许可、真实
供应商模型效果和正式安装注册都未提供，本轮不声称真实验真或真实排名通过。

## 阶段接线与验收

后续接线方实现 `AuthorizedTargetPort`（预登记线路授权 + 目的限定密钥端口），在无 DB 锁状态下调用 `run_round`，保留 `RoundEvidence`，另行完成多轮预算、管理员显式授权、复核批准和仅绑定达标模型的资格签发。M1 Intake Job 必须原样保留 `simulated=true` 语义，不能把本模块的单轮结果直接回写为 `passed_pending_confirmation`。

CI 质量 crate 测试使用进程内合成回环上游，不运行外部服务、数据库、浏览器、Docker 或 WSL。覆盖实际 HTTP 构建、两模型独立、401/403/上游错误、糖果文本反例、缓存字段不足、预算和限流、未配置、不适用、精确模型请求映射及 Key/响应原文脱敏。测试和正式构建分开执行，测试运行限时 60 秒。草稿 PR 的 CI 只按当前 HEAD 识别；不合并 PR、不部署、不关闭 Issue #17，也不代表完整产品联调完成。

新增作品夹具覆盖固定请求路径/字段、同组独立线路及稳定引用、共享请求/并发/等待预算、未登记和默认关闭、未知/超时/过大响应、坏图/尺寸/元数据/动画/尾随内容、无外部资源请求、失败作品保留、存储错误与敏感正文脱敏。本地只运行质量 crate 的合成测试，Cargo 并行度为 2，单次编译/测试进程最多 55 秒并分开执行。后续排程接点为 `run_round_with_artifacts` 与受信端口注入，管理端只消费受限作品证据和人工分项合同；本分支未接线、未建 PR。


## 正式试测的出站地址门禁

每个样本取得并发许可后重新授权。初始与新目标的 ModelBinding、来源和规范化登记基址
必须一致；基址比较包括 scheme、host、port、path，不接受供应商返回的新地址或重定向。
登记URL始终来自受信端口，不是浏览器DTO。新增地址证明不替代实例/凭据/登记版本、
活租约、撤销或预算授权；正式Worker与真实供应商安装仍未启用。

AuthorizedTrial 在 before_request 之前，通过系统解析端口按登记host/port解析，一次审核
完整答案集，最多16条；空、超限（不截断放行）、任一不许可地址、端口偏差、错误或超时
均拒绝。IP字面量走同一地址审核；按解析后的数值地址分类，不靠字符串前缀。
IPv4拒绝0/8、10/8、100.64/10、127/8、169.254/16、172.16/12、192.168/16、
192.0.0/24、192.0.2/24、192.31.196/24、192.52.193/24、192.88.99/24、192.175.48/24、
198.18/15、198.51.100/24、203.0.113/24以及224/3。IPv6保守只允许2000::/3，再排除
2001::/23、2001:db8::/32、2002::/16、2620:4f:8000::/48、3fff::/20；scope/flow信息
非零也拒绝。映射、NAT64、转换、文档、私网、链路本地、环回、组播和保留用途不放行，
部分可公网路由的特殊用途也保守拒绝。需要私址的部署本版不支持，不提供默认放开开关。

通过后创建单样本客户端，只给登记host返回刚审核的全部SocketAddr，对其它host直接
拒绝，无备用系统解析。URL不换成IP，TLS证书名、Host/SNI、登记端口与路径保持原值；
IP字面量仍使用原IP证书名。关闭系统代理、HTTP跳转与客户端重试，不复用前样本连接。
文本、缓存、糖果、HTML和PNG通过同一准备路径；两个固定协议路径只在原登记基址下
派生，不读取响应中的网络目的地。ProtocolFixture仍限定原数字回环HTTP及合成来源，
不会借测试来源启用正式外网请求。

排队受整轮时限约束；排队后单请求绝对截止时间取整轮剩余与request_timeout较小值，
覆盖重新授权、DNS、客户端准备、意图门禁、发送和响应解码。客户端准备后、意图之前和
实际发送前复验截止时间，不为网络阶段重置时间。系统DNS底层阻塞工作取消后可能由OS
继续收尾，但晚到结果不会提交意图或携密钥发送；同步客户端构造返回后也检查截止时间。
DNS和客户端准备不持数据库事务。合格地址后仍调用原before_request提交持久授权、预算
与意图；之前拒绝没有意图或尝试计数。已提交意图后失败保持原保守记账和unknown边界，
不自动重发或退款。

底层错误只映射已有AuthorizationDenied、RequestError、Timeout等稳定原因；新增目标、
解析答案及固定解析器不实现Debug，证据不包含endpoint、IP答案、密钥或正文。本片仅用
合成DNS、纯地址/固定解析测试和既有进程内回环协议测试验证，不真实解析域名或接供应商。
主机安装批准、真实TLS/网络验收和组合验收仍由Home另行执行。


## 已核验参考字节与 SDK 加载边界

`LocalFingerprintDetector::load(registration, workspace)` 先从登记路径各读取一次有界字节，
在内存中核摘要、许可、built_at与完整模型映射，再只把同一对不可变缓冲区交给SDK快照
装载器。**SDK不再接触登记原路径**，不依赖加载前后重复摘要。加载失败没有原目录回退、
网络源或旧缓存回退。

产品装载要求Linux。受信安装器显式创建/提供自己的私有工作目录，调用方持有
`ReferenceWorkspace::open_private(path)`返回的目录句柄；不从浏览器、环境变量或公共temp
寻找位置。工作区必须是绝对路径、最终组件为真实目录且非符号链接、owner等于Linux有效
UID、权限精确0700，并通过基于已打开目录FD的实际创建/删除检查。打开前后dev/inode一致；
其后输入来源锚定于目录FD，原路径更名或替换不改变句柄所指目录。

每次SDK加载以该FD为父目录，用独占 `create_dir` 生成进程号+原子序号子目录并设置0700，
固定文件名以 `create_new` 写入已核验bank与detector快照。SDK通过保持打开的子目录
`/proc/self/fd/<fd>` 同步读取确切快照。成功返回 Detector 之前显式关闭子目录句柄，并
分别尝试删除本次两个文件及独占子目录；全部确认成功才返回。删除一个对象失败不会跳过
其余对象；任一失败都返回固定脱敏 `ReferenceInvalid`，抛弃已解码的Detector，不包含路径
或底层错误。SDK失败和写入失败也经相同有界清理。Drop只作相同对象范围的尽力后备；
不存在时不截断、不复用、不覆盖；并发加载使用不同目录。根工作区句柄从调用者持有，
不接受另一个进程传来的FD号字符串。

非Linux正式构建的加载入口返回未配置，不退化为普通路径加载。Windows上的纯合成测试
通过cfg(test)专用私有工作区运行同一字节快照装载流程，仅证明SDK输入绑定和回收行为；
不把Windows ACL替身宣称为Linux产品目录权限证明。本机是Windows，所以Linux专用权限
测试已编译条件之外、没有执行；Home需在Linux独立验收该产品安全落点。安装器如何以
每租户/当前进程隔离创建、长期持有和销毁0700工作区仍需明确接线，但不存在普通temp
或环境变量自动后备。
