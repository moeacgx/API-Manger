import { OpsAgentApiError } from '@/api/ops-agent-contract'
import type {
  BindingStatus,
  JobRef,
  OpsAgentErrorKind,
  Run,
  RunEventKind,
  RunStatus,
} from '@/api/ops-agent-contract'

// 工作台展示文案：只描述服务端返回的事实和下一步，不回显错误原文。
// 颜色只是辅助，关键状态始终有文字；批准后的文案不宣称已分配、已同步或已执行。

export type Tone = 'neutral' | 'success' | 'warning' | 'danger'

export interface ErrorCopy {
  title: string
  detail: string
  retryable: boolean
}

const ERROR_COPY: Record<OpsAgentErrorKind, ErrorCopy> = {
  unauthorized: {
    title: '登录已失效',
    detail: '服务端不再认可当前会话；任务、预览与运行记录已清除。请重新登录。',
    retryable: false,
  },
  forbidden: {
    title: '没有该范围的权限',
    detail: '会话仍然有效，但服务端拒绝了这次读取或审批（实例、角色或披露许可不足）。只读的问答、知识库与历史仍可使用。',
    retryable: false,
  },
  expired: {
    title: '预览已过期',
    detail: '这条预览已超过服务端有效期，不能提交或批准。请重新选择任务并生成新预览；旧结果不会自动续期。',
    retryable: false,
  },
  context_changed: {
    title: '任务或审批版本已变化',
    detail: '任务状态、审批版本或相关事实在操作期间发生变化，旧预览不可再用。请重新读取并预览；不会自动重试。',
    retryable: false,
  },
  invalid_input: {
    title: '请求参数不被接受',
    detail: '服务端拒绝了这个请求的固定字段。请重新选择任务或刷新设置后再试。',
    retryable: false,
  },
  unavailable: {
    title: '操作审批设置读取失败',
    detail: '这表示实例审批设置接口读取失败，不表示实例未开通。请检查当前会话的 Read 授权、实例读取范围和数据库状态；全局模型连接可在“设置”中单独管理。',
    retryable: true,
  },
  invalid_response: {
    title: '后端返回格式与约定不符',
    detail: '响应没有通过目标、阶段、版本与结构校验，已拒绝显示。请确认管理端与后端版本匹配。',
    retryable: false,
  },
  failed: {
    title: '服务端返回了错误',
    detail: '这次请求没有完成。可以稍后手动重试；不会自动重试。',
    retryable: true,
  },
  network: {
    title: '无法连接后端',
    detail: '请求没有到达后端服务。请确认网络与网关可达后再试。',
    retryable: true,
  },
  timeout: {
    title: '后端响应超时',
    detail: '请求在限定时间内没有响应。读请求可以手动重试；写请求不自动重试。',
    retryable: true,
  },
  cancelled: {
    title: '请求已中断',
    detail: '这次请求被新的选择或页面切换取代，没有写入界面。',
    retryable: true,
  },
  unknown_write: {
    title: '写入结果未知',
    detail: '请求可能已到达服务端，但客户端无法确认结果。请读取运行历史核对；不会自动重试，也不会把这一步标记为成功。',
    retryable: false,
  },
}

export function describeAgentError(error: unknown): ErrorCopy {
  if (error instanceof OpsAgentApiError) return ERROR_COPY[error.kind]
  return { title: '操作失败', detail: '未能完成这次请求，请稍后重试。', retryable: true }
}

export const RUN_STATUS_COPY: Record<RunStatus, { label: string; tone: Tone }> = {
  previewed: { label: '已预览 · 待提交', tone: 'neutral' },
  awaiting_approval: { label: '待管理员审批', tone: 'warning' },
  queued: { label: '已批准', tone: 'success' },
  rejected: { label: '已驳回', tone: 'danger' },
  expired: { label: '已过期', tone: 'warning' },
}

export const BINDING_COPY: Record<BindingStatus, { label: string; detail: string; tone: Tone }> = {
  queued: { label: '待模拟绑定', detail: '已创建本次审批对应的模拟绑定队列任务，等待受控执行。', tone: 'warning' },
  running: { label: '模拟绑定执行中', detail: '模拟绑定队列任务正在执行；尚未报告完成。', tone: 'warning' },
  retryable: { label: '模拟绑定可重试', detail: '模拟绑定队列任务可重试，尚未完成。', tone: 'warning' },
  readback: { label: '回读核对中', detail: '正在回读核对绑定结果；尚未确认完成。', tone: 'warning' },
  succeeded: { label: '模拟绑定完成', detail: '模拟绑定队列任务报告完成；仍未改动真实规则、标签、目录组或通道。', tone: 'success' },
  review: { label: '待人工复核', detail: '模拟绑定队列任务需要人工复核；不能视为完成。', tone: 'danger' },
  cancelled: { label: '模拟绑定已取消', detail: '模拟绑定队列任务已取消。', tone: 'neutral' },
}

/** 运行标题：批准后只按服务端队列状态说话，不写“已分配/已同步”。 */
export function runHeadline(run: Run): string {
  if (run.status === 'queued') {
    return run.bindingStatus === null
      ? '已批准 · 队列状态未报告'
      : `已批准 · ${BINDING_COPY[run.bindingStatus].label}`
  }
  return RUN_STATUS_COPY[run.status].label
}

export function runTone(run: Run): Tone {
  return RUN_STATUS_COPY[run.status].tone
}

export const RUN_EVENT_LABEL: Record<RunEventKind, string> = {
  matched: '匹配',
  tags_checked: '标签核对',
  group_proposed: '分组提案',
  submitted: '提交审批',
  approved: '管理员批准',
  rejected: '管理员驳回',
}

export const RUN_FILTERS = ['all', 'match', 'tag', 'group', 'approval', 'execute'] as const
export type RunFilter = (typeof RUN_FILTERS)[number]

export const RUN_FILTER_LABEL: Record<RunFilter, string> = {
  all: '全部',
  match: '匹配',
  tag: '标签',
  group: '分组',
  approval: '审批',
  execute: '执行',
}

/** 过滤只看本次已读运行的真实事件与队列状态，不重新推断。 */
export function runMatchesFilter(run: Run, filter: RunFilter): boolean {
  if (filter === 'all') return true
  if (filter === 'execute') return run.bindingStatus !== null
  const kind: RunEventKind =
    filter === 'match' ? 'matched' : filter === 'tag' ? 'tags_checked' : filter === 'group' ? 'group_proposed' : 'submitted'
  if (filter === 'approval') {
    return run.events.some((event) => event.kind === 'submitted' || event.kind === 'approved' || event.kind === 'rejected')
  }
  return run.events.some((event) => event.kind === kind)
}

/** 匹配依据只由任务字段拼出，不冒充新的试测证据，也不把点赞同成批准。 */
export function jobMatchCopy(job: JobRef): string {
  const tags = job.confirmedTags.length > 0 ? job.confirmedTags.join('、') : '未报告确认标签'
  return `规则 ${job.ruleId} v${job.ruleVersion}（方案 v${job.planVersion}）的确认标签为 ${tags}，目标为 ${job.targetInstance} 的「${job.targetGroup}」；这是已有待确认任务的字段，不是新的试测证据。`
}

export function runExpiredAt(run: Run, now = Date.now()): boolean {
  const at = Date.parse(run.expiresAt)
  return Number.isFinite(at) && at <= now
}

const instant = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'medium', timeStyle: 'medium' })

export function formatInstant(value: string): string {
  const time = Date.parse(value)
  return Number.isNaN(time) ? '未记录' : instant.format(new Date(time))
}
