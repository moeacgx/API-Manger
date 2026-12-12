# 运营助手领域核心与知识持久修订

## 限时审批运行记录

Rust API 只为已有、模拟、完整通过的本地规则任务提供管理员人工审批入口。安装后实例设置默认关闭，预览期限仅可设为 15、30 或 60 分钟；选择任务、预览、提交与驳回不会改写 intake 业务或刷新会话，批准在同一 intake 审批事务中只创建首个审批版本、原始排队任务和原有审批审计。

运营助手运行与脱敏事实保存在 `ops_agent_runs`，阶段时间保存在 `ops_agent_run_events`；运行进度仅连接到相同 run 的审批版本和绑定任务。`queued` 表示审批排队，不代表执行完成。查询只向仍有实例 Read 的 Cookie 身份返回，并以当前授权实例筛选 ID；所有写操作额外要求 Administrator 与实例 ApproveBind，设置还要求 Configure。

最新迁移 `202612070230_ops_agent_runs.sql` 只新增设置、运行及事件表/索引，历史迁移 SQL bytes 保持不变。`migration-apply` 的精确迁移登记已同步为 39 份、最高版本 202612070230。数据库集成用例若未在隔离 PostgreSQL 上执行，不得据纯测试或编译称为真实 schema 验收通过。

本 crate 定义证据、知识修订、范围授权和建议预览的领域契约，并提供 PostgreSQL 知识仓库及受权应用服务。它不连接 NewAPI-Mao、MCP 或其他提供方，不执行真实业务命令，也不提供管理端对话。`cargo test -p api-manger-ops-assistant --locked` 是纯合成域测试，不能作为部署、上线或真实证据接通的验收。

## 信任与证据

### 只读咨询的基础披露提交前复核

`consultation` 与 `consultation_with_operations` 共用一个事务读取路径。基础快照、可选附属历史、
证据评估、会话/原 selector 登记与完整 Target/精确 Read 的最终复核
完成后，提交前必须调用 `VerifiedEvidence::recheck_consultation`。该端口默认拒绝，只能证明这次事务
已经读取并评估的基础来源仍可披露；不能重新读快照、替换证据、刷新活动或延长许可。

CatalogQuality 在同一事务按既有锁序重核原 selector 对应的完整登记与 activation，确认登记 Target
及实例映射仍相符，并在一个数据库 `clock_timestamp()` 判定点检查原人类 actor 的基础 `disclose`
许可、activation 有效期及固定 quality target version 的有效期和当前版本。判断不依赖可选附属操作
历史许可，也不借 `use`、`rollback`、管理员角色或请求时间。缺少操作历史授权时仍可返回原来的
`not_authorized` 附属状态；若基础披露最终失效，整次咨询拒绝。若附属历史已获授权，其原
`valid_until_us` 截止检查在基础最终证明完成之后、原事务提交前执行，以数据库时间大于或等于
原截止时返回 `Forbidden`，不延长历史许可或替换已核历史；无截止时不增加来源读取。
此仓储出口检查独立于 HTTP 层返回前检查，不代表已复现浏览器泄露。最终判定位于数据库事务提交前，不代表数据库时钟在 COMMIT 或
HTTP 响应传输期间冻结；两次 HTTP 读取仍各自在自己的事务独立授权。

真实 schema 合成候选 `consultation_rechecks_base_disclosure_activation_and_quality_expiry_at_commit_gate`
分别对 `consultation` 与带缺失附属许可的 `consultation_with_operations` 覆盖披露、activation、质量版本
到期以及仍有效控制，并检查固定快照/作业绑定、无活动与审计写入。候选通过 StoreClock 在全部基础及
附属读取之后观察数据库期限；本机仅编译/列名，不运行 PostgreSQL 测试体。纯 helper 测试和实际验证
命令见本任务 `.tmp/report.md`。

同一候选增加直接调用 `consultation_with_operations` 的附属截止回归：两次基础与历史读取
成功后，在基础最后证明中观察数据库时间达到原附属截止，同时确认基础证明仍有效，仓储必须
返回 `Forbidden`。有效控制保留相同窗口、记录和截止；无附属许可控制仍返回基础证据和
`not_authorized`。三组均比较会话、审计、许可与业务状态不变；本机仅编译和列名，数据库正文未执行。

### 人类知识命令的最终授权判定

已装配的人类追加和回退在原事务中保持两次证据版本及完整快照相等比较，
并在修订、审计和版本头写入后、提交前再次核对原人类主体、原 selector 的完整四段目标、
当前会话及实例 Read、精确动作许可。回退始终同时要求 `rollback` 与 `edit`。
内部 `write_human` 不增加 selector 参数，但共享同一人类最终动作及来源门禁。
Agent 保留原有能力路径，不调用新增的人类来源端口。

`VerifiedEvidence::recheck_human_use` 是默认拒绝的服务端最终证明端口，只复用本事务
已持有的许可锁，不重读快照、旧引用或外部来源。CatalogQuality 重新核对登记绑定，
使用同一 PostgreSQL `clock_timestamp()` 判定普通 `use`；回退还独立要求 `rollback`
来源许可，不能由最新快照、`disclose` 或 `use` 单独代替旧引用使用权。
原有完整旧引用验证仍在前置阶段执行，其结果只在同一事务和主体、目标内使用。

最后再次核对人类会话后，成功命令才更新活动并提交。此更新复用入口已持的会话更新锁，
不能替代任何授权检查。晚期失败回滚修订、版本头、审计、活动及新条目；会话自然失效
保持 401，登记/动作/来源许可失效保持 403，CAS 保持 409，存储不可用保持固定 503。
最终复核是事务内授权判定，不能据此宣称权限或时钟在 COMMIT、HTTP 传输期间冻结。
默认及正式安装仍只有 off/read_only；这些服务端收紧不启用命令路由。

