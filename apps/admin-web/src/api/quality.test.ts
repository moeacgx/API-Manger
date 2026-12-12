import { describe, expect, it, vi } from 'vitest'
import {
  enqueuePlan,
  fetchCandidate,
  fetchEvidence,
  fetchOperation,
  fetchPlan,
  fetchPlans,
  newOperationKey,
  QualityApiError,
  savePlan,
  type PlanSpec,
} from '@/api/quality'

// 契约测试：路径、方法、请求体、状态码映射都以当前后端 DTO 为准。
// 与 docs 的差异记录在 api/quality.ts 末尾。

interface ResponseLike {
  status: number
  ok: boolean
  text: () => Promise<string>
  headers: { get: (name: string) => string | null }
}

function response(status: number, body: unknown, headers: Record<string, string> = {}): ResponseLike {
  return {
    status,
    ok: status >= 200 && status < 300,
    text: async () => (typeof body === 'string' ? body : JSON.stringify(body)),
    headers: { get: (name: string) => headers[name.toLowerCase()] ?? null },
  }
}

function asFetch(mock: unknown): typeof fetch {
  return mock as unknown as typeof fetch
}

const SPEC = {} as PlanSpec

describe('quality API：请求形状', () => {
  it('列表用稳定键游标，返回 key/version 与 next_after', async () => {
    const mock = vi
      .fn()
      .mockResolvedValue(
        response(200, {
          items: [
            { key: 'p1', version: 2 },
            { key: 'p2', version: 1 },
          ],
          next_after: 'p2',
          limit: 100,
        }),
      )
    const result = await fetchPlans({ after: 'p0' }, { fetchImpl: asFetch(mock) })
    expect(mock).toHaveBeenCalledTimes(1)
    const [url] = mock.mock.calls[0] as [string]
    expect(url).toBe('/api/v1/quality/plans?after=p0')
    expect(result.items).toEqual([
      { key: 'p1', version: 2 },
      { key: 'p2', version: 1 },
    ])
    expect(result.limit).toBe(100)
  })

  it('新建与改版都用 PUT + expected_version + spec', async () => {
    const mock = vi.fn().mockResolvedValue(response(200, { key: 'p1', version: 1, spec: SPEC }))
    await savePlan('p1', { expected_version: 0, spec: SPEC }, { fetchImpl: asFetch(mock) })
    const [url, init] = mock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe('/api/v1/quality/plans/p1')
    expect(init.method).toBe('PUT')
    expect(init.body).toBe(JSON.stringify({ expected_version: 0, spec: SPEC }))
    expect((init.headers as Record<string, string>)['Content-Type']).toBe('application/json')
  })

  it('执行请求只发送 expected_version 与 operation_key', async () => {
    const operation = { id: 'op1', type: 'formal_quality', items: [] }
    const mock = vi.fn().mockResolvedValue(response(202, operation))
    const result = await enqueuePlan(
      'p1',
      { expected_version: 3, operation_key: 'manual:abc' },
      { fetchImpl: asFetch(mock) },
    )
    const [url, init] = mock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe('/api/v1/quality/plans/p1/executions')
    expect(init.method).toBe('POST')
    expect(JSON.parse(String(init.body))).toEqual({
      expected_version: 3,
      operation_key: 'manual:abc',
    })
    expect(result.type).toBe('formal_quality')
  })

  it('证据分页编码 after/limit/from/until/source，并保持左闭右开原样', async () => {
    const mock = vi.fn().mockResolvedValue(response(200, { items: [], next_after: null, limit: 50 }))
    await fetchEvidence(
      'p1',
      {
        after: 12,
        limit: 50,
        from: '2026-12-01T00:00:00.000Z',
        until: '2026-12-02T00:00:00.000Z',
        source: 'authorized_trial',
      },
      { fetchImpl: asFetch(mock) },
    )
    const [url] = mock.mock.calls[0] as [string]
    const parsed = new URL(url, 'http://localhost')
    expect(parsed.pathname).toBe('/api/v1/quality/plans/p1/evidence')
    expect(parsed.searchParams.get('after')).toBe('12')
    expect(parsed.searchParams.get('limit')).toBe('50')
    expect(parsed.searchParams.get('from')).toBe('2026-12-01T00:00:00.000Z')
    expect(parsed.searchParams.get('until')).toBe('2026-12-02T00:00:00.000Z')
    expect(parsed.searchParams.get('source')).toBe('authorized_trial')
  })

  it('证据 site_id 只在指定时出现；不指定就没有该键，保留既有筛选键', async () => {
    const mock = vi.fn().mockResolvedValue(response(200, { items: [], next_after: null, limit: 50 }))
    await fetchEvidence('p1', { limit: 50, source: 'authorized_trial' }, { fetchImpl: asFetch(mock) })
    const without = new URL((mock.mock.calls[0] as [string])[0], 'http://localhost')
    expect(without.searchParams.has('site_id')).toBe(false)
    expect([...without.searchParams.keys()].sort()).toEqual(['limit', 'source'])

    await fetchEvidence(
      'p1',
      { after: 9, limit: 50, site_id: 'site:a/1' },
      { fetchImpl: asFetch(mock) },
    )
    const withSite = new URL((mock.mock.calls[1] as [string])[0], 'http://localhost')
    expect(withSite.searchParams.get('site_id')).toBe('site:a/1')
    expect(withSite.searchParams.get('after')).toBe('9')
  })

  it('不合理的 site_id 在发请求前就被拒绝', async () => {
    const mock = vi.fn()
    for (const bad of ['', 'a b', 'x?y=1', 'a\nb','a'.repeat(201), '站点']) {
      await expect(
        fetchEvidence('p1', { site_id: bad }, { fetchImpl: asFetch(mock) }),
      ).rejects.toMatchObject({ kind: 'invalid' })
    }
    expect(mock).not.toHaveBeenCalled()
  })

  it('证据条目的可选 catalog 原样保留，隐藏条目没有归属', async () => {
    const catalog = { site_id: 's1', site_name: 'Dragon', group_id: 'g1', group_name: 'Plus' }
    const body = {
      items: [
        { id: 2, outcome: 'passed', catalog },
        { id: 1, outcome: 'insufficient_evidence', source: null, snapshot: null, evidence: null },
      ],
      next_after: 1,
      limit: 50,
    }
    const mock = vi.fn().mockResolvedValue(response(200, body))
    const page = await fetchEvidence('p1', {}, { fetchImpl: asFetch(mock) })
    expect(page.items[0]).toMatchObject({ catalog })
    expect('catalog' in page.items[1]!).toBe(false)
  })

  it('回执、单任务与候选都按 id 读取', async () => {
    const mock = vi.fn().mockImplementation((url: string) => {
      if (url.includes('/executions/')) {
        return Promise.resolve(response(200, { id: 'op1', type: 'formal_quality', items: [] }))
      }
      if (url.endsWith('/candidate')) {
        return Promise.resolve(
          response(200, { status: 'insufficient_evidence', candidate: null, automatic_sync: false }),
        )
      }
      return Promise.resolve(response(200, { id: 'j1' }))
    })
    await fetchOperation('op1', { fetchImpl: asFetch(mock) })
    await fetchPlan('p1', { fetchImpl: asFetch(mock) })
    const candidate = await fetchCandidate('j1', { fetchImpl: asFetch(mock) })
    expect(mock.mock.calls.map((call) => (call as [string])[0])).toEqual([
      '/api/v1/quality/executions/op1',
      '/api/v1/quality/plans/p1',
      '/api/v1/quality/jobs/j1/candidate',
    ])
    expect(candidate.automatic_sync).toBe(false)
  })
})

