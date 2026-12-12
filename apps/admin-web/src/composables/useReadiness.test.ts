import { describe, expect, it, vi } from 'vitest'
import type { ReadinessResult } from '@/api/health'
import { useReadiness } from './useReadiness'

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((r) => {
    resolve = r
  })
  return { promise, resolve }
}

const fixedNow = () => new Date('2026-12-02T08:00:00Z')

describe('useReadiness', () => {
  it('创建后自动检查：先显示检查中，成功后变为已连接', async () => {
    const pending = deferred<ReadinessResult>()
    const check = vi.fn().mockReturnValue(pending.promise)
    const { state } = useReadiness({ check, now: fixedNow })

    expect(state.value.phase).toBe('loading')
    pending.resolve({ kind: 'ready' })
    await pending.promise
    await Promise.resolve()

    expect(state.value).toEqual({ phase: 'connected', checkedAt: fixedNow() })
    expect(check).toHaveBeenCalledTimes(1)
  })

  it('503 not_ready 与各类错误都映射为不可用，并带上原因', async () => {
    const check = vi
      .fn()
      .mockResolvedValueOnce({ kind: 'not_ready' })
      .mockResolvedValueOnce({ kind: 'error', reason: 'timeout' })
      .mockResolvedValueOnce({ kind: 'error', reason: 'unexpected_status', httpStatus: 502 })
    const { state, check: run } = useReadiness({ check, now: fixedNow, autoStart: false })

    await run()
    expect(state.value).toMatchObject({ phase: 'unavailable', reason: 'not_ready', httpStatus: 503 })
    await run()
    expect(state.value).toMatchObject({ phase: 'unavailable', reason: 'timeout' })
    await run()
    expect(state.value).toMatchObject({ phase: 'unavailable', reason: 'unexpected_status', httpStatus: 502 })
  })

  it('不可用后重试：回到检查中，成功后变为已连接', async () => {
    const second = deferred<ReadinessResult>()
    const check = vi
      .fn()
      .mockResolvedValueOnce({ kind: 'error', reason: 'network' })
      .mockReturnValueOnce(second.promise)
    const { state, check: retry } = useReadiness({ check, now: fixedNow, autoStart: false })

    await retry()
    expect(state.value.phase).toBe('unavailable')

    const running = retry()
    expect(state.value.phase).toBe('loading')
    second.resolve({ kind: 'ready' })
    await running
    expect(state.value.phase).toBe('connected')
  })

  it('过期响应被丢弃：旧请求晚于新请求返回时，不覆盖最新结果', async () => {
    const first = deferred<ReadinessResult>()
    const second = deferred<ReadinessResult>()
    const check = vi.fn().mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    const { state, check: run } = useReadiness({ check, now: fixedNow, autoStart: false })

    const firstRun = run()
    const secondRun = run()
    // 第二次检查发起时，第一次的请求应已被中止。
    expect(check.mock.calls[0]?.[0]?.signal?.aborted).toBe(true)
    expect(check.mock.calls[1]?.[0]?.signal?.aborted).toBe(false)

    second.resolve({ kind: 'ready' })
    await secondRun
    expect(state.value.phase).toBe('connected')

    first.resolve({ kind: 'not_ready' })
    await firstRun
    expect(state.value.phase).toBe('connected')
  })

  it('cancelled 结果不改变当前状态', async () => {
    const check = vi.fn().mockResolvedValue({ kind: 'cancelled' })
    const { state, check: run } = useReadiness({ check, autoStart: false })
    await run()
    expect(state.value.phase).toBe('loading')
  })

  it('stop 会中止在途请求，之后到达的结果不再写入状态', async () => {
    const pending = deferred<ReadinessResult>()
    const check = vi.fn().mockReturnValue(pending.promise)
    const { state, check: run, stop } = useReadiness({ check, autoStart: false })

    const running = run()
    stop()
    expect(check.mock.calls[0]?.[0]?.signal?.aborted).toBe(true)

    pending.resolve({ kind: 'ready' })
    await running
    expect(state.value.phase).toBe('loading')
  })
})