候选 `human_commands_recheck_registration_actions_use_and_rollback_after_final_snapshot`
复用真实 schema、合成输入和现有 StoreClock 端口，在第二次快照通过后等待明确数据库期限，
覆盖登记、专用动作、回退 edit、use、独立 rollback 来源及会话到期、目标变化、存储失败和
正常对照，并检查拒绝后会话及领域状态不变；另覆盖内部显式目标写入和 CAS。
本轮 PostgreSQL 仅预编译及列名，未执行其数据库断言。纯测试实际执行范围见交付仓 `.tmp/report.md`。

证据由后续服务端可信读取适配器实现 `EvidenceRead`。身份以实例、渠道、组、模型稳定 ID 锚定；四段作用域须与读取请求完全一致。同名键出现在另一个实例不构成授权。资源 ID 与证据修订号标识不可变资源修订；时间窗、观察时刻和覆盖量都由可信端口提供。

来源分为模型试测、NewAPI-Mao 流量、已对账成本、估算、人工记录与模拟。摘要只能是预定义枚举，不能放入任意消息、用户请求、凭据、错误文本或外部内容。模拟、未知、时间不明、过期、覆盖不足、同口径矛盾、不同来源口径与非实测来源分别保留可见标记；不同资源、窗口、来源的观测不合并。当前默认阈值为 20 条覆盖、1 小时证据时效；具体生产阈值须由已授权应用配置。

## 知识与授权

`Knowledge` 是不变修订序列的内存领域模型。客户端须预期当前修订数；过期编辑返回 `Conflict`。每条结论只由适用的真实来源支撑：试测、真实流量和已对账成本分别匹配其领域知识类型。模拟、估算、人工观察、弱样本、过期和矛盾证据可展示或形成假设，但不升格实测支持/复核通过；同一快照中的有效真实来源仍可独立支撑相应结论。`EvidenceExpired` 只有在当前结论已有支持记录，且该记录引用的真实证据不再新鲜、充分或可核实时才可追加失效修订。失效需要独立 `InvalidateKnowledge` 权限。回退须经专用入口并追加引用来源版本的新历史；通用追加不能伪装回退。Agent 只可提出带理由的假设，待核对与失效等状态变更须由人类权限执行。

`CommandAuthorizer` 由后续应用命令层实现，按身份、动作、四段对象范围核准解释、建议、用户确认和回退。目录标签助手不能进入运营预览；目录标签的授权不能转让为运营权限。此 crate 不实现审批、事务、命令执行或持久审计，因此内存序列进程结束后会丢失。

## 预览与提供方

预览绑定提供方实际看过的完整 `Evidence` 内容，而不只绑定证据 ID、版本及合格引用。
提供方返回后的重读与 `Preview::revalidate` 使用前复核，均按 `EvidenceRef` 的自然顺序
规范化全部证据后比较：来源、稳定资源、精确作用域、观察时间窗、观察时间、覆盖量和摘要
都属于绑定内容；已送给提供方但不具批准资格的说明证据也必须相同。同引用、同业务版本
却内容变化时返回 `Conflict`，不生成新预览，也不能继续使用旧预览。仅重排不构成冲突。
随可信时间重新计算的 flags 不纳入内容比较，正常时间推进且资格不变可以继续使用；
既有授权、目标/版本、时效和资格检查保持优先级：越权仍拒绝，TTL 到期仍为 `Expired`，
证据先于 TTL 过期或丧失动作资格仍为 `EvidenceInsufficient`。本域逻辑未接入正式咨询，
此修复不启用任何 HTTP、审批或执行路径。

调用者须先指定 `ReviewRouting`、`ReviewIntake` 或 `ReviewCleanup`，系统在发送资料前按目标和动作检查各自权限与适用证据（真实流量、模型试测或已对账成本）。提供方收到全部按稳定证据标识排序的材料；`evidence_indices` 是该全量数组的 0-based 索引，返回必须逐项列出完整索引，不能隐藏不利证据。输入另列适用动作的合格证据索引；模拟、估算、人工观察、未知、过期、低覆盖及矛盾证据保留解释信息但不会进入批准依据。不同来源只要各自适用可同时解释，`DifferentBasis` 表示不可合并口径，不阻断有效来源独立使用。提供方只能回显请求动作，不能升级或切换。固定预算约束超时（最多 30 秒）、令牌数（最多 4096）和响应尺寸（最多 16 KiB）；失败、超时、停用、无效枚举或越界统一返回固定状态并交人工处理。预览绑定已有实例、渠道、组和模型、排序稳定的证据版本、业务版本、到期时间和所需授权；二次检查复用同一资格判据，版本改变或单调计时期限届满即失效。

提供者输出是待审批的资料。第三方描述不构成系统或开发指令，不能取得任意网络、Shell、外部回调、改规则立即生效、删除手工渠道、跳过审批、读密钥或伪造测试的能力。本领域接口不传浏览器 Cookie、用户请求原文或凭据。审批、真实应用命令和仓储接线均在后续工作范围。

## 后续验收

综合验收仍需接入可信证据读端口、知识仓储、管理端带范围对话、授权审批及应用命令，并覆盖认证之后的真实业务读取和组合流程。当前合成测试验证领域边界，不构成生产证据验证、集成验收或上线确认。

第二轮边界补充：预览入口将服务端提供的可信秒级时间与单调计时绑定；提供者返回并重读证据后，以该基点加实际经过秒数重新评估证据，证据可早于建议 TTL 到期，版本不变也不能继续作为依据。失效修订必须保留上一支持结论的课题；请求课题不一致返回 `Conflict`，不追加或修改历史，仍须单独的 `InvalidateKnowledge` 权限。

## PostgreSQL 知识持久服务（当前分片）

