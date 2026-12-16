import { describe, expect, it, vi } from 'vitest'
import { CATALOG_BASE, CatalogApiError } from './catalog'
import {
  analyzeGroup,
  createTaxonomyRule,
  fetchAnalyses,
  fetchTaxonomy,
  fetchTaxonomyHistory,
  fetchTaxonomyPreview,
  updateTaxonomyRule,
  updateTaxonomyTemplate,
} from './taxonomy'

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function recorder(make: () => Response) {
  const calls: { url: string; init: RequestInit }[] = []
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ url: String(input), init: init ?? {} })
    return make()
  }) as unknown as typeof fetch
  return { fetchImpl, calls }
}

function headersOf(init: RequestInit): Record<string, string> {
  const entries = Object.entries((init.headers ?? {}) as Record<string, string>)
  return Object.fromEntries(entries.map(([key, value]) => [key.toLowerCase(), value]))
}

const configuration = {
  name: 'Codex Plus',
  description: '带 Plus 的 Codex 线路',
  include_keywords: [],
  exclude_keywords: [],
  match_prompt: '名称或描述明确写出 Plus',
  exclude_prompt: '',
  positive_examples: ['Codex Plus 分组'],
  negative_examples: [],
  active: true,
}

const recorded = {
  outcome: 'recorded',
  request_id: 'analysis-k1',
  provider: 'deterministic_fixture',
  measured: false,
  response: { decisions: [] },
  receipt: { id: 'a1', expires_at: '2026-12-03T00:00:00Z' },
}

