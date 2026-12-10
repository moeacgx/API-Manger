import { describe, expect, it, vi } from 'vitest'
import { QualityApiError } from './quality'
import {
  buildComparisonQuery,
  fetchChannelComparison,
  parseChannelComparison,
} from './quality-comparison'
import {
  baseQuery,
  buildResponse,
  cedarScenario,
  drillQuery,
} from './quality-comparison-fixtures'

// 客户端合同：请求只带合同允许的 query；响应必须与请求回显一致、计数可复算，否则整体拒绝。

function respond(status: number, body: unknown) {
  const text = typeof body === 'string' ? body : JSON.stringify(body)
  return vi.fn(async () => new Response(text, { status }))
}

function mutated(mutate: (value: Record<string, any>) => void) {
  const value = JSON.parse(JSON.stringify(buildResponse(cedarScenario(), baseQuery(), drillQuery())))
  mutate(value)
  return value
}

function invalid(value: unknown, drill = drillQuery()) {
  expect(() => parseChannelComparison(value, 'p1', baseQuery(), drill)).toThrowError(QualityApiError)
  try {
    parseChannelComparison(value, 'p1', baseQuery(), drill)
  } catch (error) {
    expect((error as QualityApiError).kind).toBe('invalid_response')
  }
}

describe('buildComparisonQuery', () => {
  it('只带合同里的必填 query，可选项只在指定时出现；没有 expected_model', () => {
    const query = new URLSearchParams(buildComparisonQuery(baseQuery(), drillQuery()))
    expect([...query.keys()].sort()).toEqual(
      [
        'check_kind',
        'check_version',
        'executor_version',
        'from',
        'limit',
        'mapping_version',
        'model',
        'plan_version',
        'sample_bank_version',
        'source',
        'timezone',
        'until',
      ].sort(),
    )
    expect(query.get('model')).toBe('gpt-5.2-sol')
    expect(query.get('plan_version')).toBe('2')
    expect(query.get('timezone')).toBe('Asia/Shanghai')
  })

  it('渠道、未知渠道、日期与分页游标按需出现', () => {
    const channel = new URLSearchParams(
      buildComparisonQuery(baseQuery(), drillQuery({ channelId: 'cedar', date: '2026-12-03', after: 7, limit: 20 })),
    )
    expect(channel.get('channel_id')).toBe('cedar')
    expect(channel.get('date')).toBe('2026-12-03')
    expect(channel.get('after')).toBe('7')
    expect(channel.get('limit')).toBe('20')
    expect(channel.has('unknown_channel')).toBe(false)

    const unknown = new URLSearchParams(buildComparisonQuery(baseQuery(), drillQuery({ unknownChannel: true })))
    expect(unknown.get('unknown_channel')).toBe('true')
    expect(unknown.has('channel_id')).toBe(false)
  })
})

describe('fetchChannelComparison', () => {
  it('同源 GET，不带 Authorization 或凭据，解析为类型化结果', async () => {
    const response = buildResponse(cedarScenario(), baseQuery(), drillQuery())
    const fetchImpl = respond(200, response)
    const result = await fetchChannelComparison('p1', baseQuery(), drillQuery(), { fetchImpl })

    expect(result.contract_version).toBe('channel-comparison-v1')
    expect(result.ranking.pass_rate).toEqual(['cedar', 'riverline'])
    const [url, init] = fetchImpl.mock.calls[0]! as unknown as [string, RequestInit]
    expect(url.startsWith('/api/v1/quality/plans/p1/channel-comparison?')).toBe(true)
    expect(init.method).toBe('GET')
    expect(init.credentials).toBe('same-origin')
    expect(init.cache).toBe('no-store')
    expect(Object.keys(init.headers as Record<string, string>).map((name) => name.toLowerCase())).not.toContain(
      'authorization',
    )
  })

  it('不合法的请求在发出之前就被拒绝：站点 ID、窗口长度、未知渠道与渠道并用', async () => {
    const fetchImpl = respond(200, {})
    const longer = baseQuery({ from: '2026-10-01T00:00:00Z', until: '2026-12-01T00:00:00Z' })
    for (const [base, drill] of [
      [baseQuery(), drillQuery({ channelId: 'bad id with spaces' })],
      [longer, drillQuery()],
      [baseQuery(), drillQuery({ channelId: 'cedar', unknownChannel: true })],
      [baseQuery(), drillQuery({ limit: 101 })],
      [baseQuery(), drillQuery({ date: '12/03' })],
    ] as const) {
      await expect(fetchChannelComparison('p1', base, drill, { fetchImpl })).rejects.toMatchObject({
        kind: 'invalid',
      })
    }
    expect(fetchImpl).not.toHaveBeenCalled()
  })

  it('状态码映射：403 撤权不回显正文、422 带服务端说明、404/401/503 各自独立', async () => {
    const run = (status: number, body: unknown) =>
      fetchChannelComparison('p1', baseQuery(), drillQuery(), { fetchImpl: respond(status, body) }).then(
        () => {
          throw new Error(`HTTP ${status} 应被拒绝`)
        },
        (error: QualityApiError) => error,
      )

    const forbidden = await run(403, { error: { message: '内部细节' } })
    expect(forbidden).toMatchObject({ kind: 'forbidden', status: 403 })
    expect(forbidden.message).not.toContain('内部细节')

    const tooLarge = await run(422, { error: { code: 'invalid_input', message: '候选轮次超过上限' } })
    expect(tooLarge).toMatchObject({ kind: 'invalid', status: 422, message: '候选轮次超过上限' })

    expect(await run(404, {})).toMatchObject({ kind: 'not_found' })
    expect(await run(401, {})).toMatchObject({ kind: 'unauthorized' })
    expect(await run(503, {})).toMatchObject({ kind: 'unavailable' })
    expect(await run(200, 'not json')).toMatchObject({ kind: 'invalid_response' })
  })
})

