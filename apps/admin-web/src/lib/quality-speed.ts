// 输出测速：单样本分类、逐轮汇总与展示文案。
//
// 口径（事项 #200，output_performance v1 / output_speed v1）：
// - 平均速度 = output_tokens × 1000 / request_duration_ms；需有明确计数来源且时长为正。
// - 首字后速度 = post_first_output_tokens × 1000 / (last_text_ms − first_text_ms)；只适用于流式文本，
//   且首末区间可核实（为正）。网络块数从不当作 token。
// - 非流式没有首字；原生图片只有首张预览与最终成图耗时，只返回最终图不冒充首张预览。
// - 汇总按 (mode, output_token_source) 分桶，桶内加权：总 token / 总毫秒；时刻取最近秩 P95。
// - 历史、未测得、失败、缺用量、零时长、不合法都单列，不当 0，也不参与速度或排序；
//   真实的 0 token 照常是 0。

import type {
  CheckKind,
  EvidenceSample,
  OutputPerformance,
  OutputPerformanceMode,
  OutputTokenSource,
} from '@/api/quality'

export interface SpeedRate {
  samples: number
  tokens: number
  duration_ms: number
}

export interface SpeedMoment {
  samples: number
  p95_ms: number | null
}

export interface OutputSpeedBucket {
  mode: OutputPerformanceMode
  output_token_source: OutputTokenSource | null
  request: SpeedRate
  post_first: SpeedRate
  first_text: SpeedMoment
  first_preview: SpeedMoment
  final_image: SpeedMoment
}

export type SpeedExclusion =
  | 'historical'
  | 'missing_usage'
  | 'zero_duration'
  | 'failed'
  | 'not_applicable'
  | 'invalid'

export type OutputSpeedExcluded = Record<SpeedExclusion, number>

export interface OutputSpeed {
  version: 1
  buckets: OutputSpeedBucket[]
  excluded: OutputSpeedExcluded
}

export const SPEED_EXCLUSIONS: readonly SpeedExclusion[] = [
  'historical',
  'missing_usage',
  'zero_duration',
  'failed',
  'not_applicable',
  'invalid',
]

export const SPEED_EXCLUSION_LABELS: Record<SpeedExclusion, string> = {
  historical: '历史记录（测速上线前）',
  missing_usage: '缺输出用量',
  zero_duration: '时长为零',
  failed: '请求失败或超时',
  not_applicable: '未发出或不适用',
  invalid: '测速记录不自洽',
}

export const MODE_LABELS: Record<OutputPerformanceMode, string> = {
  text_stream: '流式文本',
  text_final: '非流式文本',
  image_stream: '流式图片',
  image_final: '仅最终图',
}

export function tokenSourceLabel(source: OutputTokenSource | null): string {
  return source === null ? '无输出用量' : `按 ${source} 计数`
}

export function isTextMode(mode: OutputPerformanceMode): boolean {
  return mode === 'text_stream' || mode === 'text_final'
}

/** 每秒 token：保留一位小数，去掉多余的 .0。零个有效样本或时长不为正时返回 null。 */
export function rateValue(rate: SpeedRate): number | null {
  if (rate.samples === 0 || rate.duration_ms <= 0) return null
  return Math.round((rate.tokens * 1000 * 10) / rate.duration_ms) / 10
}

export function formatTokensPerSecond(value: number): string {
  return `${Number.isInteger(value) ? value : value.toFixed(1)} token/s`
}

// ---- 单样本 ----

export type DimensionState =
  | { state: 'ok'; value: number }
  | { state: 'missing'; reason: string }

export interface SampleSpeedView {
  /** 整次平均不可用时的首要原因；可用时为 null。 */
  exclusion: SpeedExclusion | null
  performance: OutputPerformance | null
  average: DimensionState | null
  postFirst: DimensionState | null
  firstText: DimensionState | null
  firstPreview: DimensionState | null
  finalImage: DimensionState | null
}

function ok(value: number): DimensionState {
  return { state: 'ok', value }
}

function missing(reason: string): DimensionState {
  return { state: 'missing', reason }
}

function requestSucceeded(sample: EvidenceSample, kind: CheckKind): boolean {
  const artwork = kind === 'html_drawing' || kind === 'image_generation'
  const generated = sample.outcome === 'passed' || (
    artwork && sample.outcome === 'insufficient_evidence' && sample.reason === 'manual_review_required'
  )
  return generated && sample.http_status !== null && sample.http_status >= 200 && sample.http_status < 300
}