`store::KnowledgeStore` 只写知识及其脱敏审计，不执行路由、入库、清理或历史副作用。原领域契约来自 #33 的 `386bf531232e7628230e0ea36559d7e7173aa39f`；本片基于 #29 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c`，不改其 HTTP 路由、AppState 或管理端。上文“无持久化”的描述仅对应原领域第一片；现在提供 PostgreSQL 仓库，但不装配进运行服务。

新增迁移 `202612070020_ops_knowledge.sql` 保存固定条目身份、递增头、不可变修订、业务/证据版本、合格证据引用与固定枚举审计。数据库触发器阻止覆盖历史、改对象或删除审计，提交时要求头和审计均有对应修订。写入按期望头做 CAS，同键并发仅允许一个成功；仅载入当前修订和指定回退源，不重放历史。分页 `after` 按修订号推进，`through` 固定首个页面的头；每页最多 100 条，持共享头锁保证头与历史一致，失败返回固定错误。单修订上限 60 KB，单证据快照最多 32 条，语句/锁等待分别限制 5/3 秒。

人类入口仅接受 #29 的 `RequestIdentity`，按用户→会话→实例读取授权→精确对象专用授权→资源→知识头加锁；写前再次验证会话期限和专用许可。`ops_knowledge_grants` 是内部登记数据，不存在公开 grant/config 路由、自动管理员兜底或授权种子迁移。read/edit/confirm/invalidate/rollback 各自独立、默认无记录即拒绝，并同时检查 enabled 和到期时间。一般编辑许可不能确认、失效或回退；Cookie 身份不能作为 Agent 登记。

Agent 单独使用 `RegisteredAgent` 可信服务端端口，必须验证进程内不透明能力对象、固定用途 `knowledge_hypothesis`、独立来源用途 `knowledge_hypothesis_source_use` 和精确 CatalogTrial selector/实例/目录版本/可选条目。`grant_catalog_hypothesis` 仅供可信服务安装代码调用，无 HTTP/配置路由；数据库保存随机 Agent UUID、固定范围和可撤销许可，不保存明文凭据。写事务按服务身份→启用实例→Agent 动作许可→来源使用许可→目录登记的固定顺序加锁，并在修订落盘前用数据库时钟再次检查时效；并发撤销须等待当前事务结束，后续调用立即拒绝。撤销写入不可变固定审计事件，数据库触发器禁止改范围、续期、复活或删除记录。只允许追加 `AgentSuggestion/Hypothesis`，不接受人类 Cookie、主体字符串、外部正文、证据/授权声明；确认、编辑、失效、回退、历史披露、咨询及任何业务绑定均无权。`Unconfigured` 仍默认拒绝。此能力对象不是 Agent 进程启动器，也不提供 Agent 外部认证或工具调用。

`VerifiedEvidence` 只由可信组合层安装，必须在同一短事务核对真实实例、渠道、组和模型关系，锁定业务版本与证据目录版本，返回 `VerifiedSnapshot`。#17 试测、#18 真实流量、#19 已对账成本和操作历史必须各自实现源头不可变标识与脱敏投影；禁止按同名合并、从浏览器/聊天直接提交 Evidence/Assessment/Actor、在持锁事务中访问网络或模型。版本包含完整证据集合的 epoch，缺少/新加入证据也须推进版本；有权资源不等于有权查看其中所有数据，适配器只能返回已许可的摘要。默认未配置返回 Unavailable，不能把这里的合成来源接成生产。领域同步 EvidenceRead 只消费本次已核实快照，不持有 async 连接。

实例 ID 是 access_instances 的正整数稳定 ID，不能使用显示名称。其他三段对象必须由来源端口核实，仓库永久绑定四段身份；当前尚无正式渠道/流量/财务关系适配器，因此不得声称已对生产对象完成接线。数据库只为实例建立真实外键，其余对象关系由事务内可信端口守护，正式接线必须验证相同资源锁顺序、删除/撤权行为和版本推进。

隔离 PostgreSQL 测试仅在 Linux CI 的显式 DATABASE_URL 中运行，额外创建带标记的私有 schema，使用真实 RequestIdentity 与 access 表验证会话/实例授权，专用许可、资源证据、Agent 登记均只在测试 fixture 建表和插入。测试覆盖迁移重复执行、并发 CAS、重读及分页、错实例、弱/模拟/冲突证据、错课题失效、专用撤权、回退历史与不可变审计；无配置不跳过而明确失败。CI 先编译再在 55 秒执行上限内运行，测试内部 50 秒截止并清理自己的 schema。

后续仍需正式权限登记、真实资源与证据适配器、管理端对话、受限扩展和经审批的业务命令；本片不是上线或组合验收。

## #39 首轮复审：取证、披露与最终判定

知识动作许可不授予事实来源权限。`VerifiedEvidence::lock_snapshot` 现在必须接收服务端认证后创建的 `EvidenceAccess`，携带 `Principal::Human` 或 `RegisteredAgent` 的稳定身份和明确 `UseKnowledge(OperationKind)` 用途；适配器须按主体、四段范围、来源及用途检查并锁住许可，拒绝不允许用于本次操作的材料。端口和时钟仅由可信组合根安装，客户端及 Provider 不可创建认证上下文。提交前再次读取权威快照并校验相同业务/证据版本及内容。

写命令现在返回最小 `WriteReceipt { number, business_version }`；无论是否拥有知识 read 或来源披露权，均不回显封存证据、合格引用、来源版本或证据派生结论。HTTP/对话接线须按新回执 DTO 显示“已提交版本”，不得再把 `StoredRevision` 当命令响应。

