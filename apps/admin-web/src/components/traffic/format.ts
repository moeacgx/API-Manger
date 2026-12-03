// 流量历史展示用文案与格式。规则：
// - 缺失值说“缺失”，绝不补成 0；明确零量与无样本分开表达。
// - 状态、原因与回填状态都有固定中文标签，不把服务端枚举直接丢给用户。
// - 不做健康、排行、财务或保护结论：这里只描述已观测的原始计数。

import type {
  TrafficApiError,
  TrafficBackfillStatus,
  TrafficErrorKind,
  TrafficMetrics,
  TrafficState,
} from '@/api/traffic'

const STATE_LABELS: Record<TrafficState, string> = {
  NeverObserved: '从未观测',
  EndOfPage: '已到末页',
  Expired: '超出保留期',
  Stale: '已过期',
  NoMatchingRow: '空源站行',
  NoSamples: '零尝试',
  Observed: '已观测',
}

const REASON_LABELS: Record<string, string> = {
  NonAtomicAggregates: '聚合非原子',
  NoTargetClosureWatermark: '缺少封窗水位',
  FiltersNotEchoed: '筛选未回显',
  UpstreamOriginNotReported: '未报告上游来源',
  NoSamples: '无样本',
  LowVolume: '低量样本',
  MissingStatus: '缺状态样本',
  MissingLatency: '缺延迟样本',
  MissingUsage: '缺用量样本',
  UnknownSource: '来源不明',
  LegacyBackfill: '历史回填',
  Partial: '部分数据',
  DataLoss: '数据丢失',
  CoverageInsufficient: '覆盖率不足',
  WatermarkLag: '水位滞后',
  PendingFlush: '待刷新',
  FlushFailure: '刷新失败',
  Stale: '已过期',
  UnknownTimestamp: '时间未知',
  ReportedRateMismatch: '上报比率不一致',
}

const BACKFILL_LABELS: Record<TrafficBackfillStatus, string> = {
  pending: '待回填',
  running: '回填中',
  completed: '回填完成',
  failed: '回填失败',
  unknown: '回填状态未知',
}

const countFormatter = new Intl.NumberFormat('zh-CN')

const momentFormatter = new Intl.DateTimeFormat('zh-CN', {
  dateStyle: 'short',
  timeStyle: 'medium',
  hour12: false,
})

export function formatState(state: TrafficState): string {
  return STATE_LABELS[state]
}

export function formatReason(reason: string): string {
  return REASON_LABELS[reason] ?? '未知原因'
}

export function formatBackfillStatus(status: TrafficBackfillStatus): string {
  return BACKFILL_LABELS[status]
}

export function formatCount(value: number | null | undefined): string {
  if (value === null || value === undefined) return '缺失'
  return countFormatter.format(value)
}

/** 样本 / 分母：缺任何一边都说“缺失”，不把未知当成 0。 */
export function formatCoverage(samples: number | null, denominator: number | null): string {
  if (samples === null && denominator === null) return '缺失 / 缺失'
  if (samples === null) return '缺失'
  if (denominator === null) return `${formatCount(samples)} / 缺失`
  return `${formatCount(samples)} / ${formatCount(denominator)}`
}

export function formatLatency(milliseconds: number | null, samples: number | null): string {
  if (samples === 0) return '缺失（无样本）'
  if (milliseconds === null) return '缺失'
  const rounded = Math.round(milliseconds * 10) / 10
  return `${countFormatter.format(rounded)} ms`
}

export function formatMoment(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined) return '缺失'
  const date = new Date(seconds * 1000)
  if (Number.isNaN(date.getTime())) return '缺失'
  return momentFormatter.format(date)
}

function formatDuration(seconds: number): string {
  if (seconds < 60) return `${seconds} 秒`
  const minutes = Math.floor(seconds / 60)
  const restSeconds = seconds % 60
  if (minutes < 60) {
    return restSeconds ? `${minutes} 分 ${restSeconds} 秒` : `${minutes} 分钟`
  }
  const hours = Math.floor(minutes / 60)
  const restMinutes = minutes % 60
  if (hours < 24) {
    return restMinutes ? `${hours} 小时 ${restMinutes} 分` : `${hours} 小时`
  }
  const days = Math.floor(hours / 24)
  const restHours = hours % 24
  return restHours ? `${days} 天 ${restHours} 小时` : `${days} 天`
}

export function formatWindow(start: number, end: number): string {
  if (!(end > start)) return '缺失'
  return `${formatMoment(start)} — ${formatMoment(end)}（${formatDuration(end - start)}）`
}

/**
 * 指标缺失时的说明：区分“源站保存的空行”“明确零尝试窗口”“过期”和“从未观测”，
 * 任何情况都不把缺失写成 0，也不从中推出健康或流量结论。
 */
