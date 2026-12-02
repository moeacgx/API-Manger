// 就绪检查客户端：同源 GET /api/v1/health/ready。
// 契约：200 + {"status":"ready"} 为已连接；503 + {"status":"not_ready"} 为后端未就绪。
// 其余情况（超时、网络失败、状态码或 JSON 不符合约定）一律归为错误，不抛出异常。
// 不记录、不回传响应正文和异常详情，避免把服务端内部信息带进界面或日志。

export const READINESS_ENDPOINT = '/api/v1/health/ready'
export const DEFAULT_TIMEOUT_MS = 5000

export type ReadinessErrorReason = 'timeout' | 'network' | 'invalid_response' | 'unexpected_status'

export type ReadinessResult =
  | { kind: 'ready' }
  | { kind: 'not_ready' }
  | { kind: 'error'; reason: ReadinessErrorReason; httpStatus?: number }
  | { kind: 'cancelled' }

export interface ReadinessOptions {
  /** 调用方取消信号：中止后返回 cancelled，不当作故障。 */
  signal?: AbortSignal
  /** 请求总超时（含读取响应体），默认 5 秒。 */
  timeoutMs?: number
  /** 测试时注入；默认使用全局 fetch。 */
  fetchImpl?: typeof fetch
}

type ReadinessStatus = 'ready' | 'not_ready'

function parseStatus(text: string): ReadinessStatus | null {
  try {
    const data: unknown = JSON.parse(text)
    if (typeof data === 'object' && data !== null && 'status' in data) {
      const status = (data as { status: unknown }).status
      if (status === 'ready' || status === 'not_ready') return status
    }
  } catch {
    // 非 JSON 内容按“响应不符合约定”处理。
  }
  return null
}

function interpret(httpStatus: number, text: string): ReadinessResult {
  if (httpStatus === 200) {
    return parseStatus(text) === 'ready'
      ? { kind: 'ready' }
      : { kind: 'error', reason: 'invalid_response', httpStatus }
  }
  if (httpStatus === 503) {
    return parseStatus(text) === 'not_ready'
      ? { kind: 'not_ready' }
      : { kind: 'error', reason: 'invalid_response', httpStatus }
  }
  return { kind: 'error', reason: 'unexpected_status', httpStatus }
}

export async function fetchReadiness(options: ReadinessOptions = {}): Promise<ReadinessResult> {
  const { signal, timeoutMs = DEFAULT_TIMEOUT_MS } = options
  const fetchImpl: typeof fetch = options.fetchImpl ?? ((input, init) => globalThis.fetch(input, init))

  if (signal?.aborted) return { kind: 'cancelled' }

  const controller = new AbortController()
  let timedOut = false
  const timer = setTimeout(() => {
    timedOut = true
    controller.abort()
  }, timeoutMs)
  const forwardAbort = () => controller.abort()
  signal?.addEventListener('abort', forwardAbort, { once: true })

  try {
    const response = await fetchImpl(READINESS_ENDPOINT, {
      method: 'GET',
      headers: { Accept: 'application/json' },
      cache: 'no-store',
      credentials: 'same-origin',
      signal: controller.signal,
    })
    const text = await response.text()
    return interpret(response.status, text)
  } catch {
    if (timedOut) return { kind: 'error', reason: 'timeout' }
    if (signal?.aborted) return { kind: 'cancelled' }
    return { kind: 'error', reason: 'network' }
  } finally {
    clearTimeout(timer)
    signal?.removeEventListener('abort', forwardAbort)
  }
}
