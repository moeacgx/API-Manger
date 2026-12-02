import {
  isVisibleEvidence,
  type CheckKind,
  type EvidenceItem,
  type Outcome,
  type Source,
  type VisibleEvidenceItem,
} from '@/api/quality'

// 证据趋势：只用当前查询已经加载的分页数据计算，绝不声称是完整聚合。
//
// 口径分两类，避免分母混用：
// - 轮次桶：一轮一条证据，分母是轮数；请求数取该轮的 requests_used。
// - 测项桶：每个测项有自己的样本集，分母是该测项的 attempted；
//   不把可用性、糖果、缓存的样本相加，否则同一请求会被重复计数。
//
// 缺失的统计保持 null，界面显示“—”，不补 0。

export type Granularity = 'hour' | 'day'

export interface RoundBucket {
  key: string
  startMs: number
  label: string
  source: Source
  rounds: number
  passed: number
  failed: number
  other: number
  requests: number
}

export interface CheckBucket {
  key: string
  startMs: number
  label: string
  source: Source
  kind: CheckKind
  attempted: number
  successful: number
  cacheFields: number
  cacheHits: number
  observationMs: number
  p50: number | null
  p95: number | null
  minimum: number | null
  maximum: number | null
}

export interface SourceTotals {
  source: Source
  rounds: number
  passed: number
  failed: number
  other: number
  requests: number
}

export interface EvidenceTrend {
  granularity: Granularity
  roundBuckets: RoundBucket[]
  checkBuckets: CheckBucket[]
  totals: SourceTotals[]
  /** 参与统计的证据条数（时间无法识别的不计入）。 */
  used: number
  /** recorded_at 无法解析的条数；界面要显式说明这些没有计入。 */
  invalid: number
  /**
   * 后端对越界历史回执返回的“无可展示证据”行数。它们没有来源与证据，
   * 不进入任何桶、合计或分母，也不能被当成 0 次请求。
   */
  hidden: number
  sources: Source[]
  startMs: number | null
  endMs: number | null
}

const SOURCE_ORDER: readonly Source[] = ['authorized_trial', 'protocol_fixture', 'simulation']

const KIND_ORDER: readonly CheckKind[] = [
  'availability',
  'candy',
  'cache_stability',
  'model_authenticity',
  'veridrop',
  'html_drawing',
  'image_generation',
]

function pad2(value: number): string {
  return String(value).padStart(2, '0')
}

function startOf(ms: number, granularity: Granularity): number {
  const date = new Date(ms)
  if (granularity === 'hour') {
    return new Date(
      date.getFullYear(),
      date.getMonth(),
      date.getDate(),
      date.getHours(),
    ).getTime()
  }
  return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime()
}

