import { fetchHome, fetchTargets, MAX_SELECTED_TARGETS, TARGET_PAGE_MAX } from '@/api/finance'
import type { FinanceDetail, FinanceTargetChoice } from '@/api/finance'

export interface ModelCost {
  value: string
  coverage: string
}

// 先按十进制精确加总，最后一次除法才舍入到四位小数。
function units(amount: string): bigint {
  const [whole, fraction = ''] = amount.split('.')
  if (!whole || amount.startsWith('-') || fraction.length > 28) throw new Error('金额精度异常')
  return BigInt(whole + fraction.padEnd(28, '0'))
}

const date = new Intl.DateTimeFormat('zh-CN', { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' })
function summarize(model: string, targets: FinanceTargetChoice[], details: Map<string, FinanceDetail>): ModelCost | undefined {
  const seen = new Set<string>()
  const requests = new Set<string>()
  let basis: string | undefined
  let cost = 0n
  let reference = 0n
  let included = 0
  let eligible = 0
  for (const target of targets) {
    const detail = details.get(target.selector)
    const report = detail?.report
    const rate = report?.multiplier
    if (!detail || !report || !rate || !detail.scope_complete || detail.state !== 'Complete'
      || detail.provenance !== 'observed' || report.provenance !== 'observed' || rate.provenance !== 'observed'
      || rate.state !== 'Complete' || rate.value === null || rate.included_requests < rate.minimum_samples) return
    const scope = detail.basis.scope
    const { start, end } = target.comparison_window
    if (scope.model !== model || rate.model !== model || scope.group_id !== target.group_label
      || rate.group_id !== scope.group_id || rate.unit !== scope.unit || rate.currency !== report.currency
      || rate.currency !== detail.basis.currency || rate.currency !== target.currency
      || rate.purpose !== scope.purpose || rate.purpose !== target.purpose || rate.unit !== target.billing_unit
      || end > detail.as_of || start >= end
      || [scope.window, report.window, rate.window].some(w => w.start !== start || w.end !== end)) return
    const key = JSON.stringify([rate.unit, rate.currency, rate.purpose, rate.benchmark_version.id, rate.benchmark_version.revision])
    if (basis && basis !== key) return
    basis = key
    const line = JSON.stringify([scope.instance_id, scope.channel_id, scope.group_id, scope.binding_generation])
    if (seen.has(line)) return
    seen.add(line)
    for (const { evidence } of report.requests) {
      const id = JSON.stringify([evidence.instance_id, evidence.binding_generation, evidence.source, evidence.record_id])
      if (requests.has(id)) return
      requests.add(id)
    }
    const denominator = units(rate.denominator)
    if (denominator <= 0n || rate.included_requests <= 0 || rate.included_requests > rate.eligible_requests) return
    cost += units(rate.numerator)
    reference += denominator
    included += rate.included_requests
    eligible += rate.eligible_requests
  }
  const window = targets[0]?.comparison_window
  if (!window || !reference) return
  const rounded = (cost * 10000n + reference / 2n) / reference
  const decimals = (rounded % 10000n).toString().padStart(4, '0').replace(/0+$/, '')
  const value = rounded === 0n && cost > 0n ? '<0.0001×' : `${rounded / 10000n}${decimals ? '.' + decimals : ''}×`
  return { value, coverage: `${date.format(window.start * 1000)} – ${date.format(window.end * 1000)} · 覆盖 ${included}/${eligible}` }
}

export async function loadModelCosts(keys: string[], signal: AbortSignal): Promise<Map<string, ModelCost>> {
  const wanted = new Set(keys)
  const byModel = new Map<string, FinanceTargetChoice[]>()
  const costs = new Map<string, ModelCost>()
  let cursor: string | null = null
  const cursors = new Set<string>()
  // 财务目标分页独立于目录。先找每个模型最近的结算区间，再取同一窗口的全部目标。
  do {
    const page = await fetchTargets({ cursor, limit: TARGET_PAGE_MAX }, { signal })
    for (const item of page.items) {
      const model = item.requested_model_label
      if (!wanted.has(model)) continue
      const current = byModel.get(model)
      const latest = current?.[0]?.comparison_window
      const window = item.comparison_window
      if (!current || !latest || window.end > latest.end || (window.end === latest.end && window.start > latest.start)) {
        byModel.set(model, [item])
      } else if (window.start === latest.start && window.end === latest.end) current.push(item)
    }
    cursor = page.next_cursor
    if (cursor && cursors.has(cursor)) return costs
    if (cursor) cursors.add(cursor)
  } while (cursor && !signal.aborted)
  const details = new Map<string, FinanceDetail>()
  const selectors = [...byModel.values()].flat().map(t => t.selector)
  for (let i = 0; i < selectors.length && !signal.aborted; i += MAX_SELECTED_TARGETS) {
    const home = await fetchHome(selectors.slice(i, i + MAX_SELECTED_TARGETS), { signal })
    for (const item of home.items) details.set(item.target, item)
  }
  for (const [model, targets] of byModel) {
    try {
      const result = summarize(model, targets, details)
      if (result) costs.set(model, result)
    } catch {
      // 单个模型的金额或时间超出可用范围时，仅该模型待核对。
      continue
    }
  }
  return costs
}
