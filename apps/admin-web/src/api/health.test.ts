import { describe, expect, it, vi } from 'vitest'
import { fetchReadiness, READINESS_ENDPOINT } from './health'

function reply(status: number, body: string) {
  return vi.fn<typeof fetch>().mockResolvedValue(new Response(body, { status }))
}

// 只在收到中止信号时才结束的请求，用来模拟无响应的后端。
function hangUntilAborted(): typeof fetch {
  return (_input, init) =>
    new Promise((_resolve, reject) => {
      init?.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')))
    })
}

describe('fetchReadiness', () => {
  it('200 且 status 为 ready 时判定为已就绪，并按约定发起同源 GET', async () => {
    const fetchImpl = reply(200, '{"status":"ready"}')
    await expect(fetchReadiness({ fetchImpl })).resolves.toEqual({ kind: 'ready' })
    expect(fetchImpl).toHaveBeenCalledTimes(1)
    expect(fetchImpl).toHaveBeenCalledWith(
      READINESS_ENDPOINT,
      expect.objectContaining({ method: 'GET', cache: 'no-store', credentials: 'same-origin' }),
    )
  })

  it('503 且 status 为 not_ready 时判定为后端未就绪', async () => {
    const fetchImpl = reply(503, '{"status":"not_ready"}')
    await expect(fetchReadiness({ fetchImpl })).resolves.toEqual({ kind: 'not_ready' })
  })

  it('200 但 JSON 无法解析时归为响应不符合约定', async () => {
    const fetchImpl = reply(200, '<html>bad gateway</html>')
    await expect(fetchReadiness({ fetchImpl })).resolves.toEqual({
      kind: 'error',
      reason: 'invalid_response',
      httpStatus: 200,
    })
  })

  it('状态码与 status 字段互相矛盾时不当作就绪', async () => {
    await expect(fetchReadiness({ fetchImpl: reply(200, '{"status":"not_ready"}') })).resolves.toMatchObject({
      kind: 'error',
      reason: 'invalid_response',
    })
    await expect(fetchReadiness({ fetchImpl: reply(503, '{"status":"ready"}') })).resolves.toMatchObject({
      kind: 'error',
      reason: 'invalid_response',
    })
    await expect(fetchReadiness({ fetchImpl: reply(200, '{"status":"ok"}') })).resolves.toMatchObject({
      kind: 'error',
      reason: 'invalid_response',
    })
  })

  it('约定之外的状态码归为意外状态，并保留状态码', async () => {
    const fetchImpl = reply(500, '{"status":"ready"}')
    await expect(fetchReadiness({ fetchImpl })).resolves.toEqual({
      kind: 'error',
      reason: 'unexpected_status',
      httpStatus: 500,
    })
  })

  it('网络失败归为 network，且不向外抛出异常', async () => {
    const fetchImpl = vi.fn<typeof fetch>().mockRejectedValue(new TypeError('Failed to fetch'))
    await expect(fetchReadiness({ fetchImpl })).resolves.toEqual({ kind: 'error', reason: 'network' })
  })

  it('超过超时时间无响应时归为 timeout，并中止底层请求', async () => {
    let seen: AbortSignal | undefined
    const inner = hangUntilAborted()
    const fetchImpl: typeof fetch = (input, init) => {
      seen = init?.signal ?? undefined
      return inner(input, init)
    }
    await expect(fetchReadiness({ fetchImpl, timeoutMs: 20 })).resolves.toEqual({
      kind: 'error',
      reason: 'timeout',
    })
    expect(seen?.aborted).toBe(true)
  })

  it('调用方取消时返回 cancelled，不当作故障', async () => {
    const caller = new AbortController()
    const pending = fetchReadiness({ fetchImpl: hangUntilAborted(), signal: caller.signal, timeoutMs: 2000 })
    caller.abort()
    await expect(pending).resolves.toEqual({ kind: 'cancelled' })
  })

  it('调用前信号已中止时不发起请求', async () => {
    const caller = new AbortController()
    caller.abort()
    const fetchImpl = reply(200, '{"status":"ready"}')
    await expect(fetchReadiness({ fetchImpl, signal: caller.signal })).resolves.toEqual({ kind: 'cancelled' })
    expect(fetchImpl).not.toHaveBeenCalled()
  })
})