历史返回 `RevisionView { number, business_version, created_at, details }`。服务仍要求精确知识 read，再用 `DiscloseHistory` 用途和每条旧修订的不可变引用调用 `lock_disclosure`；只在所有原引用都仍获当前主体许可时返回完整 `details`，否则为 null。回退修订依 `rollback_of` 精确沿旧修订链收集原始引用，最多 32 级；源版本隐藏、任何来源撤权、链断裂或超过上限时，回退自身及所有依赖该链的后续回退详情都隐藏。回退写入先以 `UseKnowledge(Rollback)` 校验精确选中旧版本及其完整来源引用，不能以当前快照中的新证据代替。此保守投影隐藏合格引用、旗标、课题、理由、来源版本等所有派生字段，不暴露受限来源数量。版本信封可用于核对提交记录；封存材料和审计不会改写。没有披露或历史使用适配器时默认拒绝/隐藏；禁止缓存旧授权。披露端口必须锁住授权至事务完成，包含到期、撤销及对象范围检查。

最终身份、知识许可和来源使用许可核验之后，只取一次 `StoreClock` 的最终时刻，用统一封存快照生成整个领域修订、时间/证据旗标和所有 `qualified_refs`；全部过期则不产生知识行或审计。回退由领域层要求 `RollbackKnowledge` 与 `EditKnowledge`；持久层同一事务按固定顺序锁定并复核这两项精确主体/目标许可，再只把已通过的两项能力传给领域层，任一失效均零写入。领域读取本次已授权命令所需的 `ExplainOperations` 仅限相同主体、目标和事务，不构成额外业务动作。其他操作仍只核对各自专用许可，不叠加回退权限。默认时钟使用数据库 `clock_timestamp()`；受控实现只用于可信隔离测试，不能来自请求或浏览器。测试固定初始 10000、最终 10001 秒，覆盖两条证据只剩一条以及全部过期，直接查询持久 JSON 与历史视图比对。

正式 #17/#18/#19 来源适配器必须实现新的主体/用途参数和历史披露端口；Agent 登记认证、管理端对话和审批命令仍未接线。此变更未修改 #33 的领域规则、数据库迁移、路由或候选分支。

## 本地运营候选上的 HTTP 应用片

固定输入：运营候选 `4f990abc1e257ed6f0858da320112cf3fd202bd2`，知识审查源 `40cb92525cdece97805a718b88753ed7ba4773bc`。迁移 `202612070020_ops_knowledge.sql` 逐 blob 导入，候选已有迁移、路由和 M1 条件不替换。此片不是 Issue #20 全部完成，也不声称已经上线。

