import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  fetchDetail,
  fetchHome,
  fetchTargets,
  FinanceApiError,
  parseDetail,
  parseHome,
  parseTargetPage,
} from '@/api/finance'
import { onSessionUnauthorized, rotateSessionEpoch, sessionEpoch } from '@/api/session-guard'
import {
  choice,
  completeDetail,
  ev,
  homePayload,
  insufficientDetail,
  noRecordsDetail,
  report,
  requestResult,
  targetPage,
  total,
  trafficView,
  type Json,
} from '@/components/finance/finance-fixtures'

// 契约来自后端固定提交 21b6815 的 finance_http.rs / home.rs / model.rs，
// 以及同 SHA 合成 HTTP 用例（登录 Cookie 后的同源 GET）。

function json(status: number, body: unknown, headers: Record<string, string> = {}): Response {
  return new Response(typeof body === 'string' ? body : JSON.stringify(body), {
    status,
    headers: { 'content-type': 'application/json', ...headers },
  })
}

function fetchMock(response: Response | (() => Promise<Response>)) {
  return vi.fn().mockImplementation(() =>
    typeof response === 'function' ? response() : Promise.resolve(response.clone()),
  ) as unknown as typeof fetch & ReturnType<typeof vi.fn>
}

function lastCall(mock: ReturnType<typeof vi.fn>): { url: string; init: RequestInit } {
  const [url, init] = mock.mock.calls.at(-1) as [string, RequestInit]
  return { url, init }
}

afterEach(() => {
  rotateSessionEpoch()
})

describe('请求形状：同源 Cookie GET，只读', () => {
  it('目标列表：无参数、带 limit、不带 Authorization，且是 GET + same-origin + no-store', async () => {
    const mock = fetchMock(json(200, targetPage(['a'])))
    await fetchTargets({}, { fetchImpl: mock })
    expect(lastCall(mock).url).toBe('/api/v1/finance/targets')
    const { init } = lastCall(mock)
    expect(init.method).toBe('GET')
    expect(init.credentials).toBe('same-origin')
    expect(init.cache).toBe('no-store')
    expect(init.body).toBeUndefined()
    expect(Object.keys((init.headers ?? {}) as Record<string, string>).map((k) => k.toLowerCase())).not.toContain(
      'authorization',
    )

    await fetchTargets({ limit: 20 }, { fetchImpl: mock })
    expect(lastCall(mock).url).toBe('/api/v1/finance/targets?limit=20')
  })

  it('不透明游标原样发送、只编码一次：回读等于原值，且没有二次编码', async () => {
    const mock = fetchMock(json(200, targetPage([])))
    for (const cursor of ['v2:6162:3', 'v2:-:7', 'v1:6162', 'v2:61%3A62:1', 'weird value/+&=#?']) {
      await fetchTargets({ limit: 1, cursor }, { fetchImpl: mock })
      const { url } = lastCall(mock)
      const parsed = new URL(url, 'https://localhost')
      expect(parsed.searchParams.get('cursor')).toBe(cursor)
      // 原始查询串里只出现一层百分号编码：不会出现 %25（把已有 % 再编码一次）以外的二次编码。
      expect(url).not.toContain('%2525')
      expect(parsed.searchParams.getAll('cursor')).toHaveLength(1)
    }
    // 含 % 的游标只被编码一次：% → %25，而不是 %2525。
    await fetchTargets({ cursor: 'a%3Ab' }, { fetchImpl: mock })
    expect(lastCall(mock).url).toBe('/api/v1/finance/targets?cursor=a%253Ab')
  })

  it('游标与分页大小在发请求前校验：越界、空游标不发请求', () => {
    const mock = fetchMock(json(200, targetPage([])))
    for (const query of [{ limit: 0 }, { limit: 51 }, { limit: 1.5 }, { cursor: '' }, { cursor: 'x'.repeat(601) }]) {
      expect(() => fetchTargets(query, { fetchImpl: mock })).toThrow(FinanceApiError)
    }
    expect(mock).not.toHaveBeenCalled()
  })

  it('首页：重复 target 参数，选择器原样出现；1–20 个且唯一', async () => {
    const mock = fetchMock(json(200, homePayload([insufficientDetail('a/b:c'), insufficientDetail('z')])))
    await fetchHome(['a/b:c', 'z'], { fetchImpl: mock })
    const { url } = lastCall(mock)
    const parsed = new URL(url, 'https://localhost')
    expect(parsed.pathname).toBe('/api/v1/finance/home')
    expect(parsed.searchParams.getAll('target')).toEqual(['a/b:c', 'z'])
    expect([...parsed.searchParams.keys()].every((key) => key === 'target')).toBe(true)

    const many = Array.from({ length: 21 }, (_, index) => `t${index}`)
    expect(() => fetchHome(many, { fetchImpl: mock })).toThrow(FinanceApiError)
    expect(() => fetchHome([], { fetchImpl: mock })).toThrow(FinanceApiError)
    expect(() => fetchHome(['a', 'a'], { fetchImpl: mock })).toThrow(FinanceApiError)
    expect(() => fetchHome(['https://evil.example/x'], { fetchImpl: mock })).toThrow(FinanceApiError)
    expect(() => fetchHome(['has space'], { fetchImpl: mock })).toThrow(FinanceApiError)
  })

  it('详情：选择器作为单个路径段编码；不合规的选择器不发请求', async () => {
    const mock = fetchMock(json(200, insufficientDetail('a/b:c')))
    await fetchDetail('a/b:c', { fetchImpl: mock })
    expect(lastCall(mock).url).toBe('/api/v1/finance/targets/a%2Fb%3Ac')
    const calls = mock.mock.calls.length
    expect(() => fetchDetail('../etc/passwd?x=1', { fetchImpl: mock })).toThrow(FinanceApiError)
    expect(() => fetchDetail('', { fetchImpl: mock })).toThrow(FinanceApiError)
    expect(mock.mock.calls.length).toBe(calls)
  })
})