describe('parseChannelComparison：响应必须自洽', () => {
  it('完整响应通过：日期补齐、指标可复算、排行只含已知渠道', () => {
    const parsed = parseChannelComparison(
      buildResponse(cedarScenario(), baseQuery(), drillQuery()),
      'p1',
      baseQuery(),
      drillQuery(),
    )
    const cedar = parsed.channels.find((channel) => channel.channel_id === 'cedar')!
    expect(cedar.daily).toHaveLength(7)
    const day = cedar.daily.find((entry) => entry.date === '2026-12-03')!
    // 事项里的预览数字：12-03 通过 4、完成 10、另有 1 轮证据不足（不进分母）。
    expect(day.summary).toMatchObject({ passed: 4, completed: 10, insufficient_evidence: 1, pass_rate: 0.4 })
    expect(parsed.channels.find((channel) => channel.channel_id === null)).toBeTruthy()
    expect(parsed.ranking.pass_rate).not.toContain(null)
  })

  it('拒绝：契约版本、请求回显、计数对不上、状态与阈值不符', () => {
    invalid(mutated((v) => { v.contract_version = 'channel-comparison-v2' }))
    invalid(mutated((v) => { v.scope.model = 'other-model' }))
    invalid(mutated((v) => { v.scope.mapping_version = 'map-2' }))
    invalid(mutated((v) => { v.channels[0].summary.completed += 1 }))
    invalid(mutated((v) => { v.channels[0].summary.pass_rate = 0.123 }))
    // cedar 有 32 个计时样本，阈值 20，服务端必须标 ready；标成低样本就与阈值矛盾。
    invalid(mutated((v) => { v.channels[0].summary.latency_state = 'low_sample' }))
    invalid(mutated((v) => { v.coverage.included_rounds += 1 }))
    invalid(mutated((v) => { v.thresholds.completed_rounds = 0 }))
  })

  it('拒绝：日期没有按窗口逐日补齐、排行引用不存在的渠道或未知渠道', () => {
    invalid(mutated((v) => { v.channels[0].daily.pop() }))
    invalid(mutated((v) => { v.channels[0].daily[0].date = '2026-11-29' }))
    invalid(mutated((v) => { v.ranking.pass_rate = ['ghost'] }))
    invalid(mutated((v) => { v.ranking.attempted_samples = [null] }))
    invalid(mutated((v) => { v.ranking.pass_rate = ['cedar', 'cedar'] }))
  })

  it('拒绝：下钻回显与请求不一致，或明细落在所选渠道/日期之外', () => {
    const drill = drillQuery({ channelId: 'cedar', date: '2026-12-03' })
    const good = buildResponse(cedarScenario(), baseQuery(), drill)
    expect(() => parseChannelComparison(good, 'p1', baseQuery(), drill)).not.toThrow()
    // 请求的是 cedar，却返回了未选择的回显。
    invalid(good, drillQuery({ channelId: 'riverline', date: '2026-12-03' }))
    const outside = JSON.parse(JSON.stringify(good))
    outside.evidence.items[0].date = '2026-12-04'
    expect(() => parseChannelComparison(outside, 'p1', baseQuery(), drill)).toThrowError(QualityApiError)
    const otherChannel = JSON.parse(JSON.stringify(good))
    otherChannel.evidence.items[0].channel_id = 'riverline'
    expect(() => parseChannelComparison(otherChannel, 'p1', baseQuery(), drill)).toThrowError(QualityApiError)
  })

  it('拒绝：证据来源或测项版本与口径不符、分页字段自相矛盾', () => {
    const drill = drillQuery({ channelId: 'cedar' })
    const good = buildResponse(cedarScenario(), baseQuery(), drill)
    const wrongSource = JSON.parse(JSON.stringify(good))
    wrongSource.evidence.items[0].evidence.source = 'simulation'
    expect(() => parseChannelComparison(wrongSource, 'p1', baseQuery(), drill)).toThrowError(QualityApiError)
    const wrongVersion = JSON.parse(JSON.stringify(good))
    wrongVersion.evidence.items[0].evidence.checks[0].check_version = '9'
    expect(() => parseChannelComparison(wrongVersion, 'p1', baseQuery(), drill)).toThrowError(QualityApiError)
    const brokenPaging = JSON.parse(JSON.stringify(good))
    brokenPaging.evidence.has_more = true
    expect(() => parseChannelComparison(brokenPaging, 'p1', baseQuery(), drill)).toThrowError(QualityApiError)
    const brokenReturned = JSON.parse(JSON.stringify(good))
    brokenReturned.evidence.returned += 1
    expect(() => parseChannelComparison(brokenReturned, 'p1', baseQuery(), drill)).toThrowError(QualityApiError)
  })
})

