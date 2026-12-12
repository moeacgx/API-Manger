import type {
  CheckKind,
  EvidenceItem,
  Outcome,
  RoundEvidence,
  Source,
} from '@/api/quality'
import { isVisibleEvidence } from '@/api/quality'
import type {
  ComparisonEvidenceItem,
  ComparisonMetrics,
  ComparisonThresholds,
  ComparisonTimezone,
  MetricState,
} from '@/api/quality-comparison'
import { CHECK_KINDS, formatInt } from './quality-format'

// 渠道质量对比的纯函数：窗口与时区、口径（版本）发现、指标展示与抽屉适配。
// 数值本身全部来自服务端汇总，这里只格式化，不重新计算分母、通过率或 P95。

// ---- 时区与时间窗 ----

export interface ComparisonTimezoneOption {
  value: ComparisonTimezone
  label: string
  /** 相对 UTC 的小时偏移；服务端只支持固定偏移。 */
  offsetHours: number
}

export const COMPARISON_TIMEZONES: readonly ComparisonTimezoneOption[] = [
  { value: 'Asia/Shanghai', label: 'UTC+08:00 · 上海', offsetHours: 8 },
  { value: 'Asia/Singapore', label: 'UTC+08:00 · 新加坡', offsetHours: 8 },
  { value: 'UTC', label: 'UTC', offsetHours: 0 },
]

export function timezoneOption(value: ComparisonTimezone): ComparisonTimezoneOption {
  return COMPARISON_TIMEZONES.find((entry) => entry.value === value) ?? COMPARISON_TIMEZONES[0]!
}

/** 服务端最长 31 天。 */
export const COMPARISON_WINDOWS: readonly number[] = [7, 14, 31]

const DAY_MS = 86_400_000
const HOUR_MS = 3_600_000

function rfc3339(ms: number): string {
  return new Date(ms).toISOString().replace('.000Z', 'Z')
}

export interface ComparisonWindow {
  from: string
  until: string
  dates: string[]
}

/** 含今天在内的最近 N 个该时区自然日；左闭右开，结束于明天 0 点。 */
export function buildWindow(
  days: number,
  timezone: ComparisonTimezone,
  now: Date,
): ComparisonWindow {
  const offset = timezoneOption(timezone).offsetHours * HOUR_MS
  const local = new Date(now.getTime() + offset)
  const todayStart = Date.UTC(local.getUTCFullYear(), local.getUTCMonth(), local.getUTCDate()) - offset
  const until = todayStart + DAY_MS
  const from = until - days * DAY_MS
  const from_ = rfc3339(from)
  const until_ = rfc3339(until)
  return { from: from_, until: until_, dates: windowDates(from_, until_, timezone) }
}

/** 窗口覆盖的该时区自然日（含首尾），与服务端补齐的 daily 序列一一对应。 */
export function windowDates(from: string, until: string, timezone: ComparisonTimezone): string[] {
  const start = Date.parse(from)
  const end = Date.parse(until)
  if (Number.isNaN(start) || Number.isNaN(end) || end <= start) return []
  const offset = timezoneOption(timezone).offsetHours * HOUR_MS
  const first = Math.floor((start + offset) / DAY_MS)
  const last = Math.floor((end - 1 + offset) / DAY_MS)
  const dates: string[] = []
  for (let day = first; day <= last && dates.length <= 400; day += 1) {
    dates.push(new Date(day * DAY_MS).toISOString().slice(0, 10))
  }
  return dates
}

/** 某个时刻在该时区所属的自然日（YYYY-MM-DD）；与服务端按记录时间分桶一致。 */
export function localDate(ms: number, timezone: ComparisonTimezone): string {
  const offset = timezoneOption(timezone).offsetHours * HOUR_MS
  return new Date(Math.floor((ms + offset) / DAY_MS) * DAY_MS).toISOString().slice(0, 10)
}

/** MM-DD。 */
export function dateLabel(date: string): string {
  return date.slice(5)
}

// ---- 口径：只从浏览器已经读到的证据发现版本 ----

export interface ComparisonScopeOption {
  /** 精确 expected_model。 */
  model: string
  checkKind: CheckKind
  source: Source
  executorVersion: string
  checkVersion: string
  sampleBankVersion: string
  mappingVersion: string
  /** 已加载证据里含该口径的轮数；只用于排序与提示，不是汇总分母。 */
  rounds: number
}

const VERSION_JOIN = '\u001f'

export function versionKey(option: Pick<
  ComparisonScopeOption,
  'executorVersion' | 'checkVersion' | 'sampleBankVersion' | 'mappingVersion'
>): string {
  return [option.executorVersion, option.checkVersion, option.sampleBankVersion, option.mappingVersion].join(
    VERSION_JOIN,
  )
}

function usable(value: unknown): value is string {
  return typeof value === 'string' && value.trim().length > 0 && value.length <= 200 && !/[\u0000-\u001f\u007f]/.test(value)
}

