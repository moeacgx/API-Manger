import { ConsultationApiError } from '@/api/consultation-contract'
import type {
  ConsultationErrorKind,
  EvidenceFlag,
  EvidenceSource,
  EvidenceSummary,
  HistoryStatus,
  Intent,
  PreviewReason,
  ProviderFailure,
} from '@/api/consultation-contract'

// 运营助手的展示文案：只描述现象和下一步，不回显服务端原文；颜色只是辅助，状态始终有文字。

export type Tone = 'neutral' | 'success' | 'warning' | 'danger'

export interface ErrorCopy {
  title: string
  detail: string
  retryable: boolean
}

const COPY: Record<ConsultationErrorKind, ErrorCopy> = {
  unauthorized: { title: '登录已失效', detail: '服务端不再认可当前会话；目标、答复与证据已清除。请重新登录后再试。', retryable: false },
  forbidden: { title: '没有读取权限', detail: '会话仍然有效，但服务端拒绝了这次读取（实例、来源或披露许可不足）。旧的目标与证据已清除。', retryable: false },
  context_changed: { title: '目标已变化', detail: '目标的业务版本或证据在读取期间发生变化，旧结果已清除。请重新选择目标后再提问。', retryable: false },
  expired: { title: '证据已过期', detail: '证据或授权已超过有效期，旧结果已清除。请重新选择目标后再提问。', retryable: false },
  evidence_insufficient: { title: '证据不足', detail: '当前没有足够的已核验证据来回答，旧结果已清除。请重新选择目标。', retryable: false },
  invalid: { title: '问题或参数不被接受', detail: '问题需非空、不超过 256 个字符/1024 字节且不含控制字符；请修改后再提问。', retryable: false },
  unavailable: { title: '咨询暂不可用', detail: '请核对 API 服务的 API_MANGER_OPS_CONSULTATION_ENABLED 和可读证据目标。可在右上角「Agent 设置」单独管理模型连接。', retryable: true },
  invalid_response: { title: '后端返回格式与约定不符', detail: '响应没有通过目标、版本与结构校验，已拒绝显示。请确认管理端与后端版本匹配。', retryable: false },
  failed: { title: '后端返回了错误', detail: '服务端未能完成这次咨询，可以稍后重新提问。', retryable: true },
  network: { title: '无法连接后端', detail: '请求没有到达后端服务。请确认网络与网关可达后重新提问。', retryable: true },
  timeout: { title: '后端响应超时', detail: '咨询在限定时间内没有响应，可以稍后重新提问。', retryable: true },
  cancelled: { title: '咨询已中断', detail: '这次提问被新的选择或页面切换取代，没有写入界面。', retryable: true },
}

export function describeConsultationError(error: unknown): ErrorCopy {
  if (error instanceof ConsultationApiError) return COPY[error.kind]
  return { title: '咨询失败', detail: '未能完成这次咨询，请稍后重试。', retryable: true }
}

export const INTENT_LABEL: Record<Intent, string> = {
  overview: '总体情况', quality: '试测质量', traffic: '线上流量', cost: '成本与利润',
  history: '操作历史', routing: '路由复核', intake: '入库复核', cleanup: '清理复核',
}

export const SOURCE_LABEL: Record<EvidenceSource, string> = {
  CatalogTrial: '目录试测（非下游渠道）', ModelTrial: '模型试测', NewApiMaoTraffic: '真实流量',
  ReconciledCost: '已对账成本', Estimate: '估算', ManualRecord: '人工记录', Simulation: '模拟',
}

export const SUMMARY_LABEL: Record<EvidenceSummary, string> = {
  Available: '观察到可用', Unavailable: '观察到不可用', Profitable: '盈利', LossMaking: '亏损',
  CostReconciled: '成本已对账', CostEstimated: '成本为估算', HumanObservation: '人工观察', Unknown: '结论未知',
}

export const SUMMARY_TONE: Record<EvidenceSummary, Tone> = {
  Available: 'success', Unavailable: 'danger', Profitable: 'success', LossMaking: 'danger',
  CostReconciled: 'neutral', CostEstimated: 'warning', HumanObservation: 'warning', Unknown: 'warning',
}

export const FLAG_COPY: Record<EvidenceFlag, { label: string; detail: string }> = {
  Missing: { label: '没有证据', detail: '当前没有可用证据，请人工核对来源登记。' },
  Unknown: { label: '结论未知', detail: '至少一条证据没有明确结论，不能据此判断。' },
  TimeUnknown: { label: '时间不明', detail: '至少一条证据缺少时间窗或观察时刻，无法判断是否过时。' },
  Stale: { label: '已过时', detail: '证据已超过时效，仅供了解历史观察，不能批准操作。' },
  LowCoverage: { label: '低覆盖', detail: '样本数低于知识判据，暂不能形成充分支持的结论。' },
  Contradictory: { label: '互相矛盾', detail: '同一来源、资源与时间窗的证据结论相反，需要人工复核。' },
  DifferentBasis: { label: '口径不同', detail: '证据来自不同来源、资源或时间窗，不合并比较。' },
  Simulated: { label: '含模拟证据', detail: '包含模拟证据，不能作为真实业务判断依据。' },
  UnverifiedSource: { label: '来源未核实', detail: '包含估算或人工记录，不是实测来源。' },
}

export const PROVIDER_COPY: Record<ProviderFailure, string> = {
  disabled: '解释服务已停用，本次没有生成新的建议；已核验的证据仍可人工核对。',
  deadline: '解释服务超时，本次没有生成新的建议，请人工复核。',
  invalid_output: '解释服务的输出不符合固定格式，已丢弃，请人工复核。',
  budget_exceeded: '解释服务的输出超出预算，已丢弃，请人工复核。',
  failed: '解释服务失败，本次没有生成新的建议，请人工复核。',
}

export const PREVIEW_COPY: Record<PreviewReason, string> = {
  catalog_scope_not_downstream: '当前范围是目录试测登记，不是下游渠道，因此不提供任何建议预览。',
  independent_action_permission_unconfigured: '尚未配置独立的动作许可，因此不提供任何建议预览。',
}

export const HISTORY_COPY: Record<HistoryStatus, { label: string; detail: string; tone: Tone }> = {
  available: { label: '窗口内有记录', detail: '已核实本登记单作业的排队命令或取消记录；重复排队审计合并，不代表多次创建或实测成功。', tone: 'success' },
  partial: { label: '仅部分覆盖', detail: '目录试测命令审计只部分覆盖：达到读取上限、定时排队无对应审计或缺少排队记录；不能推断完整历史。', tone: 'warning' },
  no_matching_events: { label: '窗口内无匹配记录', detail: '已获准核对该窗口内的排队与取消审计，没有匹配记录；不表示作业从未发生。', tone: 'neutral' },
  not_authorized: { label: '未获准读取', detail: '没有目录试测操作历史的独立披露许可，未读取审计；这不是空历史。', tone: 'warning' },
  unavailable: { label: '暂不可用', detail: '目录试测操作历史接点暂不可用，不能解释为空历史。', tone: 'danger' },
}

export const UNAVAILABLE_COPY = '来源未接入：真实流量、已对账财务与下游操作历史尚未接入，不能从目录试测推断。'

const instant = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'medium', timeStyle: 'medium' })

export function formatSeconds(seconds: number): string {
  const date = new Date(seconds * 1000)
  return Number.isNaN(date.getTime()) ? '未记录' : instant.format(date)
}

export function formatMicros(micros: number): string {
  return formatSeconds(Math.floor(micros / 1_000_000))
}