describe('DTO 保真：十进制字符串、null 与已知的零', () => {
  it('金额、比例与覆盖率原样保留，不被规整、四舍五入或转成数字', () => {
    const detail = parseDetail(
      completeDetail('t', {
        report: report({
          revenue: total('1234567890.123456789012345678', 1, '0.10'),
          actual_cost: total('0.00', 2, '1.50'),
          gross_margin: '-0.3333333333333333333333333333',
        }),
      }),
    )
    expect(detail.report!.revenue.known_amount).toBe('1234567890.123456789012345678')
    expect(detail.report!.revenue.total).toBe('0.10')
    expect(detail.report!.actual_cost.known_amount).toBe('0.00')
    expect(detail.report!.actual_cost.total).toBe('1.50')
    expect(detail.report!.gross_margin).toBe('-0.3333333333333333333333333333')
    expect(typeof detail.report!.revenue.known_amount).toBe('string')
  })

  it('缺失（null）与已知的零是不同的值，两者都被原样保留', () => {
    const detail = parseDetail(
      insufficientDetail('t', {
        report: report({
          revenue: total('0', 1, '0'),
          actual_cost: total('0', 0, null, 0),
          requests: [
            requestResult({ revenue: '0', actual_cost: null, reference_cost: null, expected_attempts: null, coverage_ratio: null }),
          ],
        }),
      }),
    )
    expect(detail.report!.revenue.total).toBe('0')
    expect(detail.report!.actual_cost.total).toBeNull()
    const row = detail.report!.requests[0]!
    expect(row.revenue).toBe('0')
    expect(row.actual_cost).toBeNull()
    expect(row.expected_attempts).toBeNull()
    expect(row.coverage_ratio).toBeNull()
  })

  it('未封窗的真实 HTTP 形状：已知小计 4、完整总额/毛利/倍率都是 null', () => {
    const detail = parseDetail(insufficientDetail())
    expect(detail.state).toBe('Insufficient')
    expect(detail.scope_complete).toBe(false)
    expect(detail.report!.actual_cost.known_amount).toBe('4')
    expect(detail.report!.actual_cost.total).toBeNull()
    expect(detail.report!.revenue.total).toBeNull()
    expect(detail.report!.gross_profit).toBeNull()
    expect(detail.report!.multiplier.value).toBeNull()
    expect(detail.report!.multiplier.state).toBe('PartialCoverage')
    expect(detail.suggestions[0]).toMatchObject({ kind: 'ReviewCoverage', requires_human_review: true })
    expect(detail.evidence.some((entry) => entry.record_id === 'bill-0' && entry.side === 'upstream')).toBe(true)
  })

  it('无记录：report 为 null，不构造零成本', () => {
    const detail = parseDetail(noRecordsDetail())
    expect(detail.state).toBe('NoRecords')
    expect(detail.report).toBeNull()
    expect(detail.evidence).toEqual([])
  })

  it('请求级成本组件只保留服务端给出的项，缺失组件不出现也不补零', () => {
    const detail = parseDetail(insufficientDetail())
    expect(detail.report!.requests[0]!.actual_components).toEqual({ input_miss: '3.00', cache_read: '1.00' })
    expect('cache_write' in detail.report!.requests[0]!.actual_components).toBe(false)
  })

  it('后端额外序列化的 basis 字段被容忍，但不会进入解析结果', () => {
    const detail = parseDetail(insufficientDetail())
    expect('basis' in (detail.report!.requests[0] as unknown as Record<string, unknown>)).toBe(false)
  })
})

