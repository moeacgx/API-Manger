import { describe, expect, it, vi } from 'vitest'
import { CATALOG_BASE, CatalogApiError } from './catalog'
import {
  DISCOVERY_BASE,
  fetchDiscoverySources,
  fetchFetchOperation,
  fetchReceipts,
  fetchSiteSources,
  isUsableOperationId,
  refreshSource,
  siteIconUrl,
} from './sources'

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
}

function recorder(make: () => Response) {
  const calls: { url: string; init: RequestInit }[] = []
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ url: String(input), init: init ?? {} })
    return make()
  }) as unknown as typeof fetch
  return { fetchImpl, calls }
}

const operation = {
  source_id: 'approved_origin',
  operation_id: 'refresh_20261207_01',
  state: 'unknown',
  failure_code: null,
  receipt: null,
  version: 2,
  started_at: '2026-12-07T01:00:00Z',
  finished_at: null,
}

describe('来源与发现客户端', () => {
  it('能力清单走 /api/v1/discovery，不是 /catalog', async () => {
    const { fetchImpl, calls } = recorder(() => json({ providers: [], sources: [] }))
    await fetchDiscoverySources({ fetchImpl })
    expect(calls[0]!.url).toBe(`${DISCOVERY_BASE}/sources`)
    expect(calls[0]!.init.method).toBe('GET')
  })

  it('回执：最新与上次成功分开返回，尚无记录时为 null', async () => {
    const { fetchImpl, calls } = recorder(() => json({ latest: null, last_success: null }))
    const result = await fetchReceipts('approved_origin', { fetchImpl })
    expect(calls[0]!.url).toBe(`${DISCOVERY_BASE}/sources/approved_origin/receipts`)
    expect(result.latest).toBeNull()
    expect(result.last_success).toBeNull()
  })

  it('刷新：POST 只含 operation_id，不带地址、路径、权限或请求头声明', async () => {
    const { fetchImpl, calls } = recorder(() => json(operation))
    const result = await refreshSource('approved_origin', 'refresh_20261207_01', { fetchImpl })
    expect(calls[0]!.url).toBe(`${DISCOVERY_BASE}/sources/approved_origin/refresh`)
    expect(calls[0]!.init.method).toBe('POST')
    expect(JSON.parse(String(calls[0]!.init.body))).toEqual({ operation_id: 'refresh_20261207_01' })
    expect(result.state).toBe('unknown')
  })

  it.each(['', 'Refresh_1', '1refresh', 'has space', 'a'.repeat(65), 'refresh-1'])(
    '无效操作号 %j 不发请求',
    async (id) => {
      expect(isUsableOperationId(id)).toBe(false)
      const { fetchImpl, calls } = recorder(() => json(operation))
      const error = await refreshSource('approved_origin', id, { fetchImpl }).catch((r: unknown) => r)
      expect((error as CatalogApiError).kind).toBe('invalid')
      expect(calls).toHaveLength(0)
    },
  )

  it('结果未知只查专用操作：GET operations，不再 POST 刷新', async () => {
    const { fetchImpl, calls } = recorder(() => json(operation))
    await fetchFetchOperation('approved_origin', 'refresh_20261207_01', { fetchImpl })
    expect(calls).toHaveLength(1)
    expect(calls[0]!.init.method).toBe('GET')
    expect(calls[0]!.url).toBe(
      `${DISCOVERY_BASE}/sources/approved_origin/operations/refresh_20261207_01`,
    )
  })

  it('刷新遇到网络失败只发一次，由调用方显示结果未知', async () => {
    const fetchImpl = vi.fn(async () => {
      throw new TypeError('offline')
    }) as unknown as typeof fetch
    const error = await refreshSource('approved_origin', 'refresh_20261207_01', { fetchImpl }).catch(
      (r: unknown) => r,
    )
    expect((error as CatalogApiError).kind).toBe('network')
    expect(fetchImpl).toHaveBeenCalledTimes(1)
  })

  it('站点来源分页：游标原样带上，每页最多 10 条', async () => {
    const { fetchImpl, calls } = recorder(() =>
      json({ items: [], total: 0, limit: 10, cursor: null, watermark: 0 }),
    )
    await fetchSiteSources('s1', {}, { fetchImpl })
    await fetchSiteSources('s1', { source_id: 'discovery:a', cursor: '9-4', limit: 50 }, { fetchImpl })
    expect(calls[0]!.url).toBe(`${CATALOG_BASE}/sites/s1/sources?limit=10`)
    const params = new URL(calls[1]!.url, 'http://localhost').searchParams
    expect(params.get('source_id')).toBe('discovery:a')
    expect(params.get('cursor')).toBe('9-4')
    expect(params.get('limit')).toBe('10')
  })

  it('图标地址是同源静态路径，由浏览器按会话取；站名首字回退由界面负责', () => {
    expect(siteIconUrl('s 1')).toBe(`${CATALOG_BASE}/sites/s%201/icon`)
  })
})
