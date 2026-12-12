# 持久流量读取许可（独立224候选）

固定父688fd6ae32c9c33e4585898ccbeb3828674ebc62，新增唯一迁移202612070224；
31份历史SQL不动，migration-apply仅清单数32、最高版本224及校验值测试同步。
本候选没有223；Home未来合并223和224才核对33份，不把该数提前写入本分支。

## 可信安装与凭据边界

`worker::traffic_collector::durable::{issue,current_stamp,revoke}` 是HTTP之外安装组件
的内部入口，没有路由、Cookie、普通实例Read或通用管理员权限降级。
ServiceSubject只能由受信宿主创建，不能把浏览器字段直接转为此主体。
每服务最多32个唯一目标；登记精确包含access实例ID/稳定键、账本实例/渠道/组/
请求模型/上游模型/归属代数/来源/登记版本/桶/新鲜度，以及固定规范HTTPS origin、
固定协议 newapi-stability-16e54faa-get、不透明credential_ref/version。
安装输入非Deserialize，不存密钥，窗口由采集开始数据库时钟按桶冻结。
issue核对当前enabled实例和登记、有限TTL 60～86400秒及预期登记的有效期；
同名、旧模型/源/代数/版本、过期、空/重复/超额目标拒绝。

父许可永久保留版本墓碑：初次只能version=1，UPDATE恰好+1，DELETE/TRUNCATE拒绝。
重发/重配需要当前Stamp的CAS；revoke推进版本并关闭，重启通过current_stamp读取
当前CAS值，不能用旧Stamp或删除重建复活旧请求。子项同stamp不可UPDATE，替换必须
先推进父版本再删除旧项并插入新项，同一事务完成；变更来源/凭据/origin也如此。
DB owner/超级用户禁用触发器属于数据库信任边界，不在应用权限模型可防御范围。

凭据仅从外部明确注入的CredentialProvider::read取得，输入精确服务、target、
access实例ID、scope结构、origin、authority版本、不透明ref/version。默认DenyCredentials
拒绝，未登记/撤销/错范围不会调用该端口。没有读取现有账户、环境密钥或凭据库的
实现。安装方必须保证ref指向独立专用、已证明只读及目标范围的能力；字符串或
本地表不可能证明供应商已经签发此能力。

固定NewAPI-Mao提交16e54faa的stability GET要求AdminAuth+ChannelRead，不能据此
认定存在生产专用只读目标裁剪凭据。禁止用管理PAT、浏览器Cookie或任何现有生产
账户替代。#446仍OPEN；本片不读取或修改外仓，也不配置生产连接。

## 跨进程事务顺序

读取父许可FOR SHARE，等待后新语句使用clock_timestamp检查enabled、版本和期限；
然后锁子项、实例、不可变目标映射及登记。安装操作先父许可UPDATE，再按ID排序
锁所有实例，然后登记；撤权只需父许可锁。采集各阶段都用同一stamp，不用进程内
缓存代替持久授权。独立连接池和进程共享同一数据库许可行即可获得相同顺序。

1. 初始事务load许可/目标/登记；未授权时零凭据读取、零请求，提交释放锁。
2. 从受信端口读取精确凭据（最多10秒）；建立既有Attempt并保留初始DB冻结窗口。
3. ObservationStore首事务再次load相同stamp，复用原登记解析/账本去重路径。
4. fetch发送前另起短事务再load，结束后仅发送原有固定HTTPS GET；网络不占事务。
5. 写事务再次load相同stamp、当前登记，持有许可共享锁直到样本提交；新增
   before_commit窄钩子在全部写入后再次用数据库真实时钟复核，失败回滚本次写入。

撤权先获得排他锁时旧请求等待后拒绝；采集写事务先获得共享锁时撤权等待提交。
到期在数据库真实时钟核验，前置/尾部检查不使用客户端时间；before_commit时
已到期会回滚。授权决定线性化在最后一次成功核验点，不能撤回已经在途的包，
也不声称物理提交时间可与数据库时钟某一纳秒原子等同。
原首事务fence初始化仍可能已提交；拒绝结果保证不提交本次样本，不能说完全无
本地记账。重复/迟到/冲突、原counter和coverage均不改变。

生产可调用采集入口现在是durable::run_once；None服务默认Disabled，普通Worker
main仍不启动采集。旧run_once只在cfg(test)存在，旧InstalledCollector私有，仅
作为内部固定传输装配和隔离回归辅助，不是绕过数据库的生产公开入口。

## 验证与限制

新增两项默认离线测试：目标上限/重复与规范HTTPS、默认拒绝服务及凭据端口。
保留13项旧采集测试、协议/保护规则；32份迁移纯合同包含224缺失/校验漂移拒绝。
postgres-integration新增普通worker库测试
`traffic_collector::durable::tests::postgres::durable_authority_independent_pools_revocation_expiry_and_reissue`：
真实迁移、两个独立连接池，合成凭据/纯内存响应，覆盖合法往返重放、零授权零读凭据、
错实例、CAS重发/撤权/删除重建、在途撤权、读取凭据时撤权、提交先锁/撤权先锁的
等待分支、数据库期限、网络中登记重绑和旧安装登记拒绝。

本任务只编译/list PostgreSQL测试，未运行其body；动态SQL/迁移触发器语义、
跨进程线性化实际数据库表现待授权隔离CI验证。remaining矩阵包含worker且
--all-features，新旧两个PG测试都可选中；traffic矩阵不包含worker。
无本机DB/服务/Docker/WSL/浏览器/真实网络/Hosted CI，无推送。

所有观察保持AggregateOnly、complete=false；不用于保护、排行、财务或控制。
真实专用凭据供应、受信安装宿主身份、防止普通HTTP误接安装端口、隔离DB实跑、
生产TLS端到端验证仍是独立未完成依赖，不应因本地合成测试通过而开放采集。
