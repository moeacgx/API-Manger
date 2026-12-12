# #18：同源 Cookie 流量历史只读应用

本片从正式 Cookie 基线 `d5d988acdbe61204d88a4709f2a8a85f7a5de63c` 开始，仅导入
`2ccc4ef732529a5f4096baf442ca6a62e7791acb` 的 traffic / traffic-store、对应依赖、
文档和原始 `202612070118` 迁移。旧认证、intake、worker 和工作流未导入。
`5abe68f4467b05ad4492e7fe803810a5db374318` 仅作 RequestIdentity 锁顺序与
同源 GET 语义参考，没有引入任何财务实现。

## 路由与开关

`GET /api/v1/traffic/targets/{target}/history?limit=20&cursor=<URL编码的JSON>`

- `API_MANGER_TRAFFIC_HISTORY_ENABLED=true` 为服务端显式开关，缺省或其他值
  都关闭。关闭返回 503 `traffic_history_disabled`，不取得数据库连接。
- 正式 Cookie 沿用 `__Host-api_manger_session`；受控回环开发配置沿用现有
  Cookie 名。Bearer、自报管理员、实例请求头不能替代 Cookie。
- Origin 存在时必须与 AUTH_ORIGIN 精确相符；Origin 缺席时必须有单一
  `Sec-Fetch-Site: same-origin`。跨源、重复 Origin / Sec-Fetch-Site 均拒绝。
- 唯一查询参数是 `limit` 和 `cursor`，均不允许重复；默认20条、最多50条，
  查询串最多4096字节，解码后游标最多1024字节，目标最多128 UTF-8字节。
  不接受请求中的实例、端点、proof、metrics、状态、来源、时间或凭据字段。
- 响应统一 `Cache-Control: no-store`，并 `Vary: Cookie, Origin, Sec-Fetch-Site`。
  每页 JSON 上限512 KiB；不提供 POST、写建议、管理设置或触发采集的路由。
  Axum 的标准 HEAD 映射同样只查询并遵守门禁，不返回正文。

这不是目标发现 API。调用方仍需从受信应用取得可选 target 列表；本片没有
目录映射/枚举入口，也不扫描历史账本生成候选。一个 GET 只读取一个已登记目标，
不得为缺样本发请求或定时轮询，不启动后台摄取。

## 权威范围与事务合同

追加迁移 `202612070218_traffic_history_registration.sql` 仅建立服务端当前登记，
不修改任何旧迁移，不自动 seed。历史 `202612070118` blob 必须保持
`7194161b25625da28233b0d8940a65efbd8c5703`。登记表只能由后续受信安装/应用
边界写入；没有浏览器或管理员设置路由。本片没有实际安装/生产登记步骤。

登记固定绑定 `access_instance_targets` 的 target/instance 外键，包含账本实例、
渠道、组、请求/上游模型、绑定代数、来源引用、登记版本、桶及新鲜度策略。
启用缺省 false。目标/实例/账本实例不可改；其他范围变化必须增加登记版本，
绑定代数不可倒退。受信边界必须同时维护实际许可和这些登记，并保证账本采集
端使用相同范围；不得按名称或任意字符串认领账本身份。

每一页按已有全局锁顺序：用户共享锁 → 会话更新锁 → 实例与 Read grant
共享锁 → 当前目标映射/登记共享锁 → 精确账本 fence 共享锁。用户角色、会话
版本、过期、实例启用状态和当前 Read grant 在同一 PostgreSQL 事务核验；
登记内容和分页结果也在此事务读取。当前 grant 若先撤销，等待后的读取必须
拒绝；读取先获得锁则与撤权按事务顺序执行。游标不保存、不授予任何权限。

复用 `RequestIdentity::lock` / `instance(..., Read)`，不调用 `activity`、
`Access::current`、采集、audit、prune 或任何写栅栏函数。会话更新锁只用于
与撤销保持现有锁顺序，不执行 UPDATE、不延长登录活跃期。故纯浏览历史也会
正常触发现有30分钟空闲过期，不能用 GET 保活。

新 `read_history_on` 只执行 SELECT 与 SELECT FOR SHARE。它由调用方传入
已经在同一事务认证、锁定并从服务端解析的 `HistoryRegistration`；该类型
没有 Deserialize、URL、凭据或网络能力。`BindingProof.permitted` 是本事务
Cookie/Read grant/启用登记判断的结果，不是接收客户端布尔值的快捷授权。
proof 不跨事务缓存；每页重新解析。数据库查询最长3秒，锁等待最长1秒。

历史 `ObservationStore::page` 为旧摄取组合契约，会创建/推进 fence，**绝不能
用于这个 GET**。新入口对 fence：

- 不存在：返回已授权空页 `NeverObserved`；不 INSERT fence，不 seed 登记。
- 存在：revision、generation 和完整 scope hash 必须与当前登记完全一致；
  任何新旧版本差异返回409 `scope_changed`，不修复 fence、不泄露历史行。
