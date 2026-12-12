import type { Quote } from '@/api/catalog'
import type { FetchState, ReceiptStatus, SourceField } from '@/api/sources'
import type { AnalysisDecision } from '@/api/taxonomy'
import { formatConfidence, formatRawValue, verdictStatus, type StatusCopy } from './catalog-format'
import { compareDecimal, parsePositiveDecimal, type PositiveDecimal } from './decimal-multiplier'

// 发现与分类相关的展示规则：状态同时给文字和图标语义，不靠颜色；缺项不补 0。

/** 没有来自下游的真实样本时，不生成稳定性排行，也不用离线夹具拼装。 */
export const STABLE_RANKING_NOTICE =
  '没有足够且及时的下游样本，暂不提供稳定性排行；离线分类夹具与主动试测都不能替代下游观测。'

interface RateLine {
  id: string
  model_key: string
  quote: Quote
}

export interface LowRateGroup<T extends RateLine> {
  modelKey: string
  /** 币种 · 计费口径；组内所有线路相同。 */
  basis: string
  /** 按折算倍率从低到高。 */
  lines: T[]
}

/**
 * 低倍率只在同模型、同币种与计费口径、报价可比且有效的线路之间比较。
 * 缺币种或口径、待核对、过期、无可比口径的线路不参与，更不会被当成 0；
 * 一个口径下少于两条线路时没有可比较的对象，不出结果。
 * 倍率按原始字符串直接交给与目录排序相同的解析器，不预先 trim、不转浮点，
 * 所以前后空白、指数、零、负数与超出后端 Decimal 范围的值在两种排名里一致地不参与；
 * 可归一化的等价写法（如 0.20 与 0.2）数值相同，保持原相对顺序。
 */
export function lowRateComparisons<T extends RateLine>(lines: readonly T[]): LowRateGroup<T>[] {
  const buckets = new Map<string, { modelKey: string; basis: string; items: { line: T; value: PositiveDecimal }[] }>()
  for (const line of lines) {
    const quote = line.quote
    if (quote.state !== 'comparable') continue
    const text = quote.effective_multiplier ?? ''
    const currency = quote.currency?.trim() ?? ''
    const unit = quote.billing_unit?.trim() ?? ''
    if (!currency || !unit) continue
    const value = parsePositiveDecimal(text)
    if (!value) continue
    const basis = `${currency} · ${unit}`
    const key = `${line.model_key}\u0000${basis}`
    const bucket = buckets.get(key) ?? { modelKey: line.model_key, basis, items: [] }
    bucket.items.push({ line, value })
    buckets.set(key, bucket)
  }
  const result: LowRateGroup<T>[] = []
  for (const bucket of buckets.values()) {
    if (bucket.items.length < 2) continue
    bucket.items.sort((a, b) => compareDecimal(a.value, b.value))
    result.push({
      modelKey: bucket.modelKey,
      basis: bucket.basis,
      lines: bucket.items.map((entry) => entry.line),
    })
  }
  return result
}

/** 分析结论的状态文字：过期的结论不再显示为当前建议。 */
export function analysisDecisionStatus(
  decision: Pick<AnalysisDecision, 'verdict' | 'confidence'>,
  expired: boolean,
): StatusCopy {
  if (expired) return { text: '已过期，不再支撑新的试测资格', tone: 'warning' }
  const base = verdictStatus(decision.verdict)
  if (decision.verdict === 'insufficient') return base
  return { text: `${base.text} · 置信度 ${formatConfidence(decision.confidence)}`, tone: base.tone }
}

export function receiptStatusCopy(status: ReceiptStatus): StatusCopy {
  switch (status) {
    case 'success':
      return { text: '导入成功', tone: 'success' }
    case 'forbidden':
      return { text: '来源拒绝访问', tone: 'danger' }
    case 'rate_limited':
      return { text: '被限流', tone: 'warning' }
    case 'missing_permission':
      return { text: '缺少许可', tone: 'warning' }
    case 'disabled':
      return { text: '来源已禁用', tone: 'neutral' }
    case 'invalid_data':
      return { text: '数据不合格', tone: 'danger' }
    case 'failed':
      return { text: '导入失败', tone: 'danger' }
  }
}

export function fetchStateCopy(state: FetchState): StatusCopy {
  switch (state) {
    case 'reserved':
      return { text: '已预留，等待核对', tone: 'warning' }
    case 'unknown':
      return { text: '结果未知，等待核对', tone: 'warning' }
    case 'blocked_unknown':
      return { text: '上次结果未知，等待核对', tone: 'warning' }
    case 'succeeded':
      return { text: '刷新已完成', tone: 'success' }
    case 'failed':
      return { text: '刷新失败', tone: 'danger' }
    case 'disabled':
      return { text: '来源已禁用', tone: 'neutral' }
    case 'missing_permission':
      return { text: '缺少许可', tone: 'warning' }
    case 'rate_limited':
      return { text: '被限流', tone: 'warning' }
  }
}

/** 来源字段：缺项或值为空显示未公开／待核对，不当作 0。 */
export function sourceFieldText(field: SourceField): string {
  if (field.state === 'not_published' || field.value === null || field.value === undefined) {
    return '未公开／待核对'
  }
  return formatRawValue(field.value)
}

/** 图标取不到时的站名首字回退，与服务端 fallback_initial 一致。 */
export function siteInitial(name: string): string {
  const first = Array.from(name.trim())[0]
  return first ? first.toUpperCase() : '?'
}
