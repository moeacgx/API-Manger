import { describe, expect, it } from 'vitest'
import { QualityApiError } from './quality'
import { parseChannelComparison } from './quality-comparison'
import { baseQuery, buildResponse, cedarScenario, drillQuery } from './quality-comparison-fixtures'
import { parseOutputPerformance } from './quality-round-evidence'

// 测速合同（output_performance v1 / output_speed v1）的前端解码闭环。
// 合成数据只验证解码与自洽规则，不代表真实供应商成绩。

const drill = drillQuery({ channelId: 'cedar' })

function response(mutate: (value: Record<string, any>) => void = () => {}) {
  const value = JSON.parse(JSON.stringify(buildResponse(cedarScenario(), baseQuery(), drill)))
  mutate(value)
  return value
}

function parse(value: unknown) {
  return parseChannelComparison(value, 'p1', baseQuery(), drill)
}

function rejects(value: unknown) {
  let caught: unknown
  try {
    parse(value)
  } catch (error) {
    caught = error
  }
  expect(caught).toBeInstanceOf(QualityApiError)
  expect((caught as QualityApiError).kind).toBe('invalid_response')
}

const firstSample = (v: Record<string, any>) => v.evidence.items[0].evidence.checks[0].samples[0]

function performance(partial: Record<string, unknown> = {}) {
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

function speed(partial: Record<string, unknown> = {}) {
  return {
    version: 1,
    buckets: [
      {
        mode: 'text_stream',
        output_token_source: 'completion_tokens',
        request: { samples: 2, tokens: 180, duration_ms: 4000 },
        post_first: { samples: 2, tokens: 178, duration_ms: 2800 },
        first_text: { samples: 2, p95_ms: 1000 },
        first_preview: { samples: 0, p95_ms: null },
        final_image: { samples: 0, p95_ms: null },
      },
    ],
    excluded: { historical: 1, missing_usage: 0, zero_duration: 0, failed: 1, not_applicable: 0, invalid: 0 },
    ...partial,
  }
}

describe('parseOutputPerformance：单样本', () => {
  it('v1 记录按字段重建，未知附加字段不进入界面', () => {
    const parsed = parseOutputPerformance({ ...performance(), raw_chunks: 37 })
    expect(parsed).toEqual(performance())
    expect(parsed).not.toHaveProperty('raw_chunks')
  })

  it('null 表示未测得', () => {
    expect(parseOutputPerformance(null)).toBeNull()
  })

  it.each([
    ['未知版本', performance({ version: 2 })],
    ['未知模式', performance({ mode: 'audio' })],
    ['未知计数来源', performance({ output_token_source: 'chunks' })],
    ['负数', performance({ output_tokens: -1 })],
    ['小数', performance({ request_duration_ms: 1.5 })],
    ['字符串数字', performance({ first_text_ms: '1000' })],
    ['有计数无来源', performance({ output_token_source: null })],
    ['有来源无计数', performance({ output_tokens: null })],
    ['首字后多于总输出', performance({ post_first_output_tokens: 121 })],
    ['末字早于首字', performance({ first_text_ms: 2000, last_text_ms: 1000 })],
    ['成图早于首张预览', performance({ mode: 'image_stream', first_preview_ms: 3000, final_image_ms: 2000 })],
    ['时刻晚于请求结束', performance({ last_text_ms: 3001 })],
    ['不是对象', [1, 2]],
  ])('%s：只把这个样本记为不合法', (_name, value) => {
    expect(parseOutputPerformance(value)).toBe('invalid')
  })
})

describe('逐轮证据：output_performance 进入解码结果', () => {
  it('有记录时保留；同一响应其他字段照常', () => {
    const parsed = parse(response((v) => { firstSample(v).output_performance = performance() }))
    expect(parsed.evidence.items[0]!.evidence.checks[0]!.samples[0]!.output_performance).toEqual(performance())
  })

  it('旧记录没有这个键：解码后也没有，表示历史而不是 0', () => {
    const parsed = parse(response())
    expect(parsed.evidence.items[0]!.evidence.checks[0]!.samples[0]).not.toHaveProperty('output_performance')
  })

  it('单个样本测速不自洽不拒绝整份响应，也不影响通过率等既有指标', () => {
    const good = parse(response())
    const parsed = parse(
      response((v) => { firstSample(v).output_performance = performance({ first_text_ms: 2500, last_text_ms: 2000 }) }),
    )
    expect(parsed.evidence.items[0]!.evidence.checks[0]!.samples[0]!.output_performance).toBe('invalid')
    expect(parsed.channels.map((channel) => channel.summary.pass_rate)).toEqual(
      good.channels.map((channel) => channel.summary.pass_rate),
    )
  })
})

describe('渠道比较：output_speed 汇总', () => {
  it('渠道、每日、分组与单条明细的汇总都可带 output_speed，原样解码', () => {
    const parsed = parse(
      response((v) => {
        v.channels[0].summary.output_speed = speed()
        v.channels[0].daily[0].summary.output_speed = speed()
        v.groups[0].summary.output_speed = speed()
        v.evidence.items[0].summary.output_speed = speed()
      }),
    )
    expect(parsed.channels[0]!.summary.output_speed).toEqual(speed())
    expect(parsed.channels[0]!.daily[0]!.summary.output_speed).toEqual(speed())
    expect(parsed.groups[0]!.summary.output_speed).toEqual(speed())
    expect(parsed.evidence.items[0]!.summary.output_speed).toEqual(speed())
  })

  it('旧响应没有 output_speed：保持缺失；null 表示服务端明确未测', () => {
    const old = parse(response())
    expect(old.channels[0]!.summary).not.toHaveProperty('output_speed')
    const unmeasured = parse(response((v) => { v.channels[0].summary.output_speed = null }))
    expect(unmeasured.channels[0]!.summary.output_speed).toBeNull()
  })

  it('没有输出用量的图片桶：只有成图与预览时刻，不带速率', () => {
    const parsed = parse(
      response((v) => {
        v.channels[0].summary.output_speed = speed({
          buckets: [
            {
              mode: 'image_stream',
              output_token_source: null,
              request: { samples: 0, tokens: 0, duration_ms: 0 },
              post_first: { samples: 0, tokens: 0, duration_ms: 0 },
              first_text: { samples: 0, p95_ms: null },
              first_preview: { samples: 3, p95_ms: 1800 },
              final_image: { samples: 3, p95_ms: 6400 },
            },
          ],
        })
      }),
    )
    expect(parsed.channels[0]!.summary.output_speed!.buckets[0]!.final_image).toEqual({ samples: 3, p95_ms: 6400 })
  })

  const bucket = (v: Record<string, any>) => v.channels[0].summary.output_speed.buckets[0]
  const withSpeed = (mutate: (v: Record<string, any>) => void) =>
    response((v) => {
      v.channels[0].summary.output_speed = speed()
      mutate(v)
    })

  it.each([
    ['未知版本', (v: any) => { v.channels[0].summary.output_speed.version = 2 }],
    ['零样本却有 token', (v: any) => { bucket(v).request = { samples: 0, tokens: 5, duration_ms: 0 } }],
    ['有样本但总时长为零', (v: any) => { bucket(v).request = { samples: 1, tokens: 5, duration_ms: 0 } }],
    ['无来源却有速率', (v: any) => { bucket(v).output_token_source = null }],
    ['非流式却有首字', (v: any) => { bucket(v).mode = 'text_final' }],
    ['文本却有成图', (v: any) => { bucket(v).final_image = { samples: 1, p95_ms: 10 } }],
    ['有样本 P95 却为空', (v: any) => { bucket(v).first_text = { samples: 2, p95_ms: null } }],
    ['无样本 P95 却有值（把缺数当 0）', (v: any) => { bucket(v).first_preview = { samples: 0, p95_ms: 0 } }],
    ['重复的桶', (v: any) => { v.channels[0].summary.output_speed.buckets.push({ ...bucket(v) }) }],
    ['excluded 缺字段', (v: any) => { delete v.channels[0].summary.output_speed.excluded.historical }],
    ['计数为负', (v: any) => { bucket(v).request.tokens = -1 }],
  ])('%s：整份响应按 invalid_response 拒绝', (_name, mutate) => {
    rejects(withSpeed(mutate))
  })
})
