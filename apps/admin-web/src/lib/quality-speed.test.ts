import { describe, expect, it } from 'vitest'
import type { EvidenceSample, OutputPerformance } from '@/api/quality'
import {
  formatTokensPerSecond,
  rateValue,
  sampleExclusion as exclusionForCheck,
  sampleSpeed as speedForCheck,
  summarizeSamples as summarizeForCheck,
} from './quality-speed'

const sampleExclusion = (input: EvidenceSample) => exclusionForCheck(input, 'availability')
const sampleSpeed = (input: EvidenceSample) => speedForCheck(input, 'availability')
const summarizeSamples = (samples: readonly EvidenceSample[]) => summarizeForCheck(samples, 'availability')

// 测速口径的闭环：合成样本只用于验证计算规则，不代表任何真实供应商成绩。

function perf(partial: Partial<OutputPerformance> = {}): OutputPerformance {
  return {
    version: 1,
    mode: 'text_stream',
    output_tokens: 120,
    output_token_source: 'completion_tokens',
    request_duration_ms: 3000,
    first_text_ms: 1000,
    last_text_ms: 3000,
    post_first_output_tokens: 119,
    first_preview_ms: null,
    final_image_ms: null,
    ...partial,
  }
}

function sample(
  performance: OutputPerformance | null | 'invalid' | undefined,
  partial: Partial<EvidenceSample> = {},
): EvidenceSample {
  const base: EvidenceSample = {
    sample_id: 's1',
    started_at_ms: 0,
    ended_at_ms: 3000,
    latency_ms: 3000,
    request_attempted: true,
    request_started_at_ms: 0,
    request_ended_at_ms: 3000,
    outcome: 'passed',
    reason: 'ok',
    http_status: 200,
    response_sha256: null,
    cached_tokens: null,
    prompt_tokens: 12,
    score: null,
    ...partial,
  }
  if (performance !== undefined) base.output_performance = performance
  return base
}

describe('rateValue / formatTokensPerSecond', () => {
  it('120 token / 3000 ms = 40 token/s', () => {
    expect(rateValue({ samples: 1, tokens: 120, duration_ms: 3000 })).toBe(40)
    expect(formatTokensPerSecond(40)).toBe('40 token/s')
  })
  it('首字后 119 token / 2000 ms = 59.5 token/s', () => {
    expect(rateValue({ samples: 1, tokens: 119, duration_ms: 2000 })).toBe(59.5)
    expect(formatTokensPerSecond(59.5)).toBe('59.5 token/s')
  })
  it('零个有效样本或零时长没有速率，不是 0', () => {
    expect(rateValue({ samples: 0, tokens: 0, duration_ms: 0 })).toBeNull()
    expect(rateValue({ samples: 1, tokens: 5, duration_ms: 0 })).toBeNull()
  })
})

