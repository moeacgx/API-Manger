import { describe, expect, it, vi } from 'vitest'
import { consult, fetchTargets, isValidQuestion } from './consultation'
import { ConsultationApiError } from './consultation-contract'
import {
  SEL_A, SEL_B, consultation, evidence, history, historyAvailable, json, targetsPage,
} from './consultation-fixtures'

// 严格 DTO 与传输边界：同源 Cookie、固定请求形状、拒绝畸形/旧/跨目标响应、状态码映射。
// 没有真实后端或网络；服务端行为全部由受控 fetch 给出。

type Call = [RequestInfo | URL, RequestInit | undefined]
function stub(body: unknown, status = 200) {
  return vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) => json(body, status))
}
const asFetch = (fn: ReturnType<typeof stub>) => fn as unknown as typeof fetch
const req = { selector: SEL_A, question: '为什么试测通过后仍要复核？', business_version: 4 }

describe('目标列表', () => {
  it('只发同源 GET，首页不带游标，续页只带本页末项的游标', async () => {
    const first = stub(targetsPage([SEL_A, SEL_B], SEL_B))
    const page = await fetchTargets({ limit: 2 }, { fetchImpl: asFetch(first) })
    const [url, init] = first.mock.calls[0] as Call
    expect(url).toBe('/api/v1/ops/targets?limit=2')
    expect(init?.method).toBe('GET')
    expect(init?.credentials).toBe('same-origin')
    expect(new Headers(init?.headers).get('authorization')).toBeNull()
    expect(page.next).toBe(SEL_B)
    const second = stub(targetsPage([]))
    await fetchTargets({ limit: 10, after: SEL_B }, { fetchImpl: asFetch(second) })
    expect((second.mock.calls[0] as Call)[0]).toBe(`/api/v1/ops/targets?limit=10&after=${SEL_B}`)
  })

  it('不合规的 limit 或游标不发请求', async () => {
    const fetchImpl = stub(targetsPage([]))
    for (const params of [{ limit: 0 }, { limit: 11 }, { limit: 1.5 }, { limit: 10, after: 'hidden' }]) {
      await expect(fetchTargets(params, { fetchImpl: asFetch(fetchImpl) })).rejects.toMatchObject({ kind: 'invalid' })
    }
    expect(fetchImpl).not.toHaveBeenCalled()
  })

  it('拒绝畸形页：next 不是末项、未满页带 next、标签或字段不符、重复项', async () => {
    const bad: unknown[] = [
      targetsPage([SEL_A, SEL_B], SEL_A),
      targetsPage([SEL_A], SEL_A),
      { ...targetsPage([SEL_A]), extra: 1 },
      { targets: [{ ...(targetsPage([SEL_A]).targets as unknown[])[0] as object, label: '别的标签' }], next: null },
      targetsPage([SEL_A, SEL_A]),
      targetsPage(['not-a-uuid']),
    ]
    for (const body of bad) {
      await expect(fetchTargets({ limit: 2 }, { fetchImpl: asFetch(stub(body)) })).rejects.toMatchObject({ kind: 'invalid_response' })
    }
  })
})

describe('提问请求', () => {
  it('只发 {selector, question, business_version}，不带 Authorization 或额外字段', async () => {
    const fetchImpl = stub(consultation())
    const answer = await consult(req, { fetchImpl: asFetch(fetchImpl) })
    const [url, init] = fetchImpl.mock.calls[0] as Call
    expect(url).toBe('/api/v1/ops/consultation')
    expect(init?.method).toBe('POST')
    expect(init?.credentials).toBe('same-origin')
    expect(JSON.parse(String(init?.body))).toEqual({ selector: SEL_A, question: req.question, business_version: 4 })
    expect(new Headers(init?.headers).get('authorization')).toBeNull()
    expect(answer.selector).toBe(SEL_A)
    expect(answer.evidence[0]?.source).toBe('CatalogTrial')
  })

  it('问题须非空、至多 256 字符、无控制字符，不合规不发请求', async () => {
    expect(isValidQuestion('质量')).toBe(true)
    expect(isValidQuestion('字'.repeat(256))).toBe(true)
    expect(isValidQuestion('字'.repeat(257))).toBe(false)
    expect(isValidQuestion('   ')).toBe(false)
    expect(isValidQuestion('a\u0000b')).toBe(false)
    expect(isValidQuestion('a\nb')).toBe(false)
    const fetchImpl = stub(consultation())
    for (const patch of [{ question: '' }, { question: 'x'.repeat(257) }, { selector: 'target' }, { business_version: 0 }]) {
      await expect(consult({ ...req, ...patch }, { fetchImpl: asFetch(fetchImpl) })).rejects.toMatchObject({ kind: 'invalid' })
    }
    expect(fetchImpl).not.toHaveBeenCalled()
  })
})