describe('严格的有界解析：契约不符整体拒绝', () => {
  const bad = (value: unknown) => expect(() => parseDetail(value)).toThrowError(FinanceApiError)

  it('金额不是十进制字符串（数字、科学计数法、NaN、空串）一律拒绝', () => {
    for (const amount of [3, '1e3', 'NaN', '', '1,000', ' 3', '3 ', '--1', '.5', '0x10']) {
      bad(insufficientDetail('t', { report: report({ revenue: total(amount as string, 1, null) }) }))
    }
  })

  it('未知状态、来源性质、单位或覆盖状态拒绝', () => {
    bad(insufficientDetail('t', { state: 'Paid' }))
    bad(insufficientDetail('t', { provenance: 'live' }))
    bad(insufficientDetail('t', { basis: { ...(insufficientDetail().basis as object), currency: 'cny' } }))
    bad(insufficientDetail('t', { report: report({ requests: [requestResult({ coverage: 'complete_ish' })] }) }))
  })

  it('选择器不合规（URL、空白、过长）或窗口不是左闭右开拒绝', () => {
    bad(insufficientDetail('https://evil.example/x'))
    bad(insufficientDetail('has space'))
    bad(insufficientDetail('x'.repeat(161)))
    bad(insufficientDetail('t', { report: report({ window: { start: 200, end: 100 } }) }))
  })

  it('请求数量超过有界上限拒绝', () => {
    const many = Array.from({ length: 5001 }, () => requestResult())
    bad(insufficientDetail('t', { report: report({ requests: many }) }))
  })

  it('首页：空列表、超过 20 个目标拒绝', () => {
    expect(() => parseHome(homePayload([]))).toThrow(FinanceApiError)
    expect(() =>
      parseHome(homePayload(Array.from({ length: 21 }, (_, index) => insufficientDetail(`t${index}`)))),
    ).toThrow(FinanceApiError)
    expect(parseHome(homePayload([insufficientDetail('a'), insufficientDetail('b')])).items).toHaveLength(2)
  })

  it('目标页：重复选择器、缺 next_cursor 键、游标为空串拒绝；空页加游标合法', () => {
    expect(() => parseTargetPage({ items: [choice('a'), choice('a')], next_cursor: null })).toThrow(FinanceApiError)
    expect(() => parseTargetPage({ items: [] })).toThrow(FinanceApiError)
    expect(() => parseTargetPage({ items: [], next_cursor: '' })).toThrow(FinanceApiError)
    expect(() => parseTargetPage({ items: Array.from({ length: 51 }, (_, i) => choice(`t${i}`)), next_cursor: null })).toThrow(
      FinanceApiError,
    )
    const page = parseTargetPage({ items: [], next_cursor: 'v2:-:3' })
    expect(page.items).toEqual([])
    expect(page.next_cursor).toBe('v2:-:3')
  })

  it('目标页条目不含金额等字段；多余字段不会进入结果', () => {
    const page = parseTargetPage({
      items: [{ ...choice('a'), amount: '9', source_namespace: 'leak' }],
      next_cursor: null,
    })
    expect(Object.keys(page.items[0]!).sort()).toEqual(
      [
        'billing_unit',
        'comparison_window',
        'currency',
        'group_label',
        'instance_label',
        'purpose',
        'requested_model_label',
        'selector',
      ].sort(),
    )
  })
})