describe('sampleSpeed：单样本', () => {
  it('流式文本：平均 40、首字后 59.5、首字等待 1 秒', () => {
    const view = sampleSpeed(sample(perf()))
    expect(view.exclusion).toBeNull()
    expect(view.average).toEqual({ state: 'ok', value: 40 })
    expect(view.postFirst).toEqual({ state: 'ok', value: 59.5 })
    expect(view.firstText).toEqual({ state: 'ok', value: 1000 })
    expect(view.firstPreview).toBeNull()
    expect(view.finalImage).toBeNull()
  })

  it('有首字但首末同刻：首字照常显示，首字后速度写明区间无法核实', () => {
    const view = sampleSpeed(sample(perf({ first_text_ms: 2000, last_text_ms: 2000, post_first_output_tokens: 0 })))
    expect(view.firstText).toEqual({ state: 'ok', value: 2000 })
    expect(view.postFirst).toEqual({ state: 'missing', reason: '首字后区间无法核实' })
    expect(view.average).toEqual({ state: 'ok', value: 40 })
  })

  it('有首字但没有末字时刻：不推算首字后速度', () => {
    const view = sampleSpeed(sample(perf({ last_text_ms: null, post_first_output_tokens: null })))
    expect(view.postFirst?.state).toBe('missing')
  })

  it('非流式文本没有首字，也没有首字后速度', () => {
    const view = sampleSpeed(sample(perf({ mode: 'text_final', first_text_ms: null, last_text_ms: null, post_first_output_tokens: null })))
    expect(view.firstText).toBeNull()
    expect(view.postFirst).toBeNull()
    expect(view.average).toEqual({ state: 'ok', value: 40 })
  })

  it('流式图片：首张预览与最终成图；没有输出 token 时不显示整次平均', () => {
    const view = sampleSpeed(
      sample(
        perf({
          mode: 'image_stream',
          output_tokens: null,
          output_token_source: null,
          first_text_ms: null,
          last_text_ms: null,
          post_first_output_tokens: null,
          first_preview_ms: 1800,
          final_image_ms: 6400,
          request_duration_ms: 6500,
        }),
      ),
    )
    expect(view.firstPreview).toEqual({ state: 'ok', value: 1800 })
    expect(view.finalImage).toEqual({ state: 'ok', value: 6400 })
    expect(view.average).toBeNull()
    expect(view.exclusion).toBe('missing_usage')
  })

  it('只返回最终图：不冒充首张预览', () => {
    const view = sampleSpeed(
      sample(
        perf({
          mode: 'image_final',
          output_tokens: null,
          output_token_source: null,
          first_text_ms: null,
          last_text_ms: null,
          post_first_output_tokens: null,
          final_image_ms: 7000,
          request_duration_ms: 7000,
        }),
      ),
    )
    expect(view.firstPreview).toBeNull()
    expect(view.finalImage).toEqual({ state: 'ok', value: 7000 })
  })

  it('图片明确返回输出 token 时才展示整次平均', () => {
    const view = sampleSpeed(
      sample(
        perf({
          mode: 'image_final',
          output_tokens: 1000,
          output_token_source: 'output_tokens',
          first_text_ms: null,
          last_text_ms: null,
          post_first_output_tokens: null,
          final_image_ms: 5000,
          request_duration_ms: 5000,
        }),
      ),
    )
    expect(view.average).toEqual({ state: 'ok', value: 200 })
  })

  it('文本缺输出用量：整次平均与首字后都写明缺用量，首字仍可见', () => {
    const view = sampleSpeed(sample(perf({ output_tokens: null, output_token_source: null })))
    expect(view.exclusion).toBe('missing_usage')
    expect(view.average).toEqual({ state: 'missing', reason: '缺输出用量' })
    expect(view.postFirst).toEqual({ state: 'missing', reason: '缺输出用量' })
    expect(view.firstText).toEqual({ state: 'ok', value: 1000 })
  })

  it('真实的 0 token 是 0 token/s，不是未测得', () => {
    const view = sampleSpeed(sample(perf({ output_tokens: 0, post_first_output_tokens: 0 })))
    expect(view.exclusion).toBeNull()
    expect(view.average).toEqual({ state: 'ok', value: 0 })
  })

  it.each([
    ['旧记录（缺字段）', sample(undefined), 'historical'],
    ['超时失败', sample(perf(), { latency_ms: null, outcome: 'failed', http_status: null }), 'failed'],
    ['未发出', sample(perf(), { request_attempted: false, latency_ms: null }), 'not_applicable'],
    ['不合法', sample('invalid'), 'invalid'],
    ['空测速记录', sample(null), 'historical'],
    ['零时长', sample(perf({ request_duration_ms: 0, first_text_ms: 0, last_text_ms: 0 })), 'zero_duration'],
  ] as const)('%s：不显示任何速度维度，只给首要原因', (_name, input, reason) => {
    expect(sampleExclusion(input)).toBe(reason)
    if (reason !== 'zero_duration') {
      const view = sampleSpeed(input)
      expect(view.average).toBeNull()
      expect(view.postFirst).toBeNull()
      expect(view.firstText).toBeNull()
    }
  })

  it('超时失败即使带着测速记录也不进入任何维度', () => {
    const view = sampleSpeed(sample(perf(), { latency_ms: null, outcome: 'failed' }))
    expect(view.performance).toBeNull()
  })

  it('缺请求时长使测速记录无效，不让无法校验的时刻进入分桶', () => {
    const view = sampleSpeed(sample(perf({
      request_duration_ms: null, output_tokens: null, output_token_source: null, post_first_output_tokens: null,
    })))
    expect(view.exclusion).toBe('invalid')
    expect(view.average).toBeNull()
    expect(view.firstText).toBeNull()
  })

  it('人工复核仅在绘画测项且上游成功时纳入测速', () => {
    const artwork = sample(perf(), {
      outcome: 'insufficient_evidence', reason: 'manual_review_required', latency_ms: null,
    })
    expect(speedForCheck(artwork, 'html_drawing').firstText).toEqual({ state: 'ok', value: 1000 })
    expect(exclusionForCheck(artwork, 'availability')).toBe('failed')
    expect(exclusionForCheck({ ...artwork, reason: 'artifact_store_unavailable' }, 'html_drawing')).toBe('failed')
    expect(exclusionForCheck({ ...artwork, http_status: 500 }, 'html_drawing')).toBe('failed')
  })
})