/** 整次平均的首要排除原因：每个样本只归一类，顺序与服务端 excluded 一致。 */
export function sampleExclusion(sample: EvidenceSample, kind: CheckKind): SpeedExclusion | null {
  if (!sample.request_attempted || sample.outcome === 'not_applicable') return 'not_applicable'
  if (!requestSucceeded(sample, kind)) return 'failed'
  const performance = sample.output_performance
  if (performance === undefined || performance === null) return 'historical'
  if (performance === 'invalid') return 'invalid'
  if (performance.request_duration_ms === null) return 'invalid'
  if (performance.output_tokens === null || performance.output_token_source === null) return 'missing_usage'
  if (performance.request_duration_ms === 0) return 'zero_duration'
  return null
}

/** 可进入分桶的测速：只收成功请求、结构自洽的 v1 记录。 */
function bucketablePerformance(sample: EvidenceSample, kind: CheckKind): OutputPerformance | null {
  if (!sample.request_attempted || !requestSucceeded(sample, kind)) return null
  const performance = sample.output_performance
  return performance && performance !== 'invalid' && performance.request_duration_ms !== null
    ? performance
    : null
}

function postFirstRate(p: OutputPerformance): SpeedRate | null {
  if (p.mode !== 'text_stream') return null
  if (p.first_text_ms === null || p.last_text_ms === null || p.post_first_output_tokens === null) return null
  if (p.output_token_source === null) return null
  const span = p.last_text_ms - p.first_text_ms
  if (span <= 0) return null
  return { samples: 1, tokens: p.post_first_output_tokens, duration_ms: span }
}

export function sampleSpeed(sample: EvidenceSample, kind: CheckKind): SampleSpeedView {
  const exclusion = sampleExclusion(sample, kind)
  const p = bucketablePerformance(sample, kind)
  if (!p) {
    return {
      exclusion,
      performance: null,
      average: null,
      postFirst: null,
      firstText: null,
      firstPreview: null,
      finalImage: null,
    }
  }
  const average =
    exclusion === null
      ? ok(rateValue({ samples: 1, tokens: p.output_tokens!, duration_ms: p.request_duration_ms! })!)
      : missing(SPEED_EXCLUSION_LABELS[exclusion])
  const text = isTextMode(p.mode)
  let postFirst: DimensionState | null = null
  let firstText: DimensionState | null = null
  let firstPreview: DimensionState | null = null
  let finalImage: DimensionState | null = null
  if (p.mode === 'text_stream') {
    firstText = p.first_text_ms === null ? missing('未收到可见输出') : ok(p.first_text_ms)
    const rate = postFirstRate(p)
    postFirst = rate
      ? ok(rateValue(rate)!)
      : missing(
          p.output_token_source === null
            ? '缺输出用量'
            : p.first_text_ms === null
              ? '未收到可见输出'
              : '首字后区间无法核实',
        )
  }
  if (!text) {
    firstPreview =
      p.mode === 'image_stream'
        ? p.first_preview_ms === null
          ? missing('未收到有效预览')
          : ok(p.first_preview_ms)
        : null
    finalImage = p.final_image_ms === null ? missing('未收到最终成图') : ok(p.final_image_ms)
  }
  return {
    exclusion,
    performance: p,
    // 原生图片只有明确返回输出 token 才展示整次平均。
    average: !text && p.output_token_source === null ? null : average,
    postFirst,
    firstText,
    firstPreview,
    finalImage,
  }
}

// ---- 逐轮汇总（一轮内同一测项的全部样本，与服务端 output_speed 同形） ----

function nearestRankP95(values: number[]): number | null {
  if (values.length === 0) return null
  const sorted = [...values].sort((a, b) => a - b)
  return sorted[Math.ceil(0.95 * sorted.length) - 1]!
}

function hasSafeRateTotals(rate: SpeedRate): boolean {
  return Number.isSafeInteger(rate.tokens) && Number.isSafeInteger(rate.duration_ms)
}