describe('分类与分析客户端', () => {
  it('读取分类政策：GET 同源接口，没有请求体', async () => {
    const { fetchImpl, calls } = recorder(() =>
      json({
        policy: { version: 5, template: 't', rules: [] },
        public_variables: ['tag_key'],
        own_variable: 'x',
        provider: 'deterministic_fixture',
        schema: 'catalog.taxonomy.v1',
      }),
    )
    const result = await fetchTaxonomy({ fetchImpl })
    expect(calls[0]!.url).toBe(`${CATALOG_BASE}/taxonomy`)
    expect(calls[0]!.init.method).toBe('GET')
    expect(calls[0]!.init.body).toBeUndefined()
    expect(result.policy.version).toBe(5)
  })

  it('规则写入：创建返回 201 空体，更新返回 204，请求体只含契约字段', async () => {
    const created = recorder(() => new Response(null, { status: 201 }))
    await expect(
      createTaxonomyRule(
        {
          expected_policy_version: 5,
          kind: 'tag',
          key: 'codex_plus',
          category_key: 'codex',
          configuration,
        },
        { fetchImpl: created.fetchImpl },
      ),
    ).resolves.toBeUndefined()
    expect(created.calls[0]!.url).toBe(`${CATALOG_BASE}/taxonomy/rules`)
    expect(created.calls[0]!.init.method).toBe('POST')
    expect(Object.keys(JSON.parse(String(created.calls[0]!.init.body))).sort()).toEqual([
      'category_key',
      'configuration',
      'expected_policy_version',
      'key',
      'kind',
    ])

    const updated = recorder(() => new Response(null, { status: 204 }))
    await updateTaxonomyRule('tag', 'codex_plus', { expected_version: 2, configuration }, {
      fetchImpl: updated.fetchImpl,
    })
    expect(updated.calls[0]!.url).toBe(`${CATALOG_BASE}/taxonomy/rules/tag/codex_plus`)
    expect(updated.calls[0]!.init.method).toBe('PUT')
    expect(Object.keys(JSON.parse(String(updated.calls[0]!.init.body))).sort()).toEqual([
      'configuration',
      'expected_version',
    ])

    const template = recorder(() => new Response(null, { status: 204 }))
    await updateTaxonomyTemplate({ expected_version: 5, template: '公共模板' }, {
      fetchImpl: template.fetchImpl,
    })
    expect(template.calls[0]!.url).toBe(`${CATALOG_BASE}/taxonomy/template`)
    expect(JSON.parse(String(template.calls[0]!.init.body))).toEqual({
      expected_version: 5,
      template: '公共模板',
    })
  })

  it('版本历史：after_revision 游标默认 0，翻页时原样带上', async () => {
    const { fetchImpl, calls } = recorder(() =>
      json({ items: [], next_after_revision: null, limit: 100 }),
    )
    await fetchTaxonomyHistory(0, { fetchImpl })
    await fetchTaxonomyHistory(100, { fetchImpl })
    expect(calls[0]!.url).toBe(`${CATALOG_BASE}/taxonomy/history?after_revision=0`)
    expect(calls[1]!.url).toBe(`${CATALOG_BASE}/taxonomy/history?after_revision=100`)
  })

  it('预览只读：GET，不接受自报上下文，响应标明夹具与未实测', async () => {
    const { fetchImpl, calls } = recorder(() =>
      json({ preview: { context_digest: 'd' }, provider: 'deterministic_fixture', measured: false }),
    )
    const result = await fetchTaxonomyPreview('g 1', { fetchImpl })
    expect(calls[0]!.url).toBe(`${CATALOG_BASE}/groups/g%201/taxonomy/preview`)
    expect(calls[0]!.init.method).toBe('GET')
    expect(calls[0]!.init.body).toBeUndefined()
    expect(result.measured).toBe(false)
  })

  it('分析历史：after 游标可选，空值不写进查询串', async () => {
    const { fetchImpl, calls } = recorder(() => json({ items: [], next_after: null, limit: 50 }))
    await fetchAnalyses('g1', undefined, { fetchImpl })
    await fetchAnalyses('g1', 'a9', { fetchImpl })
    expect(calls[0]!.url).toBe(`${CATALOG_BASE}/groups/g1/taxonomy/analyses`)
    expect(calls[1]!.url).toBe(`${CATALOG_BASE}/groups/g1/taxonomy/analyses?after=a9`)
  })

  it('显式分析：只发两个版本与 Idempotency-Key，不带身份、来源或 Provider 输出', async () => {
    const { fetchImpl, calls } = recorder(() => json(recorded))
    const result = await analyzeGroup(
      'g1',
      { expected_group_version: 3, expected_policy_version: 5 },
      'analysis-k1',
      { fetchImpl },
    )
    const call = calls[0]!
    expect(call.url).toBe(`${CATALOG_BASE}/groups/g1/taxonomy/analyses`)
    expect(call.init.method).toBe('POST')
    expect(headersOf(call.init)['idempotency-key']).toBe('analysis-k1')
    expect(headersOf(call.init).authorization).toBeUndefined()
    expect(JSON.parse(String(call.init.body))).toEqual({
      expected_group_version: 3,
      expected_policy_version: 5,
    })
    expect(result.provider).toBe('deterministic_fixture')
    expect(result.measured).toBe(false)
  })

  it.each(['', ' ', 'has space', 'x'.repeat(129)])('无效操作键 %j 不发请求', async (key) => {
    const { fetchImpl, calls } = recorder(() => json(recorded))
    const error = await analyzeGroup(
      'g1',
      { expected_group_version: 3, expected_policy_version: 5 },
      key,
      { fetchImpl },
    ).catch((reason: unknown) => reason)
    expect(error).toBeInstanceOf(CatalogApiError)
    expect((error as CatalogApiError).kind).toBe('invalid')
    expect(calls).toHaveLength(0)
  })

  it('版本变化不自动替换操作键：保留409，显式新键携带新版本', async () => {
    const { fetchImpl, calls } = recorder(() =>
      calls.length === 1
        ? json({ error: { code: 'conflict', message: '操作键已绑定旧上下文' } }, 409)
        : json({ ...recorded, request_id: 'classification-version-two' }),
    )
    const input = { expected_group_version: 2, expected_policy_version: 5 }
    await expect(analyzeGroup('g1', input, 'original-analysis', { fetchImpl }))
      .rejects.toMatchObject({ kind: 'conflict', status: 409 })
    expect(calls).toHaveLength(1)
    await analyzeGroup('g1', input, 'classification-version-two', { fetchImpl })
    expect(calls).toHaveLength(2)
    expect(calls.map((call) => headersOf(call.init)['idempotency-key']))
      .toEqual(['original-analysis', 'classification-version-two'])
    expect(JSON.parse(String(calls[1]!.init.body))).toEqual(input)
  })

  it('409 保留服务端错误码且只发一次；调用方据此保留草案并要求人工重读', async () => {
    const { fetchImpl, calls } = recorder(() =>
      json({ error: { code: 'stale_context', message: '上下文已变化' } }, 409),
    )
    const error = await analyzeGroup(
      'g1',
      { expected_group_version: 3, expected_policy_version: 5 },
      'analysis-k1',
      { fetchImpl },
    ).catch((reason: unknown) => reason)
    expect(error).toBeInstanceOf(CatalogApiError)
    expect((error as CatalogApiError).kind).toBe('conflict')
    expect((error as CatalogApiError).code).toBe('stale_context')
    expect(calls).toHaveLength(1)
  })

  it('网络失败与超时都归为结果未知类错误，不自动重发', async () => {
    const fetchImpl = vi.fn(async () => {
      throw new TypeError('offline')
    }) as unknown as typeof fetch
    const error = await analyzeGroup(
      'g1',
      { expected_group_version: 3, expected_policy_version: 5 },
      'analysis-k1',
      { fetchImpl },
    ).catch((reason: unknown) => reason)
    expect((error as CatalogApiError).kind).toBe('network')
    expect(fetchImpl).toHaveBeenCalledTimes(1)
  })

  it('504 provider_timeout 保留错误码，确认值不受影响', async () => {
    const { fetchImpl } = recorder(() =>
      json({ error: { code: 'provider_timeout', message: '提供者超时' } }, 504),
    )
    const error = await analyzeGroup(
      'g1',
      { expected_group_version: 3, expected_policy_version: 5 },
      'analysis-k2',
      { fetchImpl },
    ).catch((reason: unknown) => reason)
    expect((error as CatalogApiError).kind).toBe('failed')
    expect((error as CatalogApiError).code).toBe('provider_timeout')
    expect((error as CatalogApiError).status).toBe(504)
  })
})