const SOURCE_ORDER: readonly Source[] = ['authorized_trial', 'protocol_fixture', 'simulation']
const KIND_ORDER: readonly CheckKind[] = CHECK_KINDS.map((entry) => entry.kind)

/** 已加载的可展示证据里出现过的比较口径；每个口径一项，版本不混合。 */
export function deriveScopeOptions(items: readonly EvidenceItem[]): ComparisonScopeOption[] {
  const found = new Map<string, ComparisonScopeOption>()
  for (const item of items) {
    if (!isVisibleEvidence(item)) continue
    const evidence = item.evidence
    const model = evidence.binding?.expected_model
    const mapping = evidence.binding?.mapping_version
    if (!usable(model) || !usable(mapping) || !usable(evidence.executor_version)) continue
    for (const check of evidence.checks ?? []) {
      if (!usable(check.check_version) || !usable(check.sample_bank_version)) continue
      const option: ComparisonScopeOption = {
        model,
        checkKind: check.kind,
        source: item.source,
        executorVersion: evidence.executor_version,
        checkVersion: check.check_version,
        sampleBankVersion: check.sample_bank_version,
        mappingVersion: mapping,
        rounds: 0,
      }
      const key = [model, check.kind, item.source, versionKey(option)].join(VERSION_JOIN)
      const existing = found.get(key)
      if (existing) existing.rounds += 1
      else found.set(key, { ...option, rounds: 1 })
    }
  }
  return [...found.values()].sort(
    (a, b) =>
      b.rounds - a.rounds ||
      a.model.localeCompare(b.model) ||
      KIND_ORDER.indexOf(a.checkKind) - KIND_ORDER.indexOf(b.checkKind) ||
      SOURCE_ORDER.indexOf(a.source) - SOURCE_ORDER.indexOf(b.source) ||
      versionKey(a).localeCompare(versionKey(b)),
  )
}

export interface ScopeChoice {
  model: string | null
  kind: CheckKind | null
  source: Source | null
  version: string | null
}

export interface ResolvedScope {
  models: string[]
  kinds: CheckKind[]
  sources: Source[]
  versions: ComparisonScopeOption[]
  selected: ComparisonScopeOption | null
}

/**
 * 用户选择在选项消失时按顺序回落：先模型，再测项（优先可用性），再来源（优先正式实测），
 * 最后版本（已加载轮数最多的）。来源之间永不合并，版本之间永不合并。
 */
export function resolveScope(
  options: readonly ComparisonScopeOption[],
  choice: ScopeChoice,
): ResolvedScope {
  const models = [...new Set(options.map((option) => option.model))]
  const model = choice.model && models.includes(choice.model) ? choice.model : (models[0] ?? null)
  const underModel = options.filter((option) => option.model === model)
  const kinds = KIND_ORDER.filter((kind) => underModel.some((option) => option.checkKind === kind))
  const kind =
    choice.kind && kinds.includes(choice.kind)
      ? choice.kind
      : kinds.includes('availability')
        ? 'availability'
        : (kinds[0] ?? null)
  const underKind = underModel.filter((option) => option.checkKind === kind)
  const sources = SOURCE_ORDER.filter((source) => underKind.some((option) => option.source === source))
  const source = choice.source && sources.includes(choice.source) ? choice.source : (sources[0] ?? null)
  const versions = underKind.filter((option) => option.source === source)
  const selected =
    versions.find((option) => versionKey(option) === choice.version) ?? versions[0] ?? null
  return { models, kinds, sources, versions, selected }
}

export function versionLabel(option: ComparisonScopeOption): string {
  return `执行器 ${option.executorVersion} · 测项 ${option.checkVersion} · 题库 ${option.sampleBankVersion} · 映射 ${option.mappingVersion}`
}

// ---- 指标展示 ----

export type ComparisonMetricKey = 'pass_rate' | 'p95_latency_ms' | 'attempted_samples'

export interface MetricDescriptor {
  key: ComparisonMetricKey
  label: string
  unit: string
  order: string
}

export const COMPARISON_METRICS: readonly MetricDescriptor[] = [
  { key: 'pass_rate', label: '通过率', unit: '通过率 = 通过 ÷ 完成轮次', order: '通过率低的在前' },
  { key: 'p95_latency_ms', label: 'P95 延迟', unit: 'P95 延迟（毫秒）', order: '延迟高的在前' },
  { key: 'attempted_samples', label: '尝试量', unit: '尝试样本（次）', order: '样本多的在前' },
]

export function metricDescriptor(key: ComparisonMetricKey): MetricDescriptor {
  return COMPARISON_METRICS.find((entry) => entry.key === key) ?? COMPARISON_METRICS[0]!
}