describe('请求绑定的目标集合：缺失、重复、额外或错配都是 invalid_response', () => {
  it('单个详情返回了别的目标：拒绝，不展示任何值', async () => {
    const mock = fetchMock(json(200, completeDetail('other-target')))
    await expect(fetchDetail('t-a', { fetchImpl: mock })).rejects.toMatchObject({ kind: 'invalid_response' })
  })

  it('首页少了目标、多了目标、有重复或被换成别的目标：整体拒绝', async () => {
    const cases = [
      homePayload([insufficientDetail('t-a')]),
      homePayload([insufficientDetail('t-a'), insufficientDetail('t-b'), insufficientDetail('t-c')]),
      homePayload([insufficientDetail('t-a'), insufficientDetail('t-a')]),
      homePayload([insufficientDetail('t-a'), insufficientDetail('t-x')]),
    ]
    for (const body of cases) {
      const mock = fetchMock(json(200, body))
      await expect(fetchHome(['t-a', 't-b'], { fetchImpl: mock })).rejects.toMatchObject({
        kind: 'invalid_response',
      })
    }
  })

  it('服务端按选择器排序返回同一集合（顺序不同）：接受', async () => {
    const mock = fetchMock(json(200, homePayload([insufficientDetail('t-b'), insufficientDetail('t-a')])))
    const home = await fetchHome(['t-a', 't-b'], { fetchImpl: mock })
    expect(home.items.map((item) => item.target)).toEqual(['t-b', 't-a'])
  })

  it('首页响应内重复目标即使数量相同也拒绝', () => {
    expect(() => parseHome(homePayload([insufficientDetail('t-a'), insufficientDetail('t-a')]))).toThrowError(
      FinanceApiError,
    )
  })
})