// 审查补漏：逐轮证据必须被完整深度解码，且与口径、选择、分组、排行逐项一致。
describe('parseChannelComparison：深度解码逐轮证据与一致性', () => {
  const drill = drillQuery({ channelId: 'cedar' })
  const unknownDrill = drillQuery({ unknownChannel: true })

  function drilled(mutate: (value: Record<string, any>) => void, request = drill) {
    const value = JSON.parse(JSON.stringify(buildResponse(cedarScenario(), baseQuery(), request)))
    mutate(value)
    return value
  }

  function rejects(value: unknown, request = drill) {
    let caught: unknown
    try {
      parseChannelComparison(value, 'p1', baseQuery(), request)
    } catch (error) {
      caught = error
    }
    expect(caught).toBeInstanceOf(QualityApiError)
    expect((caught as QualityApiError).kind).toBe('invalid_response')
  }

  it('审查报告的畸形夹具全部拒绝：plan_version=999、别的模型、缺 binding、缺 samples、覆盖不完整', () => {
    rejects(drilled((v) => { v.evidence.items[0].evidence.plan_version = '999' }))
    rejects(drilled((v) => { v.evidence.items[0].evidence.binding.expected_model = 'other-model' }))
    rejects(drilled((v) => { delete v.evidence.items[0].evidence.binding }))
    rejects(drilled((v) => { delete v.evidence.items[0].evidence.checks[0].samples }))
    rejects(drilled((v) => { v.coverage.complete = false }))
  })

  it('审查报告的畸形夹具：低样本渠道进入通过率榜、其他渠道的分组混进所选渠道', () => {
    // mist 只有 1 轮：通过率为低样本，不能进入通过率榜。
    rejects(drilled((v) => { v.ranking.pass_rate = ['mist', 'cedar', 'riverline'] }))
    // P95 同理：mist 只有 1 个计时样本。
    rejects(drilled((v) => { v.ranking.p95_latency_ms = ['cedar', 'mist'] }))
    // 选了 cedar，却混进 riverline 的分组。
    rejects(drilled((v) => { v.groups[0].channel_id = 'riverline' }))
    rejects(drilled((v) => { v.groups.push({ ...v.groups[0], channel_id: 'riverline' }) }))
    // 选了未知归属，却出现已知渠道的分组。
    rejects(
      drilled((v) => { v.groups[0].channel_id = 'cedar' }, unknownDrill),
      unknownDrill,
    )
    // 没有任何选择时不应带分组或逐轮明细。
    rejects(drilled((v) => { v.groups = [{ channel_id: 'cedar', group_id: 'x', group_name: 'x', summary: v.channels[0].summary }] }, drillQuery()), drillQuery())
  })

  it('分组与逐轮明细对不上渠道汇总时拒绝', () => {
    // 分组轮次之和必须等于所选渠道在所选范围的轮次。
    rejects(drilled((v) => { v.groups.pop() }))
    rejects(drilled((v) => { v.evidence.total += 1 }))
    // 明细所属分组必须出现在分组汇总里。
    rejects(drilled((v) => { v.evidence.items[0].group_id = 'ghost-group'; v.evidence.items[0].evidence.binding.group_id = 'ghost-group'; v.evidence.items[0].binding.group_id = 'ghost-group' }))
  })

  it('逐轮证据与条目、口径逐项一致：binding、线路、来源、各项版本、测项、轮次与时间', () => {
    rejects(drilled((v) => { v.evidence.items[0].evidence.binding.line_id = 'line-other' }))
    rejects(drilled((v) => { v.evidence.items[0].evidence.binding.request_model = 'other-request' }))
    rejects(drilled((v) => { v.evidence.items[0].evidence.binding.mapping_version = 'map-2' }))
    rejects(drilled((v) => { v.evidence.items[0].evidence.plan_key = 'p2' }))
    rejects(drilled((v) => { v.evidence.items[0].evidence.executor_version = 'exec-2' }))
    rejects(drilled((v) => { v.evidence.items[0].evidence.checks[0].sample_bank_version = 'bank-2' }))
    rejects(drilled((v) => { v.evidence.items[0].evidence.checks[0].kind = 'candy' }))
    rejects(drilled((v) => { v.evidence.items[0].reason = 'other_reason' }))
    // 条目日期必须就是记录时间在所选时区的自然日，且落在窗口内。
    rejects(drilled((v) => { v.evidence.items[0].recorded_at = '2026-12-04T10:00:00+08:00' }))
    rejects(drilled((v) => { v.evidence.items[0].recorded_at = '2026-12-09T10:00:00+08:00'; v.evidence.items[0].date = '2026-12-09' }))
  })

  it('每个字段按质量 DTO 校验：缺字段、类型错误、范围错误、统计自相矛盾一律拒绝', () => {
    const sample = (v: Record<string, any>) => v.evidence.items[0].evidence.checks[0].samples[0]
    const check = (v: Record<string, any>) => v.evidence.items[0].evidence.checks[0]
    const round = (v: Record<string, any>) => v.evidence.items[0].evidence
    for (const mutate of [
      (v: Record<string, any>) => { delete check(v).statistics },
      (v: Record<string, any>) => { delete sample(v).sample_id },
      (v: Record<string, any>) => { sample(v).started_at_ms = '1' },
      (v: Record<string, any>) => { sample(v).ended_at_ms = 0 },
      (v: Record<string, any>) => { sample(v).latency_ms = -1 },
      (v: Record<string, any>) => { sample(v).request_attempted = 'yes' },
      (v: Record<string, any>) => { sample(v).http_status = 99 },
      (v: Record<string, any>) => { sample(v).response_sha256 = 'not-a-hash' },
      (v: Record<string, any>) => { sample(v).score = 101 },
      (v: Record<string, any>) => { sample(v).outcome = 'maybe' },
      (v: Record<string, any>) => { check(v).required = 'true' },
      (v: Record<string, any>) => { check(v).reason = '' },
      (v: Record<string, any>) => { check(v).statistics.attempted += 1 },
      (v: Record<string, any>) => { check(v).statistics.successful = check(v).statistics.attempted + 1 },
      (v: Record<string, any>) => { check(v).samples.push({ ...sample(v) }) },
      (v: Record<string, any>) => { round(v).qualifies_for_intake = true },
      (v: Record<string, any>) => { round(v).requests_used = 1.5 },
      (v: Record<string, any>) => { round(v).ended_at_ms = 0 },
      (v: Record<string, any>) => { round(v).outcome = 'unknown' },
      (v: Record<string, any>) => { delete round(v).maximum_duration_ms },
      (v: Record<string, any>) => { round(v).checks = {} },
    ]) {
      rejects(drilled(mutate))
    }
  })

  it('合法响应解码为只含 DTO 字段的新对象：未登记的附加字段不进入界面', () => {
    const value = drilled((v) => {
      v.evidence.items[0].evidence.checks[0].samples[0].artifact = { restricted_reference: 'qa-secret' }
      v.evidence.items[0].evidence.checks[0].samples[0].concurrency_wait_ms = 5
      v.evidence.items[0].evidence.checks[0].statistics.fingerprint = { anything: true }
      v.evidence.items[0].evidence.surprise = 'x'
    })
    const parsed = parseChannelComparison(value, 'p1', baseQuery(), drill)
    const evidence = parsed.evidence.items[0]!.evidence
    expect(evidence).not.toBe(value.evidence.items[0].evidence)
    expect(evidence).not.toHaveProperty('surprise')
    expect(evidence.checks[0]!.samples[0]).not.toHaveProperty('artifact')
    expect(evidence.checks[0]!.samples[0]).not.toHaveProperty('concurrency_wait_ms')
    expect(evidence.checks[0]!.statistics).not.toHaveProperty('fingerprint')
    expect(evidence.plan_version).toBe('2')
    expect(evidence.checks[0]!.samples.length).toBeGreaterThan(0)
  })
})