describe('summarizeSamples：逐轮汇总', () => {
  it('同桶加权：40 与 60 token/s 的两个样本 = 总 180 token / 4000 ms = 45，不是算术平均 50', () => {
    const summary = summarizeSamples([
      sample(perf()),
      sample(perf({ output_tokens: 60, request_duration_ms: 1000, first_text_ms: 200, last_text_ms: 1000, post_first_output_tokens: 59 }), {
        sample_id: 's2',
      }),
    ])
    expect(summary.buckets).toHaveLength(1)
    const bucket = summary.buckets[0]!
    expect(bucket.request).toEqual({ samples: 2, tokens: 180, duration_ms: 4000 })
    expect(rateValue(bucket.request)).toBe(45)
    expect(bucket.post_first).toEqual({ samples: 2, tokens: 178, duration_ms: 2800 })
    expect(bucket.first_text).toEqual({ samples: 2, p95_ms: 1000 })
  })

  it('不混流式、非流式与计数来源：各自成桶', () => {
    const summary = summarizeSamples([
      sample(perf()),
      sample(perf({ output_token_source: 'output_tokens' }), { sample_id: 's2' }),
      sample(perf({ mode: 'text_final', first_text_ms: null, last_text_ms: null, post_first_output_tokens: null }), {
        sample_id: 's3',
      }),
    ])
    // 固定顺序：流式文本优先（同模式按计数来源），其次非流式文本。
    expect(summary.buckets.map((bucket) => `${bucket.mode}|${bucket.output_token_source}`)).toEqual([
      'text_stream|completion_tokens',
      'text_stream|output_tokens',
      'text_final|completion_tokens',
    ])
  })

  it('历史、失败、缺用量、不合法都计入 excluded，不当 0，也不进速率', () => {
    const summary = summarizeSamples([
      sample(perf()),
      sample(undefined, { sample_id: 'old' }),
      sample(perf(), { sample_id: 'timeout', latency_ms: null, outcome: 'failed' }),
      sample(perf({ output_tokens: null, output_token_source: null }), { sample_id: 'nousage' }),
      sample('invalid', { sample_id: 'bad' }),
    ])
    expect(summary.excluded).toEqual({
      historical: 1,
      missing_usage: 1,
      zero_duration: 0,
      failed: 1,
      not_applicable: 0,
      invalid: 1,
    })
    const counted = summary.buckets.find((bucket) => bucket.output_token_source === 'completion_tokens')!
    expect(counted.request).toEqual({ samples: 1, tokens: 120, duration_ms: 3000 })
    // 缺用量的样本单独成桶：只有时刻，没有速率。
    const noUsage = summary.buckets.find((bucket) => bucket.output_token_source === null)!
    expect(noUsage.request.samples).toBe(0)
    expect(noUsage.first_text).toEqual({ samples: 1, p95_ms: 1000 })
  })

  it('首字时刻取最近秩 P95', () => {
    const samples = Array.from({ length: 20 }, (_, index) =>
      sample(perf({ first_text_ms: (index + 1) * 100, last_text_ms: 3000 }), { sample_id: `s${index}` }),
    )
    // ceil(0.95 × 20) = 19 → 第 19 个值 1900。
    expect(summarizeSamples(samples).buckets[0]!.first_text).toEqual({ samples: 20, p95_ms: 1900 })
  })
})