describe('聚合观察：只在同一 Basis、同窗口与独立来源下展示', () => {
  const OBS_SOURCE = 'traffic-observation:fixture'

  function withTraffic(observation: Json = {}, view: Json = {}): Json {
    return insufficientDetail('t', { traffic: trafficView(observation, view) })
  }

  function observationHandler(record: string | null = 'observation-1') {
    return {
      kind: 'ReviewObservation',
      reason: 'aggregate_observation_stale_or_conflicting',
      evidence:
        record === null
          ? [ev('request-1')]
          : [
              {
                side: 'downstream',
                source: OBS_SOURCE,
                instance_id: 'ledger-instance',
                binding_generation: 1,
                record_id: record,
              },
            ],
      window: { start: 100, end: 200 },
      requires_human_review: true,
    }
  }

  it('有效观察原样保留：来源、记录、窗口、计数都可回查，且不改动金额', () => {
    const detail = parseDetail(withTraffic())
    expect(detail.traffic).not.toBeNull()
    expect(detail.traffic!.observation).toMatchObject({
      received_at: 1_799_999_500,
      upstream_calls: 10,
      upstream_status_samples: 8,
      upstream_429: 2,
      failed_attempts: 1,
      channel_attempts: 12,
      conflicting: false,
      stale: false,
      trial_passed: false,
    })
    expect(detail.traffic!.observation.evidence).toMatchObject({
      side: 'downstream',
      source: OBS_SOURCE,
      instance_id: 'ledger-instance',
      binding_generation: 1,
      record_id: 'observation-1',
    })
    expect(detail.traffic).toMatchObject({ complete: false, stable_sample: false, suitability: 'aggregate_only' })
    // 财务金额与来源完全不受观察影响。
    expect(detail.report!.actual_cost.known_amount).toBe('4')
    expect(detail.evidence.map((entry) => entry.record_id)).toEqual([
      'request-1',
      'attempt-failed',
      'attempt-success',
      'bill-0',
      'bill-1',
    ])
  })

  it('异目标/异实例/异代数/异渠道/异组/异用途/异性模/异上游/异币种/异单位一律置空', () => {
    const cases: Array<[string, Json]> = [
      ['异模型', { basis: { ...(insufficientDetail().basis as Json), scope: { ...(insufficientDetail().basis as { scope: Json }).scope, model: 'other-model' } } }],
      ['异实例', { basis: { ...(insufficientDetail().basis as Json), scope: { ...(insufficientDetail().basis as { scope: Json }).scope, instance_id: 'other-instance' } } }],
      ['异代数', { basis: { ...(insufficientDetail().basis as Json), scope: { ...(insufficientDetail().basis as { scope: Json }).scope, binding_generation: 2 } } }],
      ['规范十进制别名渠道 07', { basis: { ...(insufficientDetail().basis as Json), scope: { ...(insufficientDetail().basis as { scope: Json }).scope, channel_id: '07' } } }],
      ['异组', { basis: { ...(insufficientDetail().basis as Json), scope: { ...(insufficientDetail().basis as { scope: Json }).scope, group_id: 'group-5' } } }],
      ['异用途', { basis: { ...(insufficientDetail().basis as Json), scope: { ...(insufficientDetail().basis as { scope: Json }).scope, purpose: 'embedding' } } }],
      ['异单位', { basis: { ...(insufficientDetail().basis as Json), scope: { ...(insufficientDetail().basis as { scope: Json }).scope, unit: 'image' } } }],
      ['异上游模型', { basis: { ...(insufficientDetail().basis as Json), upstream_model: 'other-upstream' } }],
      ['异币种', { basis: { ...(insufficientDetail().basis as Json), currency: 'USD' } }],
      ['证据异实例', { evidence: { side: 'downstream', source: OBS_SOURCE, instance_id: 'other-instance', binding_generation: 1, record_id: 'observation-1' } }],
      ['证据异代数', { evidence: { side: 'downstream', source: OBS_SOURCE, instance_id: 'ledger-instance', binding_generation: 2, record_id: 'observation-1' } }],
    ]
    for (const [name, override] of cases) {
      const detail = parseDetail(withTraffic(override))
      expect(detail.traffic, name).toBeNull()
      expect(detail.report!.actual_cost.known_amount, name).toBe('4')
    }
  })

  it('窗口不一致、邻接时窗或观察窗口越界一律置空', () => {
    for (const window of [
      { start: 100, end: 201 },
      { start: 101, end: 200 },
      { start: 0, end: 200 },
      { start: 100, end: 200.5 },
    ]) {
      expect(parseDetail(withTraffic({ window })).traffic).toBeNull()
    }
  })

  it('伪完整、伪稳定样本、未知适用性或伪试测通过一律置空', () => {
    const views: Json[] = [
      { complete: true },
      { stable_sample: true },
      { suitability: 'healthy' },
      { suitability: 'aggregate_only ' },
      { suitability: '' },
    ]
    for (const view of views) {
      expect(parseDetail(withTraffic({}, view)).traffic, JSON.stringify(view)).toBeNull()
    }
    expect(parseDetail(withTraffic({ trial_passed: true })).traffic).toBeNull()
  })

  it('计数不满足后端子集关系时置空：429 ≤ 状态样本 ≤ 上游调用，失败 ≤ 渠道尝试', () => {
    for (const counts of [
      { upstream_429: 9, upstream_status_samples: 8 },
      { upstream_status_samples: 11, upstream_calls: 10 },
      { upstream_429: 3, upstream_status_samples: 2 },
      { failed_attempts: 13, channel_attempts: 12 },
      { upstream_calls: -1 },
    ]) {
      expect(parseDetail(withTraffic(counts)).traffic, JSON.stringify(counts)).toBeNull()
    }
  })

  it('来源必须是下游侧独立的 traffic-observation:，且不与财务来源同名', () => {
    for (const evidence of [
      { side: 'upstream', source: OBS_SOURCE, instance_id: 'ledger-instance', binding_generation: 1, record_id: 'observation-1' },
      { side: 'downstream', source: 'finance-fixture', instance_id: 'ledger-instance', binding_generation: 1, record_id: 'observation-1' },
      { side: 'downstream', source: 'traffic-observation:', instance_id: 'ledger-instance', binding_generation: 1, record_id: 'observation-1' },
      { side: 'downstream', source: 'traffic-observation:has space', instance_id: 'ledger-instance', binding_generation: 1, record_id: 'observation-1' },
      { side: 'downstream', source: OBS_SOURCE, instance_id: 'ledger-instance', binding_generation: 1, record_id: '' },
      { side: 'downstream', source: OBS_SOURCE, instance_id: 'ledger-instance', binding_generation: 1, record_id: 'has space' },
    ]) {
      expect(parseDetail(withTraffic({ evidence })).traffic, JSON.stringify(evidence)).toBeNull()
    }
  })

  it('接收时间必须落在 [0, as_of]', () => {
    for (const received_at of [-1, 1_800_000_001]) {
      expect(parseDetail(withTraffic({ received_at })).traffic).toBeNull()
    }
    expect(parseDetail(withTraffic({ received_at: 1_800_000_000 })).traffic).not.toBeNull()
    expect(parseDetail(withTraffic({ received_at: 0 })).traffic).not.toBeNull()
  })

  it('来自后端的过期/冲突观察保留，但只按待核对的历史记录显示', () => {
    const stale = parseDetail(withTraffic({ stale: true, conflicting: true }))
    expect(stale.traffic!.observation.stale).toBe(true)
    expect(stale.traffic!.observation.conflicting).toBe(true)
    // 过期/冲突不会改变财务金额，也不产生“当前健康”结论。
    expect(stale.report!.actual_cost.known_amount).toBe('4')
    expect(stale.traffic).toMatchObject({ complete: false, stable_sample: false, suitability: 'aggregate_only' })
  })

  it('观察专用建议只在同源同窗可核时保留；账单建议与金额不受影响', () => {
    const payload = withTraffic({}, {}) as Json
    const coverage = {
      kind: 'ReviewCoverage',
      reason: 'missing_stale_or_unclosed_financial_evidence',
      evidence: [ev('request-1')],
      window: { start: 100, end: 200 },
      requires_human_review: true,
    }
    const bound = parseDetail({
      ...payload,
      suggestions: [coverage, observationHandler(), observationHandler('observation-9')],
    })
    // 与观察证据同一命名空间的建议保留。
    expect(bound.suggestions.map((entry) => entry.kind)).toEqual(['ReviewCoverage', 'ReviewObservation', 'ReviewObservation'])
    expect(bound.report!.actual_cost.known_amount).toBe('4')

    const mismatched = parseDetail({ ...payload, suggestions: [coverage, observationHandler(null)] })
    expect(mismatched.suggestions.map((entry) => entry.kind)).toEqual(['ReviewCoverage'])

    const otherWindow = parseDetail({
      ...payload,
      suggestions: [coverage, { ...observationHandler(), window: { start: 101, end: 200 } }],
    })
    expect(otherWindow.suggestions.map((entry) => entry.kind)).toEqual(['ReviewCoverage'])

    for (const kind of ['ReviewOnlineErrors', 'TrialIsNotOnlineHealth']) {
      const kept = parseDetail({ ...payload, suggestions: [{ ...observationHandler(), kind }] })
      expect(kept.suggestions.map((entry) => entry.kind)).toEqual([kind])
      const dropped = parseDetail({
        ...payload,
        traffic: null,
        suggestions: [{ ...observationHandler(), kind }],
      })
      expect(dropped.suggestions).toEqual([])
    }
  })

  it('观察无效时，依赖它的建议也一并丢弃，但账单建议保留', () => {
    const coverage = {
      kind: 'ReviewCoverage',
      reason: 'missing_stale_or_unclosed_financial_evidence',
      evidence: [ev('request-1')],
      window: { start: 100, end: 200 },
      requires_human_review: true,
    }
    const detail = parseDetail({
      ...insufficientDetail('t'),
      traffic: trafficView({ trial_passed: true }),
      suggestions: [coverage, observationHandler()],
    })
    expect(detail.traffic).toBeNull()
    expect(detail.suggestions.map((entry) => entry.kind)).toEqual(['ReviewCoverage'])
    expect(detail.report!.actual_cost.known_amount).toBe('4')
  })
})

