import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { fetchReadiness, type ReadinessErrorReason, type ReadinessResult } from '@/api/health'

export type UnavailableReason = 'not_ready' | ReadinessErrorReason

export type ReadinessView =
  | { phase: 'loading' }
  | { phase: 'connected'; checkedAt: Date }
  | { phase: 'unavailable'; reason: UnavailableReason; httpStatus?: number; checkedAt: Date }

export interface UseReadinessOptions {
  /** 测试时注入检查函数。 */
  check?: typeof fetchReadiness
  timeoutMs?: number
  now?: () => Date
  /** 默认创建后立即检查一次。 */
  autoStart?: boolean
}

export function useReadiness(options: UseReadinessOptions = {}) {
  const checkFn = options.check ?? fetchReadiness
  const now = options.now ?? (() => new Date())

  const state = shallowRef<ReadinessView>({ phase: 'loading' })
  // 每次检查递增序号：只有最新一次的结果才允许写入状态，过期响应直接丢弃。
  let sequence = 0
  let controller: AbortController | null = null

  function apply(result: ReadinessResult) {
    const checkedAt = now()
    switch (result.kind) {
      case 'ready':
        state.value = { phase: 'connected', checkedAt }
        break
      case 'not_ready':
        state.value = { phase: 'unavailable', reason: 'not_ready', httpStatus: 503, checkedAt }
        break
      case 'error':
        state.value = {
          phase: 'unavailable',
          reason: result.reason,
          httpStatus: result.httpStatus,
          checkedAt,
        }
        break
      case 'cancelled':
        break
    }
  }

  /** 发起检查；重试与手动复查共用同一入口，会中止仍在进行的上一次请求。 */
  async function check(): Promise<void> {
    controller?.abort()
    const current = new AbortController()
    controller = current
    const id = ++sequence
    state.value = { phase: 'loading' }

    const result = await checkFn({ signal: current.signal, timeoutMs: options.timeoutMs })
    if (id !== sequence) return
    apply(result)
  }

  function stop() {
    sequence++
    controller?.abort()
    controller = null
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoStart !== false) void check()

  return { state, check, stop }
}
