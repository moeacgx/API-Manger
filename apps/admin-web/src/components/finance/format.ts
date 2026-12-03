import {
  FinanceApiError,
  type FinanceComponent,
  type FinanceCoverageStatus,
  type FinanceDetail,
  type FinanceMultiplierState,
  type FinanceProvenance,
  type FinanceReport,
  type FinanceState,
  type FinanceSuggestionKind,
  type FinanceUnit,
  type FinanceWindow,
  type FinanceAdviceKind,
} from '@/api/finance'

// 财务展示规则：金额、比例、覆盖率一律原样显示服务端给的十进制字符串，
// 不转浮点、不补零、不四舍五入。null 表示“未知”，与已知的 "0" 是两回事。

export type Tone = 'neutral' | 'success' | 'warning' | 'danger'

export interface ToneCopy {
  text: string
  tone: Tone
}

/** 原样返回十进制字符串；null/空表示未知，不补零。 */
export function formatDecimal(value: string | null | undefined): string | null {
  if (typeof value !== 'string' || value.length === 0) return null
  return value
}

/** 已知金额与“未知”分开；null 用固定的未知文案，不写成 0。 */
export function formatKnownAmount(value: string | null | undefined): string {
  return formatDecimal(value) ?? '未知'
}

/** 记录覆盖：已知条数 / 预期条数。两者都是服务端整数，不推断缺失。 */
export function formatRecordCoverage(known: number, expected: number): string {
  return `已知 ${known} / 预期 ${expected} 条`
}

const timestampFormatter = new Intl.DateTimeFormat('zh-CN', {
  dateStyle: 'medium',
  timeStyle: 'short',
})

function formatEpochSeconds(value: number): string {
  const date = new Date(value * 1000)
  if (Number.isNaN(date.getTime())) return '未记录'
  return timestampFormatter.format(date)
}

/**
 * 元数据时间戳（as_of / updated_at / frozen_at / watermark / received_at）。
 * 服务端在“没有记录”时留 0，0 在这里表示未记录，不显示成 1970。
 */
export function formatRecordedAt(value: number | null | undefined): string {
  if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) return '未记录'
  return formatEpochSeconds(value)
}

/** 比较窗口边界是左闭右开的 Unix 秒；0 也是合法边界，按纪元原样显示。 */
export function formatWindow(value: FinanceWindow): string {
  return `${formatEpochSeconds(value.start)} → ${formatEpochSeconds(value.end)}`
}

export function unitLabel(unit: FinanceUnit | string): string {
  if (unit === 'million_tokens') return '百万 Token'
  if (unit === 'image') return '生图次数（次）'
  return unit
}

export function componentLabel(component: FinanceComponent): string {
  switch (component) {
    case 'input_miss':
      return '未命中输入'
    case 'cache_read':
      return '缓存读'
    case 'cache_write':
      return '缓存写'
    case 'output':
      return '输出'
    case 'image':
      return '生图'
  }
}

export function stateCopy(state: FinanceState): ToneCopy {
  switch (state) {
    case 'Complete':
      return { text: '证据完整（服务端封窗）', tone: 'success' }
    case 'Insufficient':
      return { text: '资料不足', tone: 'warning' }
    case 'Stale':
      return { text: '资料过期', tone: 'warning' }
    case 'NoRecords':
      return { text: '没有记录', tone: 'neutral' }
  }
}

export function provenanceCopy(provenance: FinanceProvenance): ToneCopy {
  return provenance === 'synthetic'
    ? { text: '合成数据', tone: 'warning' }
    : { text: '观测数据', tone: 'neutral' }
}

export function coverageCopy(status: FinanceCoverageStatus): ToneCopy {
  switch (status) {
    case 'complete':
      return { text: '尝试覆盖完整', tone: 'success' }
    case 'no_billable_attempts':
      return { text: '明确无计费尝试', tone: 'neutral' }
    case 'incomplete':
      return { text: '尝试覆盖不完整', tone: 'warning' }
    case 'unknown':
      return { text: '尝试覆盖未知', tone: 'warning' }
    case 'conflict':
      return { text: '尝试覆盖冲突', tone: 'danger' }
  }
}