describe('严格响应', () => {
  const rejects = async (body: unknown) =>
    expect(consult(req, { fetchImpl: asFetch(stub(body)) })).rejects.toMatchObject({ kind: 'invalid_response' })

  it('拒绝其他目标、其他业务版本、未知字段与非空 preview', async () => {
    await rejects(consultation(SEL_B))
    await rejects(consultation(SEL_A, 5))
    await rejects({ ...consultation(), actor: 'x' })
    await rejects(consultation(SEL_A, 4, { preview: { action: 'review_routing' } }))
    await rejects(consultation(SEL_A, 4, { preview_reason: 'free text' }))
    await rejects(consultation(SEL_A, 4, { unavailable_sources: ['production_traffic'] }))
  })

  it('拒绝证据：别的目标命名空间、未知来源/结论、重复引用、超过 32 条、时间窗倒置', async () => {
    const ev = (o = {}) => consultation(SEL_A, 4, { assessment: { evidence: [evidence(SEL_A, o)], flags: [] } })
    await rejects(consultation(SEL_A, 4, { assessment: { evidence: [evidence(SEL_B)], flags: [] } }))
    await rejects(ev({ source: 'Telepathy' }))
    await rejects(ev({ summary: '很好' }))
    await rejects(ev({ window: { start: 10, end: 5 } }))
    await rejects(ev({ extra: true }))
    await rejects(consultation(SEL_A, 4, { assessment: { evidence: [evidence(SEL_A), evidence(SEL_A)], flags: [] } }))
    const many = Array.from({ length: 33 }, (_, i) => evidence(SEL_A, { reference: { id: `quality-round:${i}`, version: 1 } }))
    await rejects(consultation(SEL_A, 4, { assessment: { evidence: many, flags: [] } }))
    await rejects(consultation(SEL_A, 4, { assessment: { evidence: [], flags: ['Bogus'] } }))
  })

  it('操作历史五态各自成立，状态与窗口/事件矛盾即拒绝', async () => {
    const ok = async (h: unknown) => (await consult(req, { fetchImpl: asFetch(stub(consultation(SEL_A, 4, { operation_history: h }))) })).history
    expect((await ok(historyAvailable())).events).toHaveLength(1)
    expect((await ok(history({ status: 'partial', window: { start_us: 1, end_us: 2 } }))).status).toBe('partial')
    expect((await ok(history({ status: 'no_matching_events', window: { start_us: 1, end_us: 2 } }))).events).toEqual([])
    expect((await ok(history())).window).toBeNull()
    expect((await ok(history({ status: 'unavailable' }))).status).toBe('unavailable')
    const bad = [
      history({ events: historyAvailable().events }),
      history({ status: 'no_matching_events', window: { start_us: 1, end_us: 2 }, events: historyAvailable().events }),
      historyAvailable({ events: [] }),
      historyAvailable({ window: undefined }),
      historyAvailable({ events: [{ reference: 'opaque', action: 'enqueue', occurred_at_us: 2_000_000 }] }),
      historyAvailable({ events: [{ reference: 'quality-operation:x', action: 'enqueue', occurred_at_us: 1 }] }),
      history({ downstream_status: 'available' }),
    ]
    for (const h of bad) await rejects(consultation(SEL_A, 4, { operation_history: h }))
  })
})

describe('错误映射', () => {
  const kind = async (status: number, body: unknown = { error: { code: 'x', message: '服务端原文' } }) => {
    try {
      await consult(req, { fetchImpl: asFetch(stub(body, status)) })
    } catch (error) {
      expect(error).toBeInstanceOf(ConsultationApiError)
      expect(JSON.stringify(error)).not.toContain('服务端原文')
      return (error as ConsultationApiError).kind
    }
    return null
  }

  it('401/403/409/422/5xx 对应固定类型，不回显服务端原文', async () => {
    expect(await kind(401)).toBe('unauthorized')
    expect(await kind(403)).toBe('forbidden')
    expect(await kind(409, { error: { code: 'context_changed', message: 'x' } })).toBe('context_changed')
    expect(await kind(409, { error: { code: 'expired', message: 'x' } })).toBe('expired')
    expect(await kind(409, { error: { code: 'evidence_insufficient', message: 'x' } })).toBe('evidence_insufficient')
    expect(await kind(409, 'garbage')).toBe('context_changed')
    expect(await kind(422)).toBe('invalid')
    expect(await kind(413)).toBe('invalid')
    expect(await kind(503, { error: { code: 'consultation_unavailable', message: 'x' } })).toBe('unavailable')
    expect(await kind(500)).toBe('unavailable')
    expect(await kind(418)).toBe('failed')
  })

  it('网络中断与非 JSON 正文分别是 network 与 invalid_response', async () => {
    const down = vi.fn(async () => {
      throw new TypeError('offline')
    })
    await expect(consult(req, { fetchImpl: down as unknown as typeof fetch })).rejects.toMatchObject({ kind: 'network' })
    const html = vi.fn(async () => new Response('<html>', { status: 200 }))
    await expect(consult(req, { fetchImpl: html as unknown as typeof fetch })).rejects.toMatchObject({ kind: 'invalid_response' })
  })
})