export function summarizeSamples(samples: readonly EvidenceSample[], kind: CheckKind): OutputSpeed {
  const excluded: OutputSpeedExcluded = {
    historical: 0,
    missing_usage: 0,
    zero_duration: 0,
    failed: 0,
    not_applicable: 0,
    invalid: 0,
  }
  interface Accumulator {
    bucket: OutputSpeedBucket
    firstText: number[]
    firstPreview: number[]
    finalImage: number[]
  }
  const buckets = new Map<string, Accumulator>()
  for (const sample of samples) {
    const exclusion = sampleExclusion(sample, kind)
    if (exclusion !== null) excluded[exclusion] += 1
    const p = bucketablePerformance(sample, kind)
    if (!p) continue
    const key = `${p.mode}|${p.output_token_source ?? ''}`
    let acc = buckets.get(key)
    if (!acc) {
      acc = {
        bucket: {
          mode: p.mode,
          output_token_source: p.output_token_source,
          request: { samples: 0, tokens: 0, duration_ms: 0 },
          post_first: { samples: 0, tokens: 0, duration_ms: 0 },
          first_text: { samples: 0, p95_ms: null },
          first_preview: { samples: 0, p95_ms: null },
          final_image: { samples: 0, p95_ms: null },
        },
        firstText: [],
        firstPreview: [],
        finalImage: [],
      }
      buckets.set(key, acc)
    }
    if (exclusion === null) {
      acc.bucket.request.samples += 1
      acc.bucket.request.tokens += p.output_tokens!
      acc.bucket.request.duration_ms += p.request_duration_ms!
    }
    const rate = postFirstRate(p)
    if (rate) {
      acc.bucket.post_first.samples += 1
      acc.bucket.post_first.tokens += rate.tokens
      acc.bucket.post_first.duration_ms += rate.duration_ms
    }
    if (p.mode === 'text_stream' && p.first_text_ms !== null) acc.firstText.push(p.first_text_ms)
    if (p.mode === 'image_stream' && p.first_preview_ms !== null) acc.firstPreview.push(p.first_preview_ms)
    if (!isTextMode(p.mode) && p.final_image_ms !== null) acc.finalImage.push(p.final_image_ms)
  }
  const result: OutputSpeedBucket[] = []
  for (const acc of buckets.values()) {
    if (!hasSafeRateTotals(acc.bucket.request)) {
      excluded.invalid += acc.bucket.request.samples
      acc.bucket.request = { samples: 0, tokens: 0, duration_ms: 0 }
    }
    if (!hasSafeRateTotals(acc.bucket.post_first)) {
      acc.bucket.post_first = { samples: 0, tokens: 0, duration_ms: 0 }
    }
    acc.bucket.first_text = { samples: acc.firstText.length, p95_ms: nearestRankP95(acc.firstText) }
    acc.bucket.first_preview = { samples: acc.firstPreview.length, p95_ms: nearestRankP95(acc.firstPreview) }
    acc.bucket.final_image = { samples: acc.finalImage.length, p95_ms: nearestRankP95(acc.finalImage) }
    result.push(acc.bucket)
  }
  result.sort(compareBuckets)
  return { version: 1, buckets: result, excluded }
}

const MODE_ORDER: readonly OutputPerformanceMode[] = ['text_stream', 'text_final', 'image_stream', 'image_final']
const SOURCE_ORDER: readonly (OutputTokenSource | null)[] = ['completion_tokens', 'output_tokens', null]

/** 口径的固定顺序：流式文本优先，其次非流式文本、流式图片、仅最终图；同模式按计数来源，无用量最后。 */
export function compareBuckets(
  a: Pick<OutputSpeedBucket, 'mode' | 'output_token_source'>,
  b: Pick<OutputSpeedBucket, 'mode' | 'output_token_source'>,
): number {
  return (
    MODE_ORDER.indexOf(a.mode) - MODE_ORDER.indexOf(b.mode) ||
    SOURCE_ORDER.indexOf(a.output_token_source) - SOURCE_ORDER.indexOf(b.output_token_source)
  )
}

export function bucketKey(bucket: Pick<OutputSpeedBucket, 'mode' | 'output_token_source'>): string {
  return `${bucket.mode}|${bucket.output_token_source ?? ''}`
}

export function bucketLabel(bucket: Pick<OutputSpeedBucket, 'mode' | 'output_token_source'>): string {
  return `${MODE_LABELS[bucket.mode]} · ${tokenSourceLabel(bucket.output_token_source)}`
}

export function excludedTotal(excluded: OutputSpeedExcluded): number {
  return SPEED_EXCLUSIONS.reduce((sum, key) => sum + excluded[key], 0)
}