- 只读取相同实例、target、scope 和 generation 的样本；不同历史范围被排除。

## DTO、状态与游标

响应为 `items / next / state / complete / suitability`。每个 item 包含记录 ID、
窗口起止 Unix 秒、归属代数、来源引用/固定源站提交、请求来源说明、接收时间、
state、late、conflicting、metrics、metadata 和 reasons。所有层级固定
`complete=false`、`suitability=AggregateOnly`。

metrics 只投影原始尝试/合格尝试/成功/失败/取消、质量分母、上游调用与状态样本、
429/4xx/5xx、延迟及 TTFT 样本和毫秒均值/p95、live/legacy 计数及样本门槛。
不输出账单、利润、排行、保护结论或写建议。源站 metadata 和缺证原因保留，
`live/relay` 文字明确是请求约束而不是完整来源回显或托管所有权证明。

| state | 含义 |
| --- | --- |
| NeverObserved | 当前授权范围没有可展示样本；无 fence 时同样返回此空页 |
| NoMatchingRow | 已保存的源站空行，metrics=null，不能冒充零流量 |
| NoSamples | 已保存明确零尝试的窗口，metrics.attempts=0，不能冒充健康 |
| Observed | 有可展示计数，仍不能封窗或作保护证据 |
| Stale | 窗口或源站生成时间超过受信新鲜度，保留原数和缺证原因 |
| Expired | 已知最新窗口已经超过14天保留期，不返回过期行 |
| EndOfPage | 续页位置之后没有更多记录 |

`page.state` 表示本页首条或空页状态；摘要必须读取第一页，不能把历史页当当前
状态。冲突、迟到、来源缺证独立存在，Observed 不覆盖这些警告。明确零量与
缺样本通过 metrics 是否为 null 和整数计数区分，包括已经 Stale 的记录。

next 是服务端生成、客户端原样 URL 编码回传的 JSON 游标；含范围摘要、目标、
窗口位置、记录 ID 与首次分页的最大 ID。keyset 按 window_end/start/id 降序，
不做全表 COUNT 或深 OFFSET。跨实例/目标/版本、负数、倒置位置和未来窗口
游标拒绝；字段不能扩权，也不是签名令牌。位置被人为改变最多改变当前授权
范围中的分页位置，不能选择其他 scope；不保证手工修改游标后的快照语义。

首次分页固定最大记录 ID，正常续页不纳入后来插入记录；冲突警告和新鲜度可能
变化，因此不承诺跨请求一致性数据库快照。最多读取单目标原有512条范围内的
50+1行，沿用现有索引；14天过滤只是读条件，GET 不物理删除过期数据，也不
改变淘汰水位。物理保留维护仍由后续受信边界处理。

错误合同：无效/过期/错误版本会话401；跨源、缺 Read grant、其他实例、未登记或
禁用目标403；当前 fence 不匹配409；非法查询/游标422；关闭/数据不可用503。
失败正文不包含原始 SQL、正文、会话、凭据或目标内容。

## 验证范围与剩余缺口

测试只使用自造协议样本和 CI 独立 PostgreSQL：真实登录获得 Cookie、实例 Read
grant、分页/投影、无 Cookie 与伪 Bearer、跨源/跨实例、撤权/禁用实例、会话版本
与过期、变更登记与历史 fence、错游标和范围隔离。授权空目标返回空页，快照比对
会话、登记、fence、样本及审计行完全不变；会话 last_seen 特意设为两分钟前，
防止错误保活未被测试发现。并发撤权使用实际行锁，不用永真应用权限替身。
同一提交保留全部旧流量规则及账本回归，迁移实际执行与重复执行。

这是后端历史读取片；未接真实下游、凭据、采集计划、浏览器界面或目标发现。
正式受信 seed/安装登记的交付和 UI 目标入口仍缺失。固定源站仍是两次非原子
聚合、无逐目标封窗水位，不能推出稳定排行、自动调度、利润或账单完整性。
NewAPI-Mao #446 的受限托管身份、模型控制和实际路由回执仍为其他后续工作，
本片不修改该项目、不部署、不运行安装演练。

## 已有受信目标选择器

`GET /api/v1/traffic/targets?limit=20&cursor=<URL编码JSON>` 与历史入口共用
`API_MANGER_TRAFFIC_HISTORY_ENABLED`，缺省关闭。Cookie、Origin、Fetch Metadata、
no-store、会话版本及当前 Read grant 门禁保持相同，不刷新会话活跃时间。
此接口仅发现现有启用登记，替代上文“没有枚举入口”的旧阶段说明；不创建目标，
不引入安装 seed 或管理设置页面，没有新迁移。

精确响应 DTO 示例（字段示例均为合成数据）：

```json
{
  "items": [
    {
      "target": "registered-line-a",
      "instance": { "id": "12", "label": "运营实例" },
      "group": "paid",
      "requested_model": "model-a"
    }
  ],
  "next": { "after": "registered-line-a" }
}
```