export function multiplierStateCopy(state: FinanceMultiplierState): string {
  switch (state) {
    case 'Complete':
      return '倍率完整'
    case 'PartialCoverage':
      return '覆盖不足，倍率不可用'
    case 'InsufficientSamples':
      return '样本不足，倍率不可用'
    case 'NoComparableSamples':
      return '无可比样本，倍率不可用'
  }
}

export function suggestionKindCopy(kind: FinanceSuggestionKind): string {
  switch (kind) {
    case 'ReviewLoss':
      return '确认亏损'
    case 'ReviewLowMargin':
      return '低毛利'
    case 'ReviewCoverage':
      return '资料不足 / 低覆盖'
    case 'ReviewOnlineErrors':
      return '线上错误观察'
    case 'ReviewObservation':
      return '观察冲突 / 过期'
    case 'TrialIsNotOnlineHealth':
      return '试测通过不等于线上健康'
  }
}

export function adviceKindCopy(kind: FinanceAdviceKind): string {
  switch (kind) {
    case 'LowMargin':
      return '低毛利'
    case 'CacheCostDeviation':
      return '缓存费用偏离'
    case 'PersistentLoss':
      return '持续亏损'
  }
}

/** 是否有任何完整总额/毛利/倍率缺失：缺失时不得呈现为完整损益。 */
export function hasUnknownTotals(report: FinanceReport | null): boolean {
  if (!report) return true
  return (
    report.revenue.total === null ||
    report.actual_cost.total === null ||
    report.reconciled_cost.total === null ||
    report.estimated_cost.total === null ||
    report.gross_profit === null ||
    report.gross_margin === null ||
    report.multiplier.value === null
  )
}

/** 该详情是否只能显示已知小计/局部证据，不能外推完整成本、毛利或倍率。 */
export function isPartialEvidence(detail: FinanceDetail): boolean {
  return !detail.scope_complete || detail.state !== 'Complete' || hasUnknownTotals(detail.report)
}

export interface FinanceErrorCopy {
  title: string
  detail: string
  retryable: boolean
}

// 错误说明只面向管理员：发生了什么、下一步做什么；不回显凭据、原文或驱动信息。
export function describeFinanceError(error: unknown): FinanceErrorCopy {
  if (error instanceof FinanceApiError) {
    switch (error.kind) {
      case 'unauthorized':
        return {
          title: '登录已失效',
          detail: '服务端不再认可当前会话；财务数据已清除。请重新登录后再试。',
          retryable: false,
        }
      case 'forbidden':
        return {
          title: '没有财务读取权限',
          detail:
            '会话仍然有效，但服务端拒绝了这个实例或目标（未登记、跨实例、授权撤销或来源栅栏失效）。已清除之前的数据。',
          retryable: false,
        }
      case 'not_configured':
        return {
          title: '财务读取未开启或暂不可用',
          detail:
            '服务端返回 503。默认 API_MANGER_FINANCE_READ_ENABLED 未开启，或读取暂时不可用；请确认后端财务读模型与开关。',
          retryable: true,
        }
      case 'invalid':
        return {
          title: '请求参数不被接受',
          detail: error.message?.trim() || '服务端拒绝了分页或目标选择器；请刷新目标列表后重试。',
          retryable: false,
        }
      case 'unavailable':
        return {
          title: '财务服务暂不可用',
          detail: '服务端暂时无法完成这次读取，可以稍后重试。',
          retryable: true,
        }
      case 'invalid_response':
        return {
          title: '后端返回格式与约定不符',
          detail: '财务 DTO 结构或范围校验失败；请确认管理端与后端版本匹配。',
          retryable: false,
        }
      case 'timeout':
        return {
          title: '后端响应超时',
          detail: '财务接口在限定时间内没有响应；可以稍后重试。',
          retryable: true,
        }
      case 'network':
        return {
          title: '无法连接后端',
          detail: '请求没有到达后端服务；请确认后端、网络与网关可达后重试。',
          retryable: true,
        }
      case 'failed':
        return {
          title: '后端返回了错误',
          detail:
            error.status === undefined
              ? '服务端未能完成这次读取，请稍后重试。'
              : `服务端返回 HTTP ${error.status}；可以稍后重试。`,
          retryable: true,
        }
      case 'cancelled':
        return {
          title: '请求已取消',
          detail: '上一次读取被新的选择或会话变化取代。',
          retryable: false,
        }
    }
  }
  return { title: '请求失败', detail: '未能完成这次读取，请稍后重试。', retryable: true }
}
