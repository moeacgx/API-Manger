import { describe, expect, it, vi } from 'vitest'
import {
  CATALOG_BASE,
  CatalogApiError,
  collectSite,
  createSite,
  createTag,
  fetchLines,
  fetchSite,
  fetchSites,
  fetchTags,
  saveClassification,
} from './catalog'

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function recordingFetch(response: Response) {
  const calls: { input: string; init: RequestInit }[] = []
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ input: String(input), init: init ?? {} })
    return response.clone()
  }) as unknown as typeof fetch
  return { fetchImpl, calls }
}

function queryOf(url: string): URLSearchParams {
  return new URL(url, 'http://localhost').searchParams
}

const TOKEN = 'admin-token-for-tests'

describe('目录接口客户端', () => {
  it('模型线路：GET 同源接口，带 Bearer、排序、分页与 snake_case 筛选', async () => {
    const { fetchImpl, calls } = recordingFetch(
      jsonResponse({ items: [], total: 0, page: 2, limit: 10 }),
    )

    await fetchLines(
      {
        model_key: 'gpt-5',
        category_key: 'codex',
        tag_key: 'codex_plus',
        q: 'plus',
        page: 2,
        limit: 10,
      },
      TOKEN,
      { fetchImpl },
    )

    expect(calls).toHaveLength(1)
    const call = calls[0]!
    expect(call.input.startsWith(`${CATALOG_BASE}/lines?`)).toBe(true)
    const params = queryOf(call.input)
    expect(params.get('sort')).toBe('multiplier')
    expect(params.get('page')).toBe('2')
    expect(params.get('limit')).toBe('10')
    expect(params.get('model_key')).toBe('gpt-5')
    expect(params.get('category_key')).toBe('codex')
    expect(params.get('tag_key')).toBe('codex_plus')
    expect(params.get('q')).toBe('plus')

    const headers = call.init.headers as Record<string, string>
    expect(headers.Authorization).toBe(`Bearer ${TOKEN}`)
    expect(headers.Accept).toBe('application/json')
    expect(call.init.cache).toBe('no-store')
    expect(call.init.credentials).toBe('same-origin')
  })

  it('站点列表：附加收录状态筛选，空条件不写进查询串', async () => {
    const { fetchImpl, calls } = recordingFetch(
      jsonResponse({ items: [], total: 0, page: 1, limit: 25 }),
    )

    await fetchSites({ collection_state: 'uncollected' }, TOKEN, { fetchImpl })
    const params = queryOf(calls[0]!.input)
    expect(params.get('collection_state')).toBe('uncollected')
    expect(params.has('q')).toBe(false)
    expect(params.get('page')).toBe('1')
    expect(params.get('limit')).toBe('25')
  })

  it('写操作：POST/PUT 使用契约里的 snake_case 请求体', async () => {
    const { fetchImpl, calls } = recordingFetch(jsonResponse({ id: 's1' }))

    await createSite({ name: 'DragonAPI', entry_url: 'https://example.com' }, TOKEN, { fetchImpl })
    await collectSite('s1', TOKEN, { fetchImpl })
    await createTag(
      { key: 'codex_plus', name: 'Codex Plus', category_key: 'codex', match_prompt: 'Plus' },
      TOKEN,
      { fetchImpl },
    )
    await saveClassification(
      'g1',
      { category_key: 'codex', tag_keys: ['codex_plus'], expected_version: 3 },
      TOKEN,
      { fetchImpl },
    )

    expect(calls.map((call) => [call.init.method, call.input])).toEqual([
      ['POST', `${CATALOG_BASE}/sites`],
      ['POST', `${CATALOG_BASE}/sites/s1/collect`],
      ['POST', `${CATALOG_BASE}/tags`],
      ['PUT', `${CATALOG_BASE}/groups/g1/classification`],
    ])
    expect(JSON.parse(String(calls[0]!.init.body))).toEqual({
      name: 'DragonAPI',
      entry_url: 'https://example.com',
    })
    expect(JSON.parse(String(calls[2]!.init.body))).toEqual({
      key: 'codex_plus',
      name: 'Codex Plus',
      category_key: 'codex',
      match_prompt: 'Plus',
    })
    expect(JSON.parse(String(calls[3]!.init.body))).toEqual({
      category_key: 'codex',
      tag_keys: ['codex_plus'],
      expected_version: 3,
    })
  })

  it('保存分类：待判断发显式 null；缺少或非法版本不发请求', async () => {
    const { fetchImpl, calls } = recordingFetch(jsonResponse({ id: 'g1' }))

    await saveClassification(
      'g1',
      { category_key: null, tag_keys: [], expected_version: 7 },
      TOKEN,
      { fetchImpl },
    )
    expect(JSON.parse(String(calls[0]!.init.body))).toEqual({
      category_key: null,
      tag_keys: [],
      expected_version: 7,
    })

    for (const bad of [undefined, null, 0, -1, 1.5, '3', Number.NaN]) {
      await expect(
        saveClassification(
          'g1',
          { category_key: 'codex', tag_keys: [], expected_version: bad as unknown as number },
          TOKEN,
          { fetchImpl },
        ),
      ).rejects.toMatchObject({ kind: 'invalid' })
    }
    expect(calls).toHaveLength(1)
  })

  it('详情与标签：路径编码稳定 ID', async () => {
    const { fetchImpl, calls } = recordingFetch(jsonResponse({ site: {}, groups: [], sources: [] }))
    await fetchSite('site/with space', TOKEN, { fetchImpl })
    expect(calls[0]!.input).toBe(`${CATALOG_BASE}/sites/site%2Fwith%20space`)

    const tags = recordingFetch(jsonResponse({ items: [] }))
    await fetchTags(TOKEN, { fetchImpl: tags.fetchImpl })
    expect(tags.calls[0]!.input).toBe(`${CATALOG_BASE}/tags`)
  })

  it('站点详情：suggested_tag_keys 是后端原样的对象数组，不压平成字符串', async () => {
    const { fetchImpl } = recordingFetch(
      jsonResponse({
        site: {
          id: 's1',
          name: 'DragonAPI',
          entry_url: 'https://dragon.example',
          collection_state: 'collected',
          authorization_state: 'unconfigured',
          group_count: 1,
        },
        groups: [
          {
            id: 'g1',
            name: 'Plus',
            description: 'Plus 分组',
            category_key: null,
            confirmed_tag_keys: ['codex_plus'],
            suggested_tag_keys: [
              {
                key: 'codex_plus',
                verdict: 'match',
                confidence: 92,
                reason: '描述含 Plus',
                evidence: '{"group_name":"Plus"}',
                created_at: '2026-12-01T08:00:00Z',
              },
              {
                key: 'codex_pro',
                verdict: 'no_match',
                confidence: 81,
                reason: '没有 Pro 证据',
                evidence: '{"group_name":"Plus"}',
                created_at: '2026-12-01T07:00:00Z',
              },
              {
                key: 'codex_max',
                verdict: 'insufficient',
                confidence: 55,
                reason: '证据不足',
                evidence: '{}',
                created_at: '2026-12-01T06:00:00Z',
              },
            ],
            lines: [],
          },
        ],
        sources: [],
      }),
    )

    const detail = await fetchSite('s1', TOKEN, { fetchImpl })
    const suggestions = detail.groups[0]!.suggested_tag_keys

    expect(suggestions).toHaveLength(3)
    expect(suggestions[0]).toMatchObject({
      key: 'codex_plus',
      verdict: 'match',
      confidence: 92,
      reason: '描述含 Plus',
      evidence: '{"group_name":"Plus"}',
    })
    expect(suggestions[1]!.verdict).toBe('no_match')
    expect(suggestions[2]!.verdict).toBe('insufficient')
    expect(typeof suggestions[1]!.confidence).toBe('number')
    expect(detail.groups[0]!.category_key).toBeNull()
  })

  it.each([
    [401, 'unauthorized'],
    [404, 'not_found'],
    [409, 'conflict'],
    [422, 'invalid'],
    [500, 'failed'],
  ] as const)('HTTP %s 映射为 %s，并保留契约里的错误说明', async (status, kind) => {
    const { fetchImpl } = recordingFetch(
      jsonResponse({ error: { code: 'x', message: '契约说明' } }, status),
    )

    await expect(fetchLines({}, TOKEN, { fetchImpl })).rejects.toMatchObject({
      kind,
      status,
      message: '契约说明',
    })
  })

  it('无令牌时不发请求，也不把令牌写进任何错误信息', async () => {
    const fetchImpl = vi.fn() as unknown as typeof fetch
    await expect(fetchLines({}, '', { fetchImpl })).rejects.toMatchObject({ kind: 'unauthorized' })
    expect(fetchImpl).not.toHaveBeenCalled()

    const denied = recordingFetch(jsonResponse({ error: { code: 'x', message: '令牌无效' } }, 401))
    try {
      await fetchLines({}, TOKEN, { fetchImpl: denied.fetchImpl })
      throw new Error('应当抛出错误')
    } catch (error) {
      expect(error).toBeInstanceOf(CatalogApiError)
      expect((error as Error).message).not.toContain(TOKEN)
    }
  })

  it('网络失败、超时与取消分别归类', async () => {
    const network = vi.fn(async () => {
      throw new TypeError('failed to fetch')
    }) as unknown as typeof fetch
    await expect(fetchLines({}, TOKEN, { fetchImpl: network })).rejects.toMatchObject({
      kind: 'network',
    })

    const hanging = vi.fn(
      (_input: RequestInfo | URL, init?: RequestInit) =>
        new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener('abort', () =>
            reject(new DOMException('aborted', 'AbortError')),
          )
        }),
    ) as unknown as typeof fetch
    await expect(fetchLines({}, TOKEN, { fetchImpl: hanging, timeoutMs: 5 })).rejects.toMatchObject({
      kind: 'timeout',
    })

    const controller = new AbortController()
    controller.abort()
    await expect(
      fetchLines({}, TOKEN, { fetchImpl: network, signal: controller.signal }),
    ).rejects.toMatchObject({ kind: 'cancelled' })
  })

  it('200 但内容不是 JSON：按响应不符合约定处理', async () => {
    const fetchImpl = vi.fn(
      async () => new Response('<html>not json</html>', { status: 200 }),
    ) as unknown as typeof fetch
    await expect(fetchLines({}, TOKEN, { fetchImpl })).rejects.toMatchObject({
      kind: 'invalid_response',
      status: 200,
    })
  })
})