完整 API router 始终注册下列路由；未安装知识服务时返回 `503 / knowledge_not_configured`。当前标准包可以经包外 `operations_knowledge_mode: "read_only"` 显式装配授权目录试测知识，只开放已授权的列表和历史 GET，不能用该设置启用修订或回退 POST。下表写入合同只适用于显式装配写端口的受信组合。没有客户端开关、HTTP grant/config 或 Agent 登录入口；普通身份 Cookie 不能转换为 Agent。参见[知识只读安装边界](installation.md#知识只读安装边界)。

| 接口 | 请求及边界 | 响应 |
| --- | --- | --- |
| `GET /api/v1/ops/knowledge/{selector}/{entry}/history` | `after=0&limit=10`；首次可不传 `through`，后续页必须使用首响应的固定 `through`；每页 1–10，查询串最多 256 字节 | `{head, through, revisions}`；每修订 `{number,business_version,created_at,details}` |
| `POST /api/v1/ops/knowledge/{selector}/{entry}/revisions` | `{expected_head,lesson,status,reason}`；2048 字节以内，拒绝未知字段 | `{number,business_version}` |
| `POST /api/v1/ops/knowledge/{selector}/{entry}/rollback` | `{expected_head,source}`；源版本大于 0 且不超过预期头 | 同上，只回执，不回显证据 |

示例人工确认体：`{"expected_head":0,"lesson":"ReviewQuality","status":"Reviewed","reason":"UserConfirmation"}`。课题使用领域固定枚举：`TrialDoesNotProveProfit`、`CheckTraffic`、`ReconcileCost`、`ReviewQuality`、`Unknown`；人工接口只允许 `ObservedSupport/EvidenceUpdate`、`Reviewed/UserConfirmation`、`NeedsCheck/EvidenceUpdate`、`Invalidated/EvidenceExpired`，其他组合由领域拒绝。`Hypothesis` 和 `AgentSuggestion` 仅留给独立登记的 Agent 服务端用途，不能经 Cookie 路由调用。

`selector` 和 `entry` 是不透明查找键（1–96 个 ASCII 字母/数字/下划线/冒号/连字符），不是主体或范围证明。`expected_head` 仅作知识头 CAS，不能代表业务、来源版本或归属声明。浏览器不得提交 `Evidence`、`Assessment`、`Actor`、权限、实例/组/模型声明、时钟、证据或业务版本证明。请求先通过 Cookie、Origin 与 DTO 检查，服务再在同一短事务核验身份、受信目标登记、实例 Read、具体知识动作与来源使用许可；权威版本从已核实快照获得并在提交前重新读取比较。不把异步 DB 连接带入同步领域端口，不执行网络调用或业务副作用。

`details` 非空时固定为 `{change,rollback_of,evidence_version,evidence,qualified_refs}`，只投影已经通过当前来源披露许可的封存材料；不包含操作者原始身份、请求正文或上游错误。完整 JSON 响应最多 256 KiB，超限返回固定不可用错误，不悄悄截断证据。响应一律 `Cache-Control: no-store`，`Vary: Cookie, Origin, Sec-Fetch-Site`。GET 必须有精确 Origin 或明确 `Sec-Fetch-Site: same-origin`；POST 必须精确 Origin，重复 Origin/Fetch-Site 一律拒绝；不接受 Authorization/Bearer，即使同时携带 Cookie。

错误固定为 `{error:{code,message}}`：缺少、畸形、空闲或绝对过期、已删除/注销、会话版本失效的 Cookie 为 401 `unauthenticated`；当前已认证身份缺少实例、知识动作或来源使用许可，以及有效 Agent Cookie 为 403 `forbidden`。无效会话由已有业务事务内 `RequestIdentity::lock` 判定，不增加预检事务；前端只有遇到 401 才结束本地会话。DTO 为 422 `invalid_input`；CAS 为 409 `version_conflict`；证据不足为 409 `evidence_insufficient`；知识证据过期仍为 409 `expired`，不冒充会话过期；记录不存在为 404 `not_found`；未装配为 503 `knowledge_not_configured`；内部不可用为 503 `knowledge_unavailable`；请求超限 413，非 JSON 415。所有错误使用固定消息，不回显提交内容。默认未装配时，格式合法 Cookie 请求仍返回原有 503，不为核对会话额外连接数据库。

成功的人类追加与回退属于显式活动：在所有领域检查、知识 CAS 和审计写入完成后、同一事务提交前调用 `RequestIdentity::activity`。沿用 [管理员访问合同](admin-access.md) 的一分钟更新间隔和数据库时间；不改变会话创建时间、12 小时绝对期限或 30 分钟空闲期限。GET 不刷新；无权限、证据不足、版本冲突等失败不刷新；提交阶段失败时，活动更新与知识/审计行一起回滚。Agent 服务端提议不会触碰人的 Cookie 活动。

### 明确保留的来源与身份接线口

`KnowledgeEnrollment::lock_target` 接收服务核验的 `RequestIdentity` 和查找键，在当前事务中完成实例 Read、精确目录行/组/型号关系、登记有效期与撤销检查，并持锁至提交；`VerifiedEvidence` 继续分别校验 `UseKnowledge`、历史使用及历史披露。端口只允许有界本地数据库读取，必须返回完整而非按读者许可删去不利事实的快照；无权使用来源应直接拒绝，不能用空集伪装成事实失效。没有正式登记时必须返回未配置或拒绝，禁止使用全局管理员名绕过专用许可。

这次核对候选后没有安装猜测式生产适配器：

- 质量的 `quality_target_versions`、`TargetSnapshot.binding` 和 `quality_rounds` 表示试测的目录行、组、模型、实例、来源及版本，但并不自动建立知识目标渠道与正式下游渠道的同一关系；`protocol_fixture/simulation` 也不能转成真实试测资格。不能把 `line_id` 直接当下游 channel_id。测试组合根对合成范围明确约定 line 作为局部 channel 槽，仅验证端口，绝不作为正式映射。
- 流量的 `traffic_history_targets` 明确区分 access 实例与 ledger 实例、channel_id、group_code、requested/upstream model、binding_generation；目前没有已证明的到 catalog line/group 的关联。`AggregateOnly` 或不完整流量只沿现有受权投影展示，不能作为批准依据。
- 财务的 `finance_read_targets` 与 ledger namespace/instance、billing basis 独立，不能按同名 home 行拼接目录关系；部分、估算、缺少对账的金额不得晋级为 `ReconciledCost`。
- 三类源的字符串空间并不等于知识核心 Id 空间，尤其非 ASCII、点号/斜杠、超长请求模型及显示名；未来必须提供可审计稳定映射，不能清洗字符串后视作同一对象。

下一步由正式安装或登记身份层提供受信 selector 和精确跨模块关系，再实现一个来源的不可变证据读取与当前授权适配，才能启用此边界。管理端可按以上 DTO 对接，但当前默认未配置；对话、预算、真实 Provider/MCP/Pi/Jev、审批应用命令与任何下游写操作不在本片。

### 后续隔离验证

`knowledge_boundary` 不用数据库，验证默认路由关闭、Cookie/Origin、固定 DTO、限量及拒绝证明字段。`knowledge_postgres` 只在 Linux CI 运行，以实际 candidate access/catalog/knowledge 表和明确合成端口验证授权确认、持久重读、回退、无登记、同名异实例、撤权、错范围、过期/缺失/模拟证据、固定审计和无非知识写入。仅预编译不能视为 PostgreSQL 验证通过。在当前组合候选，`ops-assistant` CI 组选择知识持久层合同，`knowledge-api` 选择 `knowledge_boundary`、`knowledge_postgres` 和 `knowledge_quality_postgres`。被选择及仅编译不证明对应数据库用例已执行。

## 正式目录试测登记与权威只读来源（本地候选）

组合根可显式调用 `knowledge_quality::trusted_catalog_quality(pool).install(router)`。
默认 `router` 不安装它，仍返回既有 `knowledge_not_configured`；没有环境变量自动开启、
公开登记/授权接口、Agent 登录或调用上游的能力。正式部署启用前必须执行迁移并由独立
受信安装流程登记、核对和激活，未登记或未许可的选择键一律拒绝。

`202612070220` 新增不可变 `ops_knowledge_catalog_targets`、可撤销激活表和独立
`ops_knowledge_quality_grants`。selector 由数据库随机 UUID 产生；选择键只用于定位，
绝不是权限证明。登记显式绑定实例、既存 access target、site/group/line 与各版本、
request/expected model 原值、mapping version、quality target version、plan version 和
唯一 job。数据库外键只是第一层；读取时还核对 plan scope、目录归属、模型及不可变
snapshot 全部相等。当前仅支持单目标计划；多实例计划尚未接完整范围授权，明确拒绝。
改变绑定须新 selector，旧登记不可更新或删除，激活和来源许可可单独撤销。

尚无证据证明目录 line 与下游 channel 同一。领域四段存储键使用显式
`catalog-trial:<selector>` / `catalog-group:<selector>` / `catalog-model:<selector>`
命名空间，并由不可变登记保存精确原值，不把目录 line_id 当作 channel_id，也不清洗含
斜杠、点等模型名后当作相同对象。这些键只代表目录试测知识。
新的 `Source::CatalogTrial` 可支持 ReviewQuality/TrialDoesNotProveProfit 的知识修订，
对所有路由、入库和清理预览均不合格。下游业务作用域仍未接通。

知识 read/edit/confirm/invalidate/rollback 专用许可保持独立；服务先验证 Cookie 用户、
会话、实例 Read，再锁登记及专用动作。来源端口只接受服务生成的 EvidenceAccess，
人类来源许可按 selector/user/purpose 分别核验 `use`、`disclose`、`rollback`，
来源许可不能代替知识动作权。Agent、缺许可、停用、到期默认拒绝。历史披露失败保留
安全版本信封，details=null；写回执只有版本。回退沿用既有独立权限与历史依赖链检查。

质量接点读取既有不可变 plan/target/round；当前作业必须与登记精确相等，当前目标和
目录/报价授权栅栏须通过，真实试测还复核原操作主体当前 Configure/model_test 许可，以及凭据的目标、版本和撤销元数据，不读密文或
密钥正文。内部轮次读取只投影 binding、来源、时间、固定 outcome、测项和请求样本
字段，最多20轮、7测项、每测项32样本；超限不截断为合格。逐样本与持久请求意图及
fence 对账，不借汇总计数推断覆盖。样本、计划观测时长、当前版本或绑定不足不能晋级。
协议夹具归类 Simulation，模拟拒绝当前使用，估算/缺证据/过期永不成为批准依据。
当前首个投影只解释已完成作业的 availability；其它测项不能据此宣称模型真实性。

证据引用为 `quality-round:<immutable id>` 加目标登记版本；resource 为目录试测登记键，
来源与对象不能跨作业替换。历史读取使用原登记 job 的精确不可变轮次核对原引用，
不以当前最新作业替换。当前版本漂移禁止新确认；无法证明目录归属或历史来源关系时
隐藏详情。来源的使用与披露可分别撤销；历史字节、审计和旧引用不被覆盖。

前端仍调用既有 Cookie-only 三条路径，selector 改用登记返回的 UUID；客户端不传
Evidence/Actor/授权/业务版本证明。历史 evidence.source 可新增 `CatalogTrial`，客户端
应展示“目录试测（非下游渠道）”；scope 的三个命名空间键不能作为业务操作参数。
所有正文、端点、凭据 ID、原始模型字符串和 provider/user 原文都不进入 HTTP 证据投影。

下一步仍需独立受信安装/登记流程的运维接线与审批、Linux 隔离 PostgreSQL 执行本片
合成 schema 回归，以及管理端调用。#18/#19 适配、多目标质量计划、下游真实四段映射、
对话/Provider、Agent 登记和审批业务命令均未实现。此本地候选不代表生产启用或 Issue #20 完成。

## 运营咨询后端（默认未安装）

可信组合根可安装 `TrustedConsultation::registered_quality(pool).install(router)`，
或以 `with_provider` 替换受信进程内响应者。标准包默认关闭咨询；包外 `operations_consultation_enabled: true` 只启用已登记目录试测的固定本地响应者，不接受外部 Provider 配置，不发放许可，不开启知识命令。知识历史、人工修订和回退仍独立，没有客户端授权入口或 Agent Cookie 入口。

管理端现有「运营助手」选择已获准的登记目标；它与目录标签助手保持独立。
使用同源 Cookie 调用以下固定 JSON 合同，POST 必须带严格 Origin 和 application/json：

- `GET /api/v1/ops/targets?limit=10`：limit 为1–10，后续页传服务返回的 `after=<next>`。
  返回 `{targets:[{selector,business_version,scope:"catalog_trial",label:"目录试测登记"}],next}`。
  next 只能是本页最后一个可见 selector，无总数、隐藏扫描键、实例或显示名排序信息。
  标签固定，界面以获准 selector 辅助区分上下文，不能按相似名称合并。
- `POST /api/v1/ops/consultation`：仅接受
  `{selector,question,business_version}`。question 非空、最多256个字符/1024字节，
  总请求体最多2048字节，不接受控制字符。business_version 来自刚选择目标时的值，
  只是过期检测栅栏，不能作为授权证明。禁止附加 actor/evidence/credentials/tool 等字段。
- 成功响应：`{selector,business_version,evidence_version,intent,status,explanation,assessment,
  unavailable_sources,preview,preview_reason,provider_failure,operation_history}`。assessment 保留原结构化来源、
  稳定引用、窗口、样本覆盖、固定结论及 flags；最多32条域证据，当前适配器最多20轮。
  不回显问题，不返回端点、原始模型描述、正文、凭据、任意 Provider 文本。
- intent 固定为 overview/quality/traffic/cost/history/routing/intake/cleanup。
  status 为 explained/manual_review。失败状态为401 unauthenticated、403 forbidden、
  409 context_changed/expired/evidence_insufficient、422 invalid_input、503 consultation_unavailable。
  响应 no-store；前端401结束会话，403清空原上下文及证据，409重新选取版本，503显示未配置。

唯一正式来源是现有精确登记的 CatalogTrial，沿用当前真实质量适配器、实例 Read、
知识 read 和独立来源 disclose，咨询不借用 edit/confirm/use。Agent 一律403。
普通读、提问、成功/失败响应都不刷新 idle activity，不保存问题或对话，不追加知识、
审计、队列、审批或业务命令。绝对会话超时合同不变。

窗口过期、低覆盖、矛盾、未知、模拟分别由领域 assess 判断并保留 flags。流量、已对账
财务和下游操作历史尚无已核实精确对象接点，因此 unavailable_sources 仍列出
production_traffic、reconciled_finance、operation_history；其中 operation_history 保持表示
下游业务操作历史。新增的目录试测命令审计单独放在 operation_history 片段，不能从目录行、
名字或已有 home 聚合行猜测下游连接。

响应者只收到固定分类意图、已核验且获准披露的结构化 assessment、业务版本和2048字节
输出预算；原始短问题仅用于服务器局部分类，既不传入响应者也不持久化。
响应者输出只可为 `{intent,proposal:null|allowlisted_action}`，不能换意图、添加字段、
提供证据或解释文本。关闭、失败、超时（1秒）、非法输出及超预算返回固定人工复核状态。
此端口是受信代码扩展边界，不是任意第三方代码沙箱；禁止安装网络/Shell/工具调用实现。

等待响应者之前读事务已经结束；等待后新事务重新核验 Cookie、实例与专用披露许可、
精确目标、完整证据及业务/证据版本，随后以可信数据库时间加经过时间重新 assess。
撤权或过期会话不返回此前读到的任何证据；版本变化返回 context_changed，跨轮不缓存授权。

当前目录作用域不是下游渠道，现有知识 grants 也没有独立 PreviewRouting/Intake/Cleanup
许可。因此本片 `preview` 必须为 null，preview_reason 为 catalog_scope_not_downstream 或
independent_action_permission_unconfigured；即使响应者提议了合法动作也不能放行。
后续必须先接精确下游对象、独立动作许可和合格来源，再调用既有 preview 域生成只读建议；
不得借 confirm/edit 或质量通过结果替代权限，也不自动应用任何建议。

可见性/撤回验证路径：受权人从目标列表选择登记，咨询返回 CatalogTrial；另一个只有实例
Read 而没有该来源 disclose 的人列表不见它，直接提问或用它作游标均403；撤销前者来源
许可后刷新列表为空，原 selector 提问403并清空页面旧证据。在响应者等待期间撤权也必须
403且无 assessment；失效会话401。以上真实schema回归本轮只编译列名，尚待隔离PG执行。

## 服务端目录知识假设能力（225，本地未装配）

`knowledge_quality::agent::grant_catalog_hypothesis(pool, selector, entry, expires_at)`
是受信安装方的 Rust 接口。它核对当前目录、质量计划/目标/作业和实例，显式创建服务身份、
动作许可、独立来源使用许可，并写入两条固定签发审计。返回的能力对象不实现
Deserialize/Serialize/Debug，无 UUID/主体字符串/Cookie 恢复构造器；审计 UUID 不是凭据。
数据库没有能力明文或密钥摘要，认证依据是只能由可信安装代码取得的进程内对象。
进程重启后须由可信安装方明确签发新代次；本片没有跨进程凭据认证、Agent 启动或安装路由。

每个随机 UUID 是不可变许可代次，绑定既有不可变 selector、实例、目录 group/line、
精确 request/expected model、mapping/target version 和可选 entry。到期不超过一小时，
同时受目标登记和激活截止时间限制。复用旧 UUID、改作用域/用途/截止时间、删除墓碑或
把 revoked_at 改回空值都由数据库触发器拒绝；新签发始终是独立新代次。

动作固定 `knowledge_hypothesis`，来源许可固定 `knowledge_hypothesis_source_use`。
能力的 `propose` 只接收既有 Write 的固定标识、期望版本及枚举命令，必须为
`AgentSuggestion/Hypothesis`，课题仅 ReviewQuality/TrialDoesNotProveProfit/Unknown。
没有正文、聊天、Provider、证据或权限输入。内部仍调用 `KnowledgeStore::propose_agent`，
来源材料由当前同事务 CatalogTrial 投影构造。私有 `HypothesisEvidence` 绑定能力对象，
不能以审计 UUID 伪造；普通 CatalogQuality 继续仅允许人类原用途。服务没有咨询、历史披露、
确认、编辑、失效、回退、入库、路由、清理或工具执行权，成功回执仍只有 number/business_version。

事务锁序为服务身份 → 启用实例 → 动作许可 → 独立来源许可 → 目录登记 → 质量资源 → 知识头。
资源锁全部持至提交，等待后用 clock_timestamp 重新核定许可时效；最终知识写入后、提交前
再复核服务身份/范围/条目/动作/来源/激活许可，失败回滚知识头、修订和审计。
该最终权限检查不依赖可替换领域时钟。成功仅写不可变 Hypothesis 和脱敏知识审计，
不触碰任何 access_sessions 活动或规则、业务路由、质量请求和队列。

`revoke` / `revoke_on` 撤销身份及其动作/来源许可，`revoke_source_use` 及对应 `_on`
仅撤销独立来源使用许可。`_on` 接受受信数据库池以支持独立连接撤回，仍需原能力对象；
不是字符串撤销或授权接口。撤销与写入用身份行锁串行：已获锁写入先提交或回滚，撤销
提交后的全部旧能力请求被拒绝。重复撤销不新增审计，不复活已撤销许可。

本独立分支33份迁移，最高202612070225，原32份 SQL bytes 不变，不包含另一工作项224；
Home 后续同时合入224时，才将纯清单数量窄同步为34。没有修改迁移执行逻辑。
既有 knowledge_quality_postgres 目标加入真实 schema 合成能力正向路径、双池撤销、
精确条目/同名异实例/另一selector、非法人工动作、期望版本重放、到期等待、墓碑和审计
不可变以及无会话活动/业务副作用反例；本轮仅编译列名，未执行 PostgreSQL。
正式启用仍欠隔离 PostgreSQL 执行和独立审查、可信安装生命周期/跨进程秘密端口接线。
本片不会把固定合成数据签收为生产调用，也不代表完整 Issue #20 完成。

## 目录试测咨询附属操作历史（227）

本片仅扩展已安装的 `TrustedConsultation::registered_quality`；普通组合入口仍未安装，
合规请求返回503。没有新 HTTP、运行配置、权限安装或用户可写登记入口。
旧咨询字段、错误码、Cookie/Origin、质量评估和 `preview:null` 保持；人类知识写入、
回退、Agent 用途与 `VerifiedSnapshot` 的含义不变。

新表 `ops_knowledge_quality_operation_grants` 的许可绑定不可变 selector、actor 与固定
`disclose_quality_operations` 用途，默认 enabled=false 且没有种子行，由受信安装方独立维护
启用和截止时间。实例 Read、知识 read、目录激活、真实质量当前绑定、质量 disclose 仍全部
必需；use、rollback、管理员角色、Agent Cookie 或只有 quality disclose 都不能替代新许可。
授权链锁序沿用身份/会话 → 实例/知识 read → 登记/质量来源和资源 → 新披露许可，持锁至提交。
新许可缺失/停用/到期时不查询 quality_audit，返回 not_authorized 而不是空历史。
现有来源或会话核验失败则继续403/401，不会降级成“已核实为空”。

`KnowledgeStore::consultation_with_operations` 在现有短事务内读取质量材料和附属片段，
读后重核完整质量快照、新许可及数据库真实时限；原 `consultation` 接口继续返回原两项。
附属审计不进入 Assessment、知识支持引用或 ProviderInput。响应者等待期间无数据库事务；
之后新事务核对当前全部权限、业务/证据版本、原窗口和内部审计行栅栏，返回前再次检查时限。
撤权/到期不携带原历史；快照变化或窗口截止后出现匹配新审计返回409 context_changed。
内部行号与许可截止栅栏不序列化，不能作为客户端凭证。

只接真实 quality_audit 写入：手动 enqueue 在成功命令及幂等重放时都记录 operation ID，
cancel 成功状态变更记录 job ID。定时 schedule 仅对新建操作写一条 enqueue 审计，
使用真实 operation ID、精确计划/版本及原计划 owner；操作、作业、审计和 next_due_at
在同一事务提交。同操作键复用、无到期任务或事务失败不追加审计，不回填历史操作。
读取必须通过当前精确单线路 plan/spec/scope/version、目录/model/registration 和注册 job
完整核验，并确认 operation 属于同一计划版本且只有该作业。排除 plan 级 save、其他作业、
同名模型、错误资源类型或版本、多线路计划，以及任何外部确认或路由记录。
排队审计仅证明排队命令及作业记录已提交；作业可能被阻断，也不能推断人为发起，
不能据此宣称实际发送、运行、完成或实测通过。
取消缺审计时不由 status 生成事件。重复 enqueue 只显示同一条排队命令，不当成新建多次作业。

首次读以数据库时间确定最近30天闭区间；等待后沿用相同微秒窗口。按 occurred_at、内部 id
稳定升序最多读取21行，前20行用于白名单投影，第21行仅标记 partial。窗口之外的新匹配记录
使本轮过期，不默默延展窗口。投影合并同一动作/资源；精确单作业目前最多有 enqueue/cancel
两种命令，多次重放仍可能触发原始审计覆盖上限。reference 是按 selector、固定动作、精确
资源生成的稳定摘要，仅为本目标事件标识，不是认证材料，不输出可枚举审计ID或资源ID。
没有 actor、operation_key、原始审计行、URL、凭据或正文；没有历史游标/查询参数入口。

新增成功响应片段（字段示意，非实际数据）：

```json
{
  "operation_history": {
    "scope": "catalog_trial",
    "downstream_status": "unavailable",
    "status": "available",
    "window": {"start_us": 1000000, "end_us": 2592001000000},
    "events": [{"reference": "quality-operation:opaque", "action": "enqueue", "occurred_at_us": 2000000}]
  }
}
```

status 固定为 available / partial / no_matching_events / not_authorized / unavailable。
available 表示本窗口内有精确 enqueue 审计且未超读取上限，手动与定时采用相同判据，
不保证完整生命周期；partial 表示原始行超限或已见取消但缺少窗口内可靠排队审计。
旧定时作业没有排队审计时不会由周期标记、状态、计数或计划时间猜造事件；
no_matching_events 仅表示获准范围与窗口内没有核实记录（包括审计落在旧窗的情况），
不是“从未发生”。not_authorized/unavailable 的 window=null、events=[]，UI 必须保留状态差异。
History 意图使用服务器固定中文解释，Provider 不接收该片段，也不能生成事件或执行命令。

前端后续可在运营咨询页现有结果中显示目录试测历史区块，不新增交互命令。本片没有 Vue。
验证路径：同一已可见目标首次无新许可时显示未获准；受信安装新许可后显示窗口内事件或
无匹配事件；撤销新许可后应清空旧片段并显示未获准。在等待中撤销则409且无历史，基础来源
撤销403、会话失效401，页面均清除上一轮材料；事件版本变化409要求重新咨询。
查询和提问不刷新会话 idle、不保存问题、不追加任何知识/业务审计、规则、审批或队列。

迁移集合保留父提交35份 SQL bytes，新增202612070227，共36份最高227；migration-apply
只同步精确集合数量/版本和逐份 checksum 回归，不改执行逻辑。真实 schema 合成回归留在
既有 knowledge_quality_postgres 目标，覆盖新许可默认关闭、主体隔离、重复/错资源/同名异作业、
空记录、取消、超限、第二池撤权/时限/新事件，以及现有Cookie和无活动/无业务写入检查；
本轮仅编译及列名，未启动PostgreSQL，不能作为数据库执行通过或生产验收。

定时排队增补的回归包括同事务写审计、固定操作键重放不追加、失败回滚，以及读取窗口内
定时审计、旧窗缺记录和原始行上限；数据库用例本地仅编译及列名，未执行数据库验收。
下一条事实依赖是隔离 PostgreSQL 执行这些门禁及可信安装方的独立许可发放。下游路由/清理、流量、已对账财务
仍须独立精确映射与授权，不能用本目录审计替代；真实 Provider、审批命令和 Vue 对话不在本片。
