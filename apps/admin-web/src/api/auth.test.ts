import { afterEach, describe, expect, it, vi } from 'vitest'
import { AUTH_BASE, login, logout, readSession } from './auth'

function jsonResponse(body: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json', ...headers },
  })
}

function recordingFetch(response: () => Response) {
  const calls: { input: string; init: RequestInit }[] = []
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ input: String(input), init: init ?? {} })
    return response()
  }) as unknown as typeof fetch
  return { fetchImpl, calls }
}

function headerNames(init: RequestInit): string[] {
  return Object.keys((init.headers ?? {}) as Record<string, string>).map((name) => name.toLowerCase())
}

describe('会话查询 GET /auth/session', () => {
  it('200：返回服务端给出的身份，同源 cookie、不缓存、不带 Authorization', async () => {
    const { fetchImpl, calls } = recordingFetch(() =>
      jsonResponse({ id: 7, login: 'admin', role: 'administrator' }),
    )

    const result = await readSession({ fetchImpl })

    expect(result).toEqual({
      kind: 'authenticated',
      user: { id: 7, login: 'admin', role: 'administrator' },
    })
    expect(calls).toHaveLength(1)
    expect(calls[0]!.input).toBe(`${AUTH_BASE}/session`)
    expect(calls[0]!.init.method ?? 'GET').toBe('GET')
    expect(calls[0]!.init.credentials).toBe('same-origin')
    expect(calls[0]!.init.cache).toBe('no-store')
    expect(headerNames(calls[0]!.init)).not.toContain('authorization')
  })

  it('401：无会话，不是错误', async () => {
    const { fetchImpl } = recordingFetch(() => jsonResponse({ status: 'unauthenticated' }, 401))
    expect(await readSession({ fetchImpl })).toEqual({ kind: 'anonymous' })
  })

  it.each([
    [503, 'unavailable'],
    [500, 'unexpected'],
    [404, 'unexpected'],
  ] as const)('HTTP %s 不被当作已登录或未登录：归为 %s', async (status, reason) => {
    const { fetchImpl } = recordingFetch(() => jsonResponse({ status: 'unavailable' }, status))
    expect(await readSession({ fetchImpl })).toEqual({ kind: 'error', reason, status })
  })

  it.each([
    ['不是 JSON', '<html>'],
    ['缺少角色', JSON.stringify({ id: 1, login: 'admin' })],
    ['id 不是整数', JSON.stringify({ id: '1', login: 'admin', role: 'administrator' })],
    ['空账号', JSON.stringify({ id: 1, login: '', role: 'administrator' })],
  ])('200 但内容%s：响应不符合约定，不认定为已登录', async (_name, text) => {
    const { fetchImpl } = recordingFetch(() => new Response(text, { status: 200 }))
    expect(await readSession({ fetchImpl })).toMatchObject({
      kind: 'error',
      reason: 'invalid_response',
    })
  })

  it('网络失败、超时、取消分别归类', async () => {
    const network = vi.fn(async () => {
      throw new TypeError('failed to fetch')
    }) as unknown as typeof fetch
    expect(await readSession({ fetchImpl: network })).toEqual({ kind: 'error', reason: 'network' })

    const hanging = vi.fn(
      (_input: RequestInfo | URL, init?: RequestInit) =>
        new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener('abort', () =>
            reject(new DOMException('aborted', 'AbortError')),
          )
        }),
    ) as unknown as typeof fetch
    expect(await readSession({ fetchImpl: hanging, timeoutMs: 5 })).toEqual({
      kind: 'error',
      reason: 'timeout',
    })

    const controller = new AbortController()
    controller.abort()
    expect(await readSession({ fetchImpl: network, signal: controller.signal })).toEqual({
      kind: 'cancelled',
    })
  })
})