describe('状态码映射与响应处理', () => {
  it('403 → forbidden，503 → not_configured，422 → invalid，其余 → failed', async () => {
    for (const [status, kind] of [
      [403, 'forbidden'],
      [503, 'not_configured'],
      [422, 'invalid'],
      [500, 'failed'],
      [404, 'failed'],
    ] as const) {
      const mock = fetchMock(json(status, { error: { code: 'finance_unavailable', message: '财务数据暂不可用' } }))
      await expect(fetchTargets({}, { fetchImpl: mock })).rejects.toMatchObject({ kind, status })
    }
  })

  it('403 不回显服务端正文', async () => {
    const mock = fetchMock(json(403, { error: { message: 'secret-detail' } }))
    const error = await fetchDetail('t', { fetchImpl: mock }).then(
      () => null,
      (reason: unknown) => reason as FinanceApiError,
    )
    expect(error?.message).toBe('forbidden')
  })

  it('200 但不是 JSON，或结构不符，都是 invalid_response', async () => {
    await expect(fetchDetail('t', { fetchImpl: fetchMock(json(200, 'not json')) })).rejects.toMatchObject({
      kind: 'invalid_response',
    })
    await expect(fetchDetail('t', { fetchImpl: fetchMock(json(200, { target: 't' })) })).rejects.toMatchObject({
      kind: 'invalid_response',
    })
  })

  it('网络失败与超时分别映射，取消映射为 cancelled', async () => {
    const network = vi.fn().mockRejectedValue(new TypeError('boom')) as unknown as typeof fetch
    await expect(fetchTargets({}, { fetchImpl: network })).rejects.toMatchObject({ kind: 'network' })

    const controller = new AbortController()
    controller.abort()
    await expect(
      fetchTargets({}, { fetchImpl: fetchMock(json(200, targetPage([]))), signal: controller.signal }),
    ).rejects.toMatchObject({ kind: 'cancelled' })

    const hang = vi.fn().mockImplementation(
      (_url: string, init: RequestInit) =>
        new Promise((_resolve, reject) => {
          init.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')))
        }),
    ) as unknown as typeof fetch
    await expect(fetchTargets({}, { fetchImpl: hang, timeoutMs: 20 })).rejects.toMatchObject({ kind: 'timeout' })
  })
})