describe('quality API：错误映射', () => {
  it('409 映射为版本冲突并保留服务端 message', async () => {
    const mock = vi
      .fn()
      .mockResolvedValue(
        response(409, { error: { code: 'version_conflict', message: '版本不一致' } }),
      )
    await expect(
      savePlan('p1', { expected_version: 1, spec: SPEC }, { fetchImpl: asFetch(mock) }),
    ).rejects.toMatchObject({ kind: 'conflict', status: 409, message: '版本不一致' })
  })

  it('403 不携带服务端正文；503 可重试', async () => {
    const forbidden = vi.fn().mockResolvedValue(
      response(403, { error: { code: 'forbidden', message: '范围不足' } }),
    )
    await expect(fetchPlan('p1', { fetchImpl: asFetch(forbidden) })).rejects.toMatchObject({
      kind: 'forbidden',
      message: 'forbidden',
    })

    const unavailable = vi.fn().mockResolvedValue(
      response(503, { error: { code: 'unavailable', message: '稍后重试' } }),
    )
    await expect(fetchPlan('p1', { fetchImpl: asFetch(unavailable) })).rejects.toMatchObject({
      kind: 'unavailable',
    })
  })

  it('不可解析的正文是 invalid_response，网络失败是 network', async () => {
    const broken = vi.fn().mockResolvedValue(response(200, 'not-json'))
    await expect(fetchPlans({}, { fetchImpl: asFetch(broken) })).rejects.toMatchObject({
      kind: 'invalid_response',
    })

    const offline = vi.fn().mockRejectedValue(new Error('offline'))
    await expect(fetchPlans({}, { fetchImpl: asFetch(offline) })).rejects.toMatchObject({
      kind: 'network',
    })
  })

  it('已取消的信号在发送前就返回 cancelled', async () => {
    const controller = new AbortController()
    controller.abort()
    const mock = vi.fn()
    await expect(
      fetchPlans({}, { fetchImpl: asFetch(mock), signal: controller.signal }),
    ).rejects.toBeInstanceOf(QualityApiError)
    expect(mock).not.toHaveBeenCalled()
  })
})

describe('操作键', () => {
  it('显式执行使用 manual: 前缀，且每次新执行不同', () => {
    const first = newOperationKey()
    const second = newOperationKey()
    expect(first.startsWith('manual:')).toBe(true)
    expect(first.length).toBeLessThanOrEqual(128)
    expect(first).not.toBe(second)
  })
})