function bucketLabel(ms: number, granularity: Granularity): string {
  const date = new Date(ms)
  if (granularity === 'hour') {
    return `${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:00`
  }
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`
}

/** 最近秩百分位；样本为空返回 null，不造一个 0。 */
export function percentile(values: readonly number[], p: number): number | null {
  if (values.length === 0) return null
  const sorted = [...values].sort((a, b) => a - b)
  const rank = Math.ceil((p / 100) * sorted.length)
  const index = Math.min(sorted.length - 1, Math.max(0, rank - 1))
  return sorted[index] ?? null
}

function sourceRank(source: Source): number {
  const index = SOURCE_ORDER.indexOf(source)
  return index === -1 ? SOURCE_ORDER.length : index
}

function kindRank(kind: CheckKind): number {
  const index = KIND_ORDER.indexOf(kind)
  return index === -1 ? KIND_ORDER.length : index
}

function isPassed(outcome: Outcome): boolean {
  return outcome === 'passed'
}

function isFailed(outcome: Outcome): boolean {
  return outcome === 'failed'
}

interface CheckAccumulator extends CheckBucket {
  latencies: number[]
}

const EMPTY_TREND: Omit<EvidenceTrend, 'invalid' | 'hidden'> = {
  granularity: 'day',
  roundBuckets: [],
  checkBuckets: [],
  totals: [],
  used: 0,
  sources: [],
  startMs: null,
  endMs: null,
}

export function trendFromEvidence(items: readonly EvidenceItem[]): EvidenceTrend {
  const parsed: { item: VisibleEvidenceItem; ms: number }[] = []
  let invalid = 0
  let hidden = 0
  for (const item of items) {
    if (!isVisibleEvidence(item)) {
      hidden += 1
      continue
    }
    const ms = Date.parse(item.recorded_at)
    if (Number.isNaN(ms)) {
      invalid += 1
      continue
    }
    parsed.push({ item, ms })
  }

  if (parsed.length === 0) return { ...EMPTY_TREND, invalid, hidden }

  const times = parsed.map((entry) => entry.ms)
  const startMs = Math.min(...times)
  const endMs = Math.max(...times)
  const granularity: Granularity = endMs - startMs <= 48 * 60 * 60 * 1000 ? 'hour' : 'day'

  const rounds = new Map<string, RoundBucket>()
  const checks = new Map<string, CheckAccumulator>()
  const totals = new Map<Source, SourceTotals>()

  for (const { item, ms } of parsed) {
    const bucketMs = startOf(ms, granularity)
    const label = bucketLabel(bucketMs, granularity)
    const requests = Number.isFinite(item.evidence.requests_used)
      ? item.evidence.requests_used
      : 0

    const roundKey = `${bucketMs}|${item.source}`
    const round = rounds.get(roundKey) ?? {
      key: roundKey,
      startMs: bucketMs,
      label,
      source: item.source,
      rounds: 0,
      passed: 0,
      failed: 0,
      other: 0,
      requests: 0,
    }
    round.rounds += 1
    if (isPassed(item.outcome)) round.passed += 1
    else if (isFailed(item.outcome)) round.failed += 1
    else round.other += 1
    round.requests += requests
    rounds.set(roundKey, round)

    const sourceTotal = totals.get(item.source) ?? {
      source: item.source,
      rounds: 0,
      passed: 0,
      failed: 0,
      other: 0,
      requests: 0,
    }
    sourceTotal.rounds += 1
    if (isPassed(item.outcome)) sourceTotal.passed += 1
    else if (isFailed(item.outcome)) sourceTotal.failed += 1
    else sourceTotal.other += 1
    sourceTotal.requests += requests
    totals.set(item.source, sourceTotal)

    for (const check of item.evidence.checks ?? []) {
      const checkKey = `${bucketMs}|${item.source}|${check.kind}`
      const latencies = (check.samples ?? [])
        .map((sample) => sample.latency_ms)
        .filter((value): value is number => typeof value === 'number' && Number.isFinite(value))

      const existing = checks.get(checkKey)
      if (existing) {
        existing.attempted += check.statistics?.attempted ?? 0
        existing.successful += check.statistics?.successful ?? 0
        existing.cacheFields += check.statistics?.cache_fields_present ?? 0
        existing.cacheHits += check.statistics?.cache_hits ?? 0
        existing.observationMs += check.statistics?.observation_ms ?? 0
        existing.latencies.push(...latencies)
        existing.p50 = percentile(existing.latencies, 50)
        existing.p95 = percentile(existing.latencies, 95)
        existing.minimum = existing.latencies.length
          ? Math.min(...existing.latencies)
          : null
        existing.maximum = existing.latencies.length
          ? Math.max(...existing.latencies)
          : null
        continue
      }

      checks.set(checkKey, {
        key: checkKey,
        startMs: bucketMs,
        label,
        source: item.source,
        kind: check.kind,
        attempted: check.statistics?.attempted ?? 0,
        successful: check.statistics?.successful ?? 0,
        cacheFields: check.statistics?.cache_fields_present ?? 0,
        cacheHits: check.statistics?.cache_hits ?? 0,
        observationMs: check.statistics?.observation_ms ?? 0,
        latencies,
        p50: percentile(latencies, 50),
        p95: percentile(latencies, 95),
        minimum: latencies.length ? Math.min(...latencies) : null,
        maximum: latencies.length ? Math.max(...latencies) : null,
      })
    }
  }

  return {
    granularity,
    roundBuckets: [...rounds.values()].sort(
      (a, b) => a.startMs - b.startMs || sourceRank(a.source) - sourceRank(b.source),
    ),
    checkBuckets: [...checks.values()]
      .sort(
        (a, b) =>
          a.startMs - b.startMs ||
          sourceRank(a.source) - sourceRank(b.source) ||
          kindRank(a.kind) - kindRank(b.kind),
      )
      .map(({ latencies: _latencies, ...bucket }) => bucket),
    totals: [...totals.values()].sort((a, b) => sourceRank(a.source) - sourceRank(b.source)),
    used: parsed.length,
    invalid,
    hidden,
    sources: [...new Set(parsed.map((entry) => entry.item.source))].sort(
      (a, b) => sourceRank(a) - sourceRank(b),
    ),
    startMs,
    endMs,
  }
}

/** 图表纵轴上限：没有轮次也至少为 1，避免除零；真实 0 仍显示 0。 */
export function chartMaximum(trend: EvidenceTrend): number {
  return Math.max(1, ...trend.roundBuckets.map((bucket) => bucket.rounds))
}