export function metricNote(metrics: Pick<TrafficMetrics, 'attempts'> | null, state: TrafficState): string {
  if (metrics !== null) return ''
  switch (state) {
    case 'NoMatchingRow':
      return '源站保存了这个窗口的空行：没有指标行，不能当作零流量。'
    case 'NoSamples':
      return '源站明确记录了零尝试的窗口：没有指标行，也不是健康证据。'
    case 'Stale':
      return '记录已超过受信新鲜度；没有可展示的指标，保留原数和缺证原因。'
    case 'NeverObserved':
      return '当前授权范围从未被观测：没有可展示的指标。'
    case 'Expired':
      return '记录已超出保留期：不再展示过期行。'
    default:
      return '本窗口没有可展示的指标。'
  }
}

export interface TrafficErrorCopy {
  title: string
  detail: string
}

function isTrafficApiError(error: unknown): error is TrafficApiError {
  return (
    typeof error === 'object' &&
    error !== null &&
    'kind' in error &&
    typeof (error as { kind: unknown }).kind === 'string'
  )
}

/**
 * 错误说明面向管理员：说明发生了什么、下一步做什么。
 * 只使用本端固定文案与状态码，不回显服务端正文、SQL、会话或目标内容。
 */
export function describeTrafficError(error: unknown): TrafficErrorCopy {
  if (isTrafficApiError(error)) {
    const kind = error.kind as TrafficErrorKind
    switch (kind) {
      case 'unauthorized':
        return {
          title: '登录已失效',
          detail: '服务端不再认可当前会话。请重新登录后再读取流量历史。',
        }
      case 'forbidden':
        return {
          title: '没有读取这个目标的权限',
          detail:
            '会话仍然有效，但服务端没有授予这个实例的读取权限，或该目标已停用 / 未登记。之前显示的记录已清除，请重新读取授权目标。',
        }
      case 'conflict':
        return {
          title: '登记范围已变化',
          detail:
            '账本范围与当前登记不一致，服务端拒绝返回历史行。这不会自动修复；请重新读取授权目标后再选择。',
        }
      case 'invalid':
        return {
          title: '请求在发出前被拒绝',
          detail: '管理端本地校验没有通过，这次请求没有发出。请重新选择目标，不要手工拼接或修改分页位置。',
        }
      case 'rejected':
        return {
          title: '分页位置不可用',
          detail:
            '服务端拒绝了这次续页位置（HTTP 422，invalid_query）。这只说明该分页位置不能继续使用；响应本身不能据此判断授权已被撤销。请从第一页重新读取。',
        }
      case 'disabled':
        return {
          title: '流量历史已关闭',
          detail: '服务端没有开启流量历史读取（API_MANGER_TRAFFIC_HISTORY_ENABLED）。请联系运维确认配置后再试。',
        }
      case 'unavailable':
        return {
          title: '流量历史暂时不可用',
          detail: '服务端或数据库暂时无法完成这次读取。请稍后重试。',
        }
      case 'invalid_response':
        return {
          title: '后端返回的内容不符合约定',
          detail: '流量历史响应格式与管理端预期不一致，已拒绝显示。请确认管理端与后端版本匹配。',
        }
      case 'network':
        return {
          title: '无法连接后端',
          detail: '请求没有到达后端服务。请确认后端已启动、网络与网关可达后重试。',
        }
      case 'timeout':
        return {
          title: '后端响应超时',
          detail: '流量历史接口在限定时间内没有响应。请确认后端服务运行正常后重试。',
        }
      case 'cancelled':
        return { title: '读取已中断', detail: '上一次读取被新的操作或页面停用取代，没有写入界面。' }
      case 'failed':
        return {
          title: '后端返回了错误',
          detail:
            error.status === undefined
              ? '服务端未能完成这次读取，请稍后重试。'
              : `服务端返回 HTTP ${error.status}，响应内容未展示。请稍后重试；持续出现时请联系运维。`,
        }
    }
  }
  return {
    title: '请求失败',
    detail: '未能完成这次读取。请稍后重试。',
  }
}

/** 只有后端明确拒绝续页位置（422 invalid_query）时成立；本地校验失败与 503 都不算。 */
export function isRejectedTrafficError(error: unknown): boolean {
  return isTrafficApiError(error) && (error.kind as TrafficErrorKind) === 'rejected'
}

/** 会话失效、无权限与取消之外的可重试错误：重复请求没有意义的错误不提供重试。 */
export function isRetryableTrafficError(error: unknown): boolean {
  if (!isTrafficApiError(error)) return true
  const kind = error.kind as TrafficErrorKind
  return (
    kind !== 'unauthorized' &&
    kind !== 'forbidden' &&
    kind !== 'cancelled' &&
    kind !== 'disabled' &&
    kind !== 'conflict' &&
    // 同一游标重试没有意义：被拒绝的位置需要从第一页重新读取。
    kind !== 'rejected'
  )
}