describe('401：当前会话代际 vs 旧会话代际', () => {
  it('当前代际的 401 走标准流程：结束代际并通知会话层，请求报 unauthorized', async () => {
    const listener = vi.fn()
    const stop = onSessionUnauthorized(listener)
    const before = sessionEpoch()
    await expect(
      fetchDetail('t', { fetchImpl: fetchMock(json(401, { error: { message: 'x' } })) }),
    ).rejects.toMatchObject({ kind: 'unauthorized', status: 401 })
    expect(listener).toHaveBeenCalledTimes(1)
    expect(sessionEpoch()).toBe(before + 1)
    stop()
  })

  it('旧代际才返回的 401 不会让新会话下线：只得到 cancelled，监听器不被调用', async () => {
    const listener = vi.fn()
    const stop = onSessionUnauthorized(listener)
    let release: (value: Response) => void = () => {}
    const pending = new Promise<Response>((resolve) => {
      release = resolve
    })
    const promise = fetchDetail('t', { fetchImpl: fetchMock(() => pending) })
    // 会话换人：旧代际结束，新代际开始。
    const next = rotateSessionEpoch()
    release(json(401, {}))
    await expect(promise).rejects.toMatchObject({ kind: 'cancelled' })
    expect(listener).not.toHaveBeenCalled()
    expect(sessionEpoch()).toBe(next)
    stop()
  })

  it('会话代际在响应返回前结束：晚到的 200 被丢弃，不返回给调用方', async () => {
    let release: (value: Response) => void = () => {}
    const pending = new Promise<Response>((resolve) => {
      release = resolve
    })
    const promise = fetchTargets({}, { fetchImpl: fetchMock(() => pending) })
    rotateSessionEpoch()
    release(json(200, targetPage(['late'])))
    await expect(promise).rejects.toMatchObject({ kind: 'cancelled' })
  })
})
