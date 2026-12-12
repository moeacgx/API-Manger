import { describe, expect, it, vi } from 'vitest'
import { CATALOG_BASE, CatalogApiError } from './catalog'
import { addFavorite, fetchFavorites, removeFavorite } from './favorites'

function recorder(make: () => Response) {
  const calls: { url: string; init: RequestInit }[] = []
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ url: String(input), init: init ?? {} })
    return make()
  }) as unknown as typeof fetch
  return { fetchImpl, calls }
}

function headerNames(init: RequestInit): string[] {
  return Object.keys((init.headers ?? {}) as Record<string, string>).map((key) => key.toLowerCase())
}

describe('个人收藏客户端', () => {
  it('列表：GET 同源接口，after 游标可选，返回服务端分页', async () => {
    const page = {
      items: [
        { site_id: 's1', name: 'DragonAPI', entry_url: 'https://dragon.example', collected: true, created_at: '2026-12-01T08:00:00Z' },
      ],
      next_after: 's1',
      limit: 50,
    }
    const { fetchImpl, calls } = recorder(() => new Response(JSON.stringify(page), { status: 200 }))
    const first = await fetchFavorites(undefined, { fetchImpl })
    await fetchFavorites('s1', { fetchImpl })
    expect(calls[0]!.url).toBe(`${CATALOG_BASE}/favorites`)
    expect(calls[1]!.url).toBe(`${CATALOG_BASE}/favorites?after=s1`)
    expect(first.items[0]!.site_id).toBe('s1')
    expect(first.next_after).toBe('s1')
  })

  it('收藏与取消：PUT/DELETE，空请求体，不带所有者、操作者或令牌', async () => {
    const { fetchImpl, calls } = recorder(() => new Response(null, { status: 204 }))
    await expect(addFavorite('s 1', { fetchImpl })).resolves.toBeUndefined()
    await expect(removeFavorite('s 1', { fetchImpl })).resolves.toBeUndefined()
    expect(calls.map((call) => [call.init.method, call.url])).toEqual([
      ['PUT', `${CATALOG_BASE}/sites/s%201/favorite`],
      ['DELETE', `${CATALOG_BASE}/sites/s%201/favorite`],
    ])
    for (const call of calls) {
      expect(call.init.body).toBeUndefined()
      expect(headerNames(call.init)).not.toContain('authorization')
      expect(headerNames(call.init)).not.toContain('content-type')
      expect(call.url).not.toMatch(/actor|owner|user/i)
    }
  })

  it('重复收藏由服务端幂等处理：204 仍是成功，不报错', async () => {
    const { fetchImpl } = recorder(() => new Response(null, { status: 204 }))
    await addFavorite('s1', { fetchImpl })
    await expect(addFavorite('s1', { fetchImpl })).resolves.toBeUndefined()
  })

  it.each([
    [404, 'not_found'],
    [403, 'forbidden'],
    [401, 'unauthorized'],
  ] as const)('HTTP %i 归为 %s，不重试', async (status, kind) => {
    const { fetchImpl, calls } = recorder(
      () => new Response(JSON.stringify({ error: { code: 'x', message: 'm' } }), { status }),
    )
    const error = await addFavorite('s1', { fetchImpl }).catch((reason: unknown) => reason)
    expect(error).toBeInstanceOf(CatalogApiError)
    expect((error as CatalogApiError).kind).toBe(kind)
    expect(calls).toHaveLength(1)
  })
})
