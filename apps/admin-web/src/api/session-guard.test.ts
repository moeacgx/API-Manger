import { afterEach, describe, expect, it, vi } from 'vitest'
import { CatalogApiError, fetchLines, fetchSites } from './catalog'
import { fetchJobs, fetchRules } from './intake'
import {
  onSessionUnauthorized,
  rotateSessionEpoch,
  sessionEpoch,
} from './session-guard'

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function deferredFetch() {
  const calls: { input: string; init: RequestInit; respond: (r: Response) => void }[] = []
  const fetchImpl = vi.fn(
    (input: RequestInfo | URL, init?: RequestInit) =>
      new Promise<Response>((resolve, reject) => {
        const entry = { input: String(input), init: init ?? {}, respond: resolve }
        calls.push(entry)
        init?.signal?.addEventListener('abort', () =>
          reject(new DOMException('aborted', 'AbortError')),
        )
      }),
  ) as unknown as typeof fetch
  return { fetchImpl, calls }
}

const subscriptions: (() => void)[] = []
afterEach(() => {
  while (subscriptions.length) subscriptions.pop()!()
})
function listen() {
  const onUnauthorized = vi.fn()
  subscriptions.push(onSessionUnauthorized(onUnauthorized))
  return onUnauthorized
}

describe('受保护请求与会话代际', () => {
  it('目录与入库请求只靠同源 cookie：不带 Authorization，也不带任何令牌头', async () => {
    const calls: RequestInit[] = []
    const fetchImpl = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      calls.push(init ?? {})
      return jsonResponse({ items: [], total: 0, page: 1, limit: 25 })
    }) as unknown as typeof fetch

    await fetchLines({}, { fetchImpl })
    await fetchSites({}, { fetchImpl })
    await fetchRules({ fetchImpl })
    await fetchJobs({}, { fetchImpl })

    expect(calls).toHaveLength(4)
    for (const init of calls) {
      const names = Object.keys((init.headers ?? {}) as Record<string, string>).map((n) =>
        n.toLowerCase(),
      )
      expect(names).not.toContain('authorization')
      expect(names).not.toContain('x-admin-token')
      expect(init.credentials).toBe('same-origin')
      expect(init.cache).toBe('no-store')
    }
  })

  it('401：结束当前代际、取消其余在途请求，并通知会话层一次', async () => {
    const onUnauthorized = listen()
    const { fetchImpl, calls } = deferredFetch()
    const before = sessionEpoch()

    const first = fetchLines({}, { fetchImpl })
    const second = fetchSites({}, { fetchImpl })
    const third = fetchRules({ fetchImpl })
    expect(calls).toHaveLength(3)

    calls[0]!.respond(jsonResponse({ error: { code: 'x', message: 'no' } }, 401))

    await expect(first).rejects.toMatchObject({ kind: 'unauthorized', status: 401 })
    await expect(second).rejects.toMatchObject({ kind: 'cancelled' })
    await expect(third).rejects.toMatchObject({ kind: 'cancelled' })
    expect(onUnauthorized).toHaveBeenCalledTimes(1)
    expect(sessionEpoch()).toBe(before + 1)
  })

  it('旧代际的响应被丢弃：退出或换人之后迟来的 200 不会回到调用方', async () => {
    const { fetchImpl, calls } = deferredFetch()
    const pending = fetchLines({}, { fetchImpl })

    rotateSessionEpoch()
    calls[0]!.respond(jsonResponse({ items: [{ id: 'old' }], total: 1, page: 1, limit: 25 }))

    await expect(pending).rejects.toBeInstanceOf(CatalogApiError)
    await expect(pending).rejects.toMatchObject({ kind: 'cancelled' })
  })

  it('旧代际迟来的 401 不会把新会话踢下线', async () => {
    const onUnauthorized = listen()
    // fetch 实现不响应取消，模拟“请求已被服务端处理、响应在代际切换后才到”。
    let respond!: (response: Response) => void
    const fetchImpl = vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          respond = resolve
        }),
    ) as unknown as typeof fetch
    const pending = fetchLines({}, { fetchImpl })

    const next = rotateSessionEpoch()
    respond(jsonResponse({ error: { code: 'x', message: 'old session' } }, 401))

    await expect(pending).rejects.toMatchObject({ kind: 'cancelled' })
    expect(onUnauthorized).not.toHaveBeenCalled()
    expect(sessionEpoch()).toBe(next)
  })

  it('403：只返回 forbidden，不通知会话层，也不结束代际', async () => {
    const onUnauthorized = listen()
    const before = sessionEpoch()
    const fetchImpl = vi.fn(async () =>
      jsonResponse({ error: { code: 'forbidden', message: '内部角色细节' } }, 403),
    ) as unknown as typeof fetch

    await expect(fetchLines({}, { fetchImpl })).rejects.toMatchObject({
      kind: 'forbidden',
      status: 403,
    })
    expect(onUnauthorized).not.toHaveBeenCalled()
    expect(sessionEpoch()).toBe(before)
  })

  it('503 与网络失败不影响会话：只作为失败返回', async () => {
    const onUnauthorized = listen()
    const before = sessionEpoch()
    const unavailable = vi.fn(async () => jsonResponse({}, 503)) as unknown as typeof fetch
    await expect(fetchLines({}, { fetchImpl: unavailable })).rejects.toMatchObject({
      kind: 'failed',
      status: 503,
    })
    const network = vi.fn(async () => {
      throw new TypeError('x')
    }) as unknown as typeof fetch
    await expect(fetchLines({}, { fetchImpl: network })).rejects.toMatchObject({ kind: 'network' })

    expect(onUnauthorized).not.toHaveBeenCalled()
    expect(sessionEpoch()).toBe(before)
  })
})
