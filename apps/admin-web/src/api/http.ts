// 同源请求的共用传输层。
//
// 身份只来自浏览器随同源请求自动携带的 HttpOnly cookie：
// - 不读取、不存储、不拼接任何令牌；请求里不会出现 Authorization 头。
// - 受保护请求（目录、入库）按当前会话代际发出：代际结束后请求被取消，
//   晚到的响应不返回给调用方；401 会通知会话层（仅限当前代际），403 只作为状态返回。
// 这里不记录、不回显请求或响应正文。

import { reportUnauthorized, sessionEpoch, sessionSignal } from './session-guard'

export type TransportFailure = 'network' | 'timeout' | 'cancelled'

export class TransportError extends Error {
  readonly failure: TransportFailure

  constructor(failure: TransportFailure) {
    super(failure)
    this.name = 'TransportError'
    this.failure = failure
  }
}

export interface RawResponse {
  status: number
  ok: boolean
  text: string
  /** Retry-After 头原值；只有限流提示会用到。 */
  retryAfter: string | null
}

export interface SendOptions {
  method?: 'GET' | 'POST' | 'PUT' | 'DELETE'
  body?: unknown
  signal?: AbortSignal
  /** 额外请求头（如 Idempotency-Key）；传输层仍不带 Authorization。 */
  headers?: Record<string, string>
  timeoutMs: number
  fetchImpl?: typeof fetch
}

async function sendCore(
  url: string,
  options: SendOptions,
  scope?: AbortSignal,
): Promise<RawResponse> {
  const { signal, timeoutMs } = options
  const fetchImpl: typeof fetch =
    options.fetchImpl ?? ((input, init) => globalThis.fetch(input, init))

  if (signal?.aborted || scope?.aborted) throw new TransportError('cancelled')

  const controller = new AbortController()
  let timedOut = false
  const timer = setTimeout(() => {
    timedOut = true
    controller.abort()
  }, timeoutMs)
  const forwardAbort = () => controller.abort()
  signal?.addEventListener('abort', forwardAbort, { once: true })
  scope?.addEventListener('abort', forwardAbort, { once: true })

  const headers: Record<string, string> = { Accept: 'application/json' }
  for (const [name, value] of Object.entries(options.headers ?? {})) {
    // 身份只来自同源 cookie：任何调用方都不能经这里带入 Authorization 或 Cookie。
    const lower = name.toLowerCase()
    if (lower === 'authorization' || lower === 'cookie') continue
    headers[name] = value
  }
  if (options.body !== undefined) headers['Content-Type'] = 'application/json'

  try {
    const response = await fetchImpl(url, {
      method: options.method ?? 'GET',
      headers,
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
      cache: 'no-store',
      credentials: 'same-origin',
      signal: controller.signal,
    })
    const text = response.status === 204 ? '' : await response.text()
    return {
      status: response.status,
      ok: response.ok,
      text,
      retryAfter: response.headers?.get('Retry-After') ?? null,
    }
  } catch (error) {
    if (error instanceof TransportError) throw error
    if (timedOut) throw new TransportError('timeout')
    if (signal?.aborted || scope?.aborted) throw new TransportError('cancelled')
    throw new TransportError('network')
  } finally {
    clearTimeout(timer)
    signal?.removeEventListener('abort', forwardAbort)
    scope?.removeEventListener('abort', forwardAbort)
  }
}

/** 登录、退出与会话查询使用：不绑定会话代际。 */
export function sendIdentity(url: string, options: SendOptions): Promise<RawResponse> {
  return sendCore(url, options)
}

/** 目录与入库使用：绑定当前会话代际。 */
export async function sendProtected(url: string, options: SendOptions): Promise<RawResponse> {
  const startedIn = sessionEpoch()
  const response = await sendCore(url, options, sessionSignal())
  // 会话代际已变化（退出、换人、401 清理）：旧响应一律丢弃，不进入新会话。
  if (startedIn !== sessionEpoch()) throw new TransportError('cancelled')
  // 401：结束本代际、取消其余在途请求，并通知会话层返回登录。
  if (response.status === 401) reportUnauthorized(startedIn)
  return response
}

/** 取服务端 {"error":{"message"}}；解析失败只保留状态码，不把原文带进界面。 */
export function readErrorMessage(text: string): string | undefined {
  if (!text) return undefined
  try {
    const data: unknown = JSON.parse(text)
    if (typeof data === 'object' && data !== null && 'error' in data) {
      const error = (data as { error: unknown }).error
      if (typeof error === 'object' && error !== null && 'message' in error) {
        const message = (error as { message: unknown }).message
        if (typeof message === 'string' && message.trim()) return message
      }
    }
  } catch {
    // 忽略：不把响应原文带进界面。
  }
  return undefined
}

/** 取服务端 {"error":{"code"}}：409 要区分 conflict 与 stale_context，504 要认出 provider_timeout。 */
export function readErrorCode(text: string): string | undefined {
  if (!text) return undefined
  try {
    const data: unknown = JSON.parse(text)
    if (typeof data === 'object' && data !== null && 'error' in data) {
      const error = (data as { error: unknown }).error
      if (typeof error === 'object' && error !== null && 'code' in error) {
        const code = (error as { code: unknown }).code
        if (typeof code === 'string' && /^[a-z_]{1,64}$/.test(code)) return code
      }
    }
  } catch {
    // 忽略：解析失败只保留状态码。
  }
  return undefined
}