describe('登录 POST /auth/login', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('向固定站内路径提交账号与密码：不进 URL、不带 Authorization、同源 cookie', async () => {
    const { fetchImpl, calls } = recordingFetch(() => jsonResponse({ status: 'authenticated' }))

    const result = await login({ login: 'admin', password: 'correct horse battery' }, { fetchImpl })

    expect(result).toEqual({ kind: 'ok' })
    expect(calls).toHaveLength(1)
    const call = calls[0]!
    expect(call.input).toBe(`${AUTH_BASE}/login`)
    expect(call.input).not.toContain('correct')
    expect(call.init.method).toBe('POST')
    expect(call.init.credentials).toBe('same-origin')
    expect(call.init.cache).toBe('no-store')
    expect(headerNames(call.init)).not.toContain('authorization')
    expect(JSON.parse(String(call.init.body))).toEqual({
      login: 'admin',
      password: 'correct horse battery',
    })
  })

  it('不读取、不写入浏览器存储与 cookie', async () => {
    const setItem = vi.spyOn(Storage.prototype, 'setItem')
    const cookieSet = vi.spyOn(document, 'cookie', 'set')
    const { fetchImpl } = recordingFetch(() => jsonResponse({ status: 'authenticated' }))

    await login({ login: 'admin', password: 'x'.repeat(12) }, { fetchImpl })
    await readSession({ fetchImpl })
    await logout({ fetchImpl })

    expect(setItem).not.toHaveBeenCalled()
    expect(cookieSet).not.toHaveBeenCalled()
  })

  it.each([
    [401, 'credentials'],
    [400, 'invalid_request'],
    [403, 'forbidden'],
    [503, 'unavailable'],
    [500, 'unexpected'],
  ] as const)('HTTP %s 归为 %s', async (status, reason) => {
    const { fetchImpl } = recordingFetch(() => jsonResponse({ status: 'x' }, status))
    expect(await login({ login: 'admin', password: 'x'.repeat(12) }, { fetchImpl })).toMatchObject({
      kind: 'error',
      reason,
      status,
    })
  })

  it('429：限流单独归类，并读取 Retry-After 秒数', async () => {
    const { fetchImpl } = recordingFetch(() =>
      jsonResponse({ status: 'try_later' }, 429, { 'Retry-After': '60' }),
    )
    expect(await login({ login: 'admin', password: 'x'.repeat(12) }, { fetchImpl })).toEqual({
      kind: 'error',
      reason: 'rate_limited',
      status: 429,
      retryAfterSeconds: 60,
    })

    const noHeader = recordingFetch(() => jsonResponse({ status: 'try_later' }, 429))
    expect(
      await login({ login: 'admin', password: 'x'.repeat(12) }, { fetchImpl: noHeader.fetchImpl }),
    ).toMatchObject({ reason: 'rate_limited', retryAfterSeconds: undefined })

    const weird = recordingFetch(() =>
      jsonResponse({ status: 'try_later' }, 429, { 'Retry-After': 'Wed, 21 Oct 2026 07:28:00 GMT' }),
    )
    expect(
      await login({ login: 'admin', password: 'x'.repeat(12) }, { fetchImpl: weird.fetchImpl }),
    ).toMatchObject({ reason: 'rate_limited', retryAfterSeconds: undefined })
  })

  it('网络失败与超时与凭据错误、限流分开', async () => {
    const network = vi.fn(async () => {
      throw new TypeError('failed to fetch')
    }) as unknown as typeof fetch
    expect(await login({ login: 'a', password: 'b' }, { fetchImpl: network })).toEqual({
      kind: 'error',
      reason: 'network',
    })

    const hanging = vi.fn(
      (_input: RequestInfo | URL, init?: RequestInit) =>
        new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener('abort', () =>
            reject(new DOMException('aborted', 'AbortError')),
          )
        }),
    ) as unknown as typeof fetch
    expect(await login({ login: 'a', password: 'b' }, { fetchImpl: hanging, timeoutMs: 5 })).toEqual({
      kind: 'error',
      reason: 'timeout',
    })
  })

  it('错误结果与错误对象里不含密码或服务端正文', async () => {
    const secret = 'super-secret-passphrase'
    const { fetchImpl } = recordingFetch(() =>
      jsonResponse({ status: 'unauthenticated', echo: secret }, 401),
    )
    const result = await login({ login: 'admin', password: secret }, { fetchImpl })
    expect(JSON.stringify(result)).not.toContain(secret)
  })
})

describe('退出 POST /auth/logout', () => {
  it('204：服务端确认退出', async () => {
    const { fetchImpl, calls } = recordingFetch(() => new Response(null, { status: 204 }))
    expect(await logout({ fetchImpl })).toEqual({ kind: 'ok' })
    expect(calls[0]!.input).toBe(`${AUTH_BASE}/logout`)
    expect(calls[0]!.init.method).toBe('POST')
    expect(calls[0]!.init.credentials).toBe('same-origin')
    expect(headerNames(calls[0]!.init)).not.toContain('authorization')
  })

  it('401：会话本来就已失效，等同已退出', async () => {
    const { fetchImpl } = recordingFetch(() => jsonResponse({ status: 'unauthenticated' }, 401))
    expect(await logout({ fetchImpl })).toEqual({ kind: 'already_ended' })
  })

  it.each([
    [403, 'forbidden'],
    [503, 'unavailable'],
    [500, 'unexpected'],
  ] as const)('HTTP %s 不是确认：归为 %s', async (status, reason) => {
    const { fetchImpl } = recordingFetch(() => jsonResponse({ status: 'x' }, status))
    expect(await logout({ fetchImpl })).toEqual({ kind: 'error', reason, status })
  })

  it('网络失败不被当作已退出', async () => {
    const network = vi.fn(async () => {
      throw new TypeError('failed to fetch')
    }) as unknown as typeof fetch
    expect(await logout({ fetchImpl: network })).toEqual({ kind: 'error', reason: 'network' })
  })
})