/** 服务端给出的原值；null 表示缺测（不是 0）。 */
export function metricValue(summary: ComparisonMetrics, key: ComparisonMetricKey): number | null {
  return summary[key]
}

export function metricState(summary: ComparisonMetrics, key: ComparisonMetricKey): MetricState {
  if (key === 'pass_rate') return summary.pass_rate_state
  if (key === 'p95_latency_ms') return summary.latency_state
  return summary.attempts_state
}

function percentText(rate: number): string {
  const value = Math.round(rate * 1000) / 10
  return `${Number.isInteger(value) ? value.toFixed(0) : value.toFixed(1)}%`
}

/** 缺测显示“—”；真实 0 保留（0%、0 ms 不会出现，0 次会）。 */
export function formatMetric(summary: ComparisonMetrics, key: ComparisonMetricKey): string {
  const value = metricValue(summary, key)
  if (value === null) return '—'
  if (key === 'pass_rate') return percentText(value)
  if (key === 'p95_latency_ms') return `${formatInt(value)} ms`
  return `${formatInt(value)} 次`
}

/** 值的出处：分子分母、样本数，便于对照复算。 */
export function metricSupport(summary: ComparisonMetrics, key: ComparisonMetricKey): string {
  if (summary.rounds === 0) return '暂无记录'
  if (key === 'pass_rate') {
    return summary.completed === 0
      ? '无完成轮次（不计通过率）'
      : `${summary.passed}/${summary.completed} 轮通过`
  }
  if (key === 'p95_latency_ms') {
    return summary.timed_success_samples === 0
      ? '无有计时的成功样本'
      : `${formatInt(summary.timed_success_samples)} 个有计时的成功样本`
  }
  return `${formatInt(summary.rounds)} 轮试测`
}

/** 低样本说明；用服务端返回的阈值，不自己写死。 */
export function lowSampleNote(
  summary: ComparisonMetrics,
  key: ComparisonMetricKey,
  thresholds: ComparisonThresholds,
): string | null {
  if (metricState(summary, key) !== 'low_sample') return null
  if (key === 'pass_rate') {
    return `样本少：完成 ${summary.completed} 轮，不足 ${thresholds.completed_rounds} 轮`
  }
  if (key === 'p95_latency_ms') {
    return `样本少：${summary.timed_success_samples} 个计时样本，不足 ${thresholds.timed_success_samples} 个`
  }
  return null
}

/** 不进通过率分母的轮次，单列说明。 */
export function setAsideNotes(summary: ComparisonMetrics): string[] {
  const notes: string[] = []
  if (summary.insufficient_evidence > 0) notes.push(`${summary.insufficient_evidence} 轮证据不足`)
  if (summary.not_configured > 0) notes.push(`${summary.not_configured} 轮未配置`)
  if (summary.not_applicable > 0) notes.push(`${summary.not_applicable} 轮不适用`)
  if (summary.budget_exhausted > 0) notes.push(`${summary.budget_exhausted} 轮预算耗尽`)
  return notes
}

/** 趋势图纵轴使用的数值：通过率 0–100，其余沿用原值；缺测为 null。 */
export function chartValue(summary: ComparisonMetrics, key: ComparisonMetricKey): number | null {
  const value = metricValue(summary, key)
  if (value === null) return null
  return key === 'pass_rate' ? value * 100 : value
}

/** 取不小于 max 的“整齐”上界（1/2/5 × 10^n），用于趋势图纵轴。 */
export function niceCeiling(max: number): number {
  if (!(max > 0)) return 1
  const exponent = Math.floor(Math.log10(max))
  const base = 10 ** exponent
  const fraction = max / base
  const step = fraction <= 1 ? 1 : fraction <= 2 ? 2 : fraction <= 5 ? 5 : 10
  return step * base
}

export const EXCLUDED_LABELS: Record<string, string> = {
  invalid_identity: '渠道或分组身份无法核验',
  other_model: '其他模型',
  other_source: '其他证据来源',
  other_version: '其他版本口径',
  missing_check: '没有该测项',
  invalid_evidence: '证据结构无效',
}

// ---- 与既有证据抽屉对接 ----

/**
 * 对比接口的逐轮明细不带授权快照，也不带来源与整轮结论字段；
 * 抽屉只读取这里列出的字段。来源取自白名单证据自身，整轮结论取自证据的 outcome。
 */
export interface ComparisonDrawerItem {
  id: number
  job_id: string
  line_id: string
  round: number
  recorded_at: string
  source: Source
  outcome: Outcome
  snapshot: null
  evidence: RoundEvidence
}

export function toDrawerItem(item: ComparisonEvidenceItem): ComparisonDrawerItem {
  return {
    id: item.id,
    job_id: item.job_id,
    line_id: item.line_id,
    round: item.round,
    recorded_at: item.recorded_at,
    source: item.evidence.source,
    outcome: item.evidence.outcome,
    snapshot: null,
    evidence: item.evidence,
  }
}