items 只含 target 选择器、已经获准的应用实例 ID 和标签、分组及请求模型展示。
实例 ID 用十进制字符串，避免 JavaScript 大整数精度问题；相同标签凭获准 ID
区分，标签最多256字符。不输出账本实例、来源/fence ID、上游模型、端点、凭据、
归属证明、版本或授权状态。group 最多64 UTF-8字节，requested_model 和 target
最多128字节；单页最多50项，不返回总数。

查询只允许各一次 limit 和 cursor，默认20、范围1～50；原始查询最多2048字节，
解码游标最多512字节，游标精确结构为 `{"after":"已返回目标"}`，拒绝额外字段。
没有 instance、source、enabled、proof 等可自报范围字段。空授权集合返回
`{"items":[],"next":null}`，不能推断其他实例是否存在。

每页同一事务按已有顺序锁定用户、会话、ID排序的启用实例与当前 Read grants，
再共享锁定匹配的不可变目标映射和当前启用登记。查询中先限制当前已授权实例
集合、精确映射和 enabled，再按 target_key 排序取 limit+1。限制3秒查询、
1秒锁等待；没有全表 COUNT/深 OFFSET，也不扫描或查询流量样本补候选。
实例权限集合沿用现有 RequestIdentity 的完整当前授权锁定，不新建缓存或
游标内授权快照；授权实例极多时受现有超时限制，失败不会返回部分未核验结果。

`next.after` 只来自本页实际返回的最后一项，**不使用多取的一项或隐藏候选**。
当前页没有更多获准记录时 next=null。收到游标后在相同事务内再次确认锚点是
当前启用且获准的登记；不存在、禁用、其他实例、撤权或多余字段都返回422，
不回显键。游标未签名，是位置而非权限：人为换成另一个当前获准目标只改变
自己的分页起点，永不扩大实例范围。当前 grant 被撤销时不沿用上一页权限。
后续页是新的授权视图，不保证跨请求快照；授权新增/登记变化可能改变分页结果。

没有样本或 fence 的 NeverObserved 目标仍可被发现，返回选择器本身不会变成
健康、完整或已托管声明。选中后历史 GET 继续独立核验当前 scope/revision/
generation；过期或不匹配历史仍按原策略拒绝，本片不改变该策略。

CI Cookie/PostgreSQL 回归覆盖两实例同名标签、隐藏/禁用/未登记目标、授权前
分页过滤、仅返回末项游标、伪造/撤权游标、撤权锁竞争和空页；逐表指纹确认
用户/会话/授权/登记/fence/样本/审计不变。未观察目标不插入 fence。
后续仍缺受信目标安装登记与真正 UI 选择器接线；没有自动轮询、来源请求或
生产采集。NewAPI-Mao #446 的可验证托管身份、单模型控制及回执仍独立待办；
所有历史聚合继续 AggregateOnly、complete=false，不形成排行、保护或利润结论。


## 等待后会话自然到期

历史 GET 在投影序列化后、目标列表 GET 在完成锚点及页查询后，均在原事务提交前
重新通过同一个 Cookie 构造的 `RequestIdentity::lock` 核验会话。既有用户/会话行锁
一直持有；复核使用数据库 `clock_timestamp()`，不会把事务开始时刻当作当前时间。
等待账本 fence 或登记行期间跨过30分钟空闲或12小时绝对期限时，丢弃准备好的页，
返回现有固定401错误及 `Cache-Control: no-store`、`Vary: Cookie, Origin, Sec-Fetch-Site`，
不返回 items、next、登记或样本。没有 Cookie 续发、last_seen_at 更新、审计写入或其他
新 SQL 写入；权限、禁用配置、游标、scope 与数据新鲜度合同保持原样。

`traffic_history` PostgreSQL 目标增加两个独立真实 Cookie 合同：
`cookie_history_rejects_idle_expiry_after_observation_fence_wait` 与
`cookie_targets_rejects_absolute_expiry_after_registration_wait`。同 Cookie 先成功读非空页，
再将唯一合成会话期限设为数据库时钟后600ms，分别持有准确 fence/登记锚点行锁。
通过阻塞连接 PID、`pg_blocking_pids` 与查询表名在200ms内证实真实等待且尚未到期，
轮询数据库返回的到期点后释放锁，总占用必须小于800ms，保留距现有1秒锁上限的余量；
只有401能通过，503不能冒充过期拒绝。成功及失败请求前后逐表指纹不变。
这些合同沿用 feature-gated `postgres-integration` 与真实迁移的 `sqlx::test` 隔离数据库；
本次仅离线预编译及列名，未执行 PostgreSQL 正文，时序合同仍待获准的隔离环境实跑。
本修复只加固已有只读边界，不代表正式采集或下游 NewAPI-Mao #446 已交付。
