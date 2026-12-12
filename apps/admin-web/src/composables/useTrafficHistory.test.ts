import { describe, expect, it, vi } from 'vitest'
import { rotateSessionEpoch, sessionEpoch } from '@/api/session-guard'
import {
  HISTORY_LIMIT,
  TARGETS_LIMIT,
  TrafficApiError,
  type TrafficApi,
  type TrafficCursor,
  type TrafficHistoryPage,
  type TrafficObservation,
  type TrafficState,
  type TrafficTarget,
} from '@/api/traffic'
import { useTrafficHistory } from './useTrafficHistory'

function target(key: string, overrides: Partial<TrafficTarget> = {}): TrafficTarget {
  return {
    target: key,
    instance: { id: '7', label: '主实例' },
    group: 'g-plus',
    requested_model: 'gpt-5',
    ...overrides,
  }
}

function observation(id: number, state: TrafficState = 'Observed', metrics = false): TrafficObservation {
  return {
    id,
    window: { start: 1_700_000_000 + id * 10, end: 1_700_000_000 + id * 10 + 5 },
    generation: 1,
    source: 'newapi_live',
    source_commit: '16e54faa',
    requested_source: 'same_origin_read',
    received_at: 1_700_000_000 + id * 10 + 6,
    state,
    late: false,
    conflicting: false,
    complete: false,
    suitability: 'AggregateOnly',
    metrics: metrics
      ? {
          attempts: 0,
          attempt_eligible: 0,
          successes: 0,
          failures: 0,
          cancelled: 0,
          quality_eligible: 0,
          quality_successes: 0,
          upstream_calls: 0,
          upstream_status_samples: 0,
          upstream_429: 0,
          upstream_4xx: 0,
          upstream_5xx: 0,
          latency_samples: 0,
          avg_latency_ms: null,
          p95_latency_ms: null,
          ttft_samples: 0,
          avg_ttft_ms: null,
          p95_ttft_ms: null,
          live_events: 0,
          legacy_events: 0,
          minimum_samples: 20,
          sample_sufficient: false,
        }
      : null,
    metadata: {} as unknown as TrafficObservation['metadata'],
    reasons: [],
  }
}

function page(
  items: TrafficObservation[],
  state: TrafficState = 'Observed',
  next: TrafficCursor | null = null,
): TrafficHistoryPage {
  return { items, next, state, complete: false, suitability: 'AggregateOnly' }
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function fakeApi() {
  const fetchTargets = vi.fn()
  const fetchHistory = vi.fn()
  const api = { fetchTargets, fetchHistory } as unknown as TrafficApi
  return { api, fetchTargets, fetchHistory }
}

const cursor: TrafficCursor = {
  scope: 'abc123',
  target: 'a',
  end: 1_700_000_030,
  start: 1_700_000_000,
  id: 1,
  ceiling: 41,
}

async function settle() {
  await Promise.resolve()
  await Promise.resolve()
  await Promise.resolve()
}

describe('useTrafficHistory', () => {
  it('autoLoad=false 不发请求；显式读取目标后只接受返回的 selector', async () => {
    const { api, fetchTargets, fetchHistory } = fakeApi()
    fetchTargets.mockResolvedValue({ items: [target('a'), target('b')], next: null })
    fetchHistory.mockResolvedValue(page([observation(1)]))
    const traffic = useTrafficHistory({ api, autoLoad: false })

    expect(fetchTargets).not.toHaveBeenCalled()
    await traffic.loadTargets()
    expect(fetchTargets).toHaveBeenCalledWith(
      { limit: TARGETS_LIMIT },
      expect.objectContaining({ signal: expect.any(AbortSignal) }),
    )
    expect(traffic.targets.value.phase).toBe('ready')

    traffic.selectTarget('not-returned')
    expect(fetchHistory).not.toHaveBeenCalled()

    traffic.selectTarget('b')
    await Promise.resolve()
    expect(fetchHistory).toHaveBeenCalledTimes(1)
    expect(fetchHistory).toHaveBeenCalledWith(
      'b',
      { limit: HISTORY_LIMIT },
      expect.objectContaining({ signal: expect.any(AbortSignal) }),
    )
  })

  it('相同标签但不同 scope 的目标仍按 target 键区分', async () => {
    const { api, fetchTargets, fetchHistory } = fakeApi()
    const shared = { instance: { id: '8', label: '同一实例' }, group: 'g', requested_model: 'm' }
    fetchTargets.mockResolvedValue({
      items: [target('a', shared), target('b', shared)],
      next: null,
    })
    fetchHistory.mockResolvedValue(page([observation(2)]))
    const traffic = useTrafficHistory({ api, autoLoad: false })
    await traffic.loadTargets()

    traffic.selectTarget('b')
    await Promise.resolve()
    expect(fetchHistory).toHaveBeenCalledWith('b', { limit: HISTORY_LIMIT }, expect.anything())
    expect(traffic.history.value.target).toBe('b')
  })

  it('第一页摘要只取第一页；续页使用服务端游标原样追加，不改变摘要', async () => {
    const { api, fetchTargets, fetchHistory } = fakeApi()
    fetchTargets.mockResolvedValue({ items: [target('a')], next: null })
    fetchHistory.mockResolvedValueOnce(page([observation(1, 'Observed')], 'Observed', cursor))
    const traffic = useTrafficHistory({ api, autoLoad: false })
    await traffic.loadTargets()
    traffic.selectTarget('a')
    await Promise.resolve()

    expect(traffic.history.value.summary?.pageState).toBe('Observed')
    expect(traffic.history.value.summary?.first?.id).toBe(1)
    expect(traffic.history.value.next).toStrictEqual(cursor)

    fetchHistory.mockResolvedValueOnce(page([observation(2, 'Stale')], 'Stale', null))
    await traffic.loadMoreHistory()

    expect(fetchHistory).toHaveBeenLastCalledWith(
      'a',
      { limit: HISTORY_LIMIT, cursor },
      expect.objectContaining({ signal: expect.any(AbortSignal) }),
    )
    expect(traffic.history.value.items.map((item) => item.id)).toEqual([1, 2])
    expect(traffic.history.value.summary?.pageState).toBe('Observed')
    expect(traffic.history.value.summary?.first?.id).toBe(1)
    expect(traffic.history.value.lastPageState).toBe('Stale')
    expect(traffic.history.value.next).toBeNull()
  })

  it('续页返回相同游标且没有新行时停止，避免无限翻页', async () => {
    const { api, fetchTargets, fetchHistory } = fakeApi()
    fetchTargets.mockResolvedValue({ items: [target('a')], next: null })
    fetchHistory.mockResolvedValueOnce(page([observation(1)], 'Observed', cursor))
    const traffic = useTrafficHistory({ api, autoLoad: false })
    await traffic.loadTargets()
    traffic.selectTarget('a')
    await Promise.resolve()

    fetchHistory.mockResolvedValueOnce(page([], 'EndOfPage', cursor))
    await traffic.loadMoreHistory()

    expect(traffic.history.value.items).toHaveLength(1)
    expect(traffic.history.value.next).toBeNull()
    expect(traffic.history.value.lastPageState).toBe('EndOfPage')
  })

  it('切换选择会取消旧请求，旧选择迟到的数据不会写进新选择', async () => {
    const { api, fetchTargets, fetchHistory } = fakeApi()
    fetchTargets.mockResolvedValue({ items: [target('a'), target('b')], next: null })
    const first = deferred<TrafficHistoryPage>()
    const second = deferred<TrafficHistoryPage>()
    fetchHistory.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    const traffic = useTrafficHistory({ api, autoLoad: false })
    await traffic.loadTargets()

    traffic.selectTarget('a')
    traffic.selectTarget('b')
    second.resolve(page([observation(2)]))
    await Promise.resolve()
    first.resolve(page([observation(1)]))
    await Promise.resolve()
    await Promise.resolve()

    expect(traffic.history.value.target).toBe('b')
    expect(traffic.history.value.items.map((item) => item.id)).toEqual([2])
  })

  it('KeepAlive 停用会中止在途读取；重新激活不自动请求', async () => {
    const { api, fetchTargets, fetchHistory } = fakeApi()
    fetchTargets.mockResolvedValue({ items: [target('a')], next: null })
    const pending = deferred<TrafficHistoryPage>()
    fetchHistory.mockReturnValue(pending.promise)
    const traffic = useTrafficHistory({ api, autoLoad: false })
    await traffic.loadTargets()

    traffic.selectTarget('a')
    traffic.deactivate()
    pending.resolve(page([observation(1)]))
    await Promise.resolve()
    await Promise.resolve()

    expect(traffic.history.value.items).toHaveLength(0)
    expect(traffic.history.value.phase).toBe('idle')
    expect(traffic.history.value.interrupted).toBe(true)

    traffic.activate()
    await Promise.resolve()
    expect(fetchHistory).toHaveBeenCalledTimes(1)
    expect(traffic.pausedNotice.value).not.toBeNull()
  })

  it('会话代际变化后迟到的响应被丢弃，旧数据清空并提示重新读取', async () => {
    const { api, fetchTargets, fetchHistory } = fakeApi()
    fetchTargets.mockResolvedValue({ items: [target('a')], next: null })
    const pending = deferred<TrafficHistoryPage>()
    fetchHistory.mockReturnValue(pending.promise)
    const traffic = useTrafficHistory({ api, autoLoad: false })
    await traffic.loadTargets()
    traffic.selectTarget('a')

    rotateSessionEpoch()
    pending.resolve(page([observation(1)]))
    await Promise.resolve()
    await Promise.resolve()

    expect(traffic.history.value.target).toBeNull()
    expect(traffic.history.value.items).toHaveLength(0)
    expect(traffic.targets.value.items).toHaveLength(0)
    expect(traffic.sessionNotice.value).not.toBeNull()
  })

  it('403 清空已显示的记录；409 要求显式恢复；503 区分关闭与不可用', async () => {
    const { api, fetchTargets, fetchHistory } = fakeApi()
    fetchTargets.mockResolvedValue({ items: [target('a'), target('b'), target('c')], next: null })
    fetchHistory.mockResolvedValueOnce(page([observation(1)], 'Observed', cursor))
    const traffic = useTrafficHistory({ api, autoLoad: false })
    await traffic.loadTargets()
    traffic.selectTarget('a')
    await Promise.resolve()
    expect(traffic.history.value.items).toHaveLength(1)

    // 续页 403：之前显示的数据属于已撤销的范围，必须清空。
    fetchHistory.mockRejectedValueOnce(new TrafficApiError('forbidden', 403))
    await traffic.loadMoreHistory()
    expect(traffic.history.value.items).toHaveLength(0)
    expect(traffic.history.value.phase).toBe('error')
    expect(traffic.history.value.summary).toBeNull()

    fetchHistory.mockRejectedValueOnce(
      new TrafficApiError('conflict', 409, 'scope_changed'),
    )
    traffic.selectTarget('b')
    await Promise.resolve()
    expect(traffic.history.value.items).toHaveLength(0)
    expect(traffic.history.value.phase).toBe('error')

    fetchTargets.mockResolvedValueOnce({ items: [target('b')], next: null })
    traffic.refreshTargets()
    await Promise.resolve()
    expect(fetchTargets).toHaveBeenCalledTimes(2)
    expect(traffic.history.value.target).toBeNull()

    fetchHistory.mockRejectedValueOnce(new TrafficApiError('disabled', 503))
    traffic.selectTarget('b')
    await Promise.resolve()
    expect(traffic.history.value.phase).toBe('error')
    expect((traffic.history.value.error as TrafficApiError).kind).toBe('disabled')
  })

  it('没有已授权目标、目标 403 与取消错误都有明确状态', async () => {
    const empty = fakeApi()
    empty.fetchTargets.mockResolvedValue({ items: [], next: null })
    const emptyTraffic = useTrafficHistory({ api: empty.api, autoLoad: false })
    await emptyTraffic.loadTargets()
    expect(emptyTraffic.targets.value.phase).toBe('ready')
    expect(emptyTraffic.targets.value.items).toHaveLength(0)

    const denied = fakeApi()
    denied.fetchTargets.mockRejectedValue(new TrafficApiError('forbidden', 403))
    const deniedTraffic = useTrafficHistory({ api: denied.api, autoLoad: false })
    await deniedTraffic.loadTargets()
    expect(deniedTraffic.targets.value.phase).toBe('error')
    expect(deniedTraffic.targets.value.items).toHaveLength(0)

    const cancelled = fakeApi()
    cancelled.fetchTargets.mockResolvedValue({ items: [target('a')], next: null })
    cancelled.fetchHistory.mockRejectedValue(new TrafficApiError('cancelled'))
    const cancelledTraffic = useTrafficHistory({ api: cancelled.api, autoLoad: false })
    await cancelledTraffic.loadTargets()
    cancelledTraffic.selectTarget('a')
    await Promise.resolve()
    await Promise.resolve()
    expect(cancelledTraffic.history.value.phase).toBe('idle')
    expect(cancelledTraffic.history.value.interrupted).toBe(true)
  })

  describe('被后端拒绝的续页（HTTP 422 invalid_query）', () => {
    const rejected = () => new TrafficApiError('rejected', 422, 'invalid_query')

    async function withTargetsContinuation() {
      const fx = fakeApi()
      fx.fetchTargets.mockResolvedValueOnce({
        items: [target('a'), target('b')],
        next: { after: 'b' },
      })
      fx.fetchHistory.mockResolvedValue(page([observation(1)], 'Observed', cursor))
      const traffic = useTrafficHistory({ api: fx.api, autoLoad: false })
      await traffic.loadTargets()
      traffic.selectTarget('a')
      await settle()
      expect(traffic.history.value.items).toHaveLength(1)
      return { ...fx, traffic }
    }

    it('目标续页被拒绝：清空目标、游标、选择与历史，不结束会话；只能显式重新读取第一页', async () => {
      const { fetchTargets, traffic } = await withTargetsContinuation()
      const epochBefore = sessionEpoch()

      fetchTargets.mockRejectedValueOnce(rejected())
      await traffic.loadMoreTargets()

      expect(fetchTargets).toHaveBeenLastCalledWith(
        { limit: TARGETS_LIMIT, cursor: { after: 'b' } },
        expect.anything(),
      )
      expect(traffic.targets.value.phase).toBe('error')
      expect((traffic.targets.value.error as TrafficApiError).kind).toBe('rejected')
      expect(traffic.targets.value.items).toHaveLength(0)
      expect(traffic.targets.value.next).toBeNull()
      expect(traffic.history.value.target).toBeNull()
      expect(traffic.history.value.items).toHaveLength(0)
      expect(traffic.history.value.summary).toBeNull()
      expect(traffic.history.value.next).toBeNull()
      expect(sessionEpoch()).toBe(epochBefore)
      expect(traffic.sessionNotice.value).toBeNull()

      // 没有自动恢复：不再有请求发出。
      await settle()
      expect(fetchTargets).toHaveBeenCalledTimes(2)

      fetchTargets.mockResolvedValueOnce({ items: [target('c')], next: null })
      traffic.refreshTargets()
      await settle()
      expect(fetchTargets).toHaveBeenCalledTimes(3)
      expect(fetchTargets).toHaveBeenLastCalledWith({ limit: TARGETS_LIMIT }, expect.anything())
      expect(traffic.targets.value.phase).toBe('ready')
      expect(traffic.targets.value.items.map((item) => item.target)).toEqual(['c'])
      expect(traffic.history.value.target).toBeNull()
      expect(sessionEpoch()).toBe(epochBefore)
    })

    it('目标续页被拒绝：在途的历史读取迟到响应被作废', async () => {
      const fx = fakeApi()
      fx.fetchTargets.mockResolvedValueOnce({ items: [target('a')], next: { after: 'a' } })
      const pendingHistory = deferred<TrafficHistoryPage>()
      fx.fetchHistory.mockReturnValueOnce(pendingHistory.promise)
      const traffic = useTrafficHistory({ api: fx.api, autoLoad: false })
      await traffic.loadTargets()
      traffic.selectTarget('a')

      fx.fetchTargets.mockRejectedValueOnce(rejected())
      await traffic.loadMoreTargets()
      pendingHistory.resolve(page([observation(9)]))
      await settle()

      expect(traffic.history.value.target).toBeNull()
      expect(traffic.history.value.items).toHaveLength(0)
      expect(traffic.targets.value.items).toHaveLength(0)
    })

    it('旧的目标续页 422 迟到时，不会清掉已经显式重新读取的新目标列表', async () => {
      const fx = fakeApi()
      fx.fetchTargets.mockResolvedValueOnce({ items: [target('a')], next: { after: 'a' } })
      const traffic = useTrafficHistory({ api: fx.api, autoLoad: false })
      await traffic.loadTargets()

      const lateMore = deferred<never>()
      fx.fetchTargets.mockReturnValueOnce(lateMore.promise)
      const pending = traffic.loadMoreTargets()
      fx.fetchTargets.mockResolvedValueOnce({ items: [target('z')], next: null })
      traffic.refreshTargets()
      await settle()
      lateMore.reject(rejected())
      await pending
      await settle()

      expect(traffic.targets.value.phase).toBe('ready')
      expect(traffic.targets.value.items.map((item) => item.target)).toEqual(['z'])
    })

    it('历史续页被拒绝：清掉该目标的旧记录、摘要与游标，保留目标列表；显式从第一页恢复且不带旧游标', async () => {
      const { fetchTargets, fetchHistory, traffic } = await withTargetsContinuation()
      const targetsBefore = traffic.targets.value

      fetchHistory.mockRejectedValueOnce(rejected())
      await traffic.loadMoreHistory()

      expect(fetchHistory).toHaveBeenLastCalledWith(
        'a',
        { limit: HISTORY_LIMIT, cursor },
        expect.anything(),
      )
      expect(traffic.history.value.phase).toBe('error')
      expect(traffic.history.value.target).toBe('a')
      expect((traffic.history.value.error as TrafficApiError).kind).toBe('rejected')
      expect(traffic.history.value.items).toHaveLength(0)
      expect(traffic.history.value.summary).toBeNull()
      expect(traffic.history.value.next).toBeNull()
      expect(traffic.history.value.moreError).toBeNull()
      // 无关的选择数据保持不变，也没有自动重新读取。
      expect(traffic.targets.value).toBe(targetsBefore)
      expect(fetchTargets).toHaveBeenCalledTimes(1)
      await settle()
      expect(fetchHistory).toHaveBeenCalledTimes(2)

      fetchHistory.mockResolvedValueOnce(page([observation(5)], 'Observed', null))
      traffic.reloadHistory()
      await settle()
      expect(fetchHistory).toHaveBeenCalledTimes(3)
      expect(fetchHistory).toHaveBeenLastCalledWith('a', { limit: HISTORY_LIMIT }, expect.anything())
      expect(traffic.history.value.phase).toBe('ready')
      expect(traffic.history.value.items.map((item) => item.id)).toEqual([5])
      expect(traffic.history.value.next).toBeNull()
    })

    it('历史续页 422 迟到：切换到别的目标、停用之后都不写入', async () => {
      const { fetchHistory, traffic } = await withTargetsContinuation()

      // 已切换到 b：旧目标 a 的 422 不能清掉 b。
      const lateA = deferred<TrafficHistoryPage>()
      fetchHistory.mockReturnValueOnce(lateA.promise)
      const pendingA = traffic.loadMoreHistory()
      fetchHistory.mockResolvedValueOnce(page([observation(20)], 'Observed', null))
      traffic.selectTarget('b')
      await settle()
      lateA.reject(rejected())
      await pendingA
      await settle()
      expect(traffic.history.value.target).toBe('b')
      expect(traffic.history.value.phase).toBe('ready')
      expect(traffic.history.value.items.map((item) => item.id)).toEqual([20])

      // 停用：迟到的 422 被丢弃，不产生错误状态。
      fetchHistory.mockResolvedValueOnce(
        page([observation(30)], 'Observed', { ...cursor, target: 'b' }),
      )
      traffic.reloadHistory()
      await settle()
      const lateB = deferred<TrafficHistoryPage>()
      fetchHistory.mockReturnValueOnce(lateB.promise)
      const pendingB = traffic.loadMoreHistory()
      traffic.deactivate()
      lateB.reject(rejected())
      await pendingB
      await settle()
      expect(traffic.history.value.phase).not.toBe('error')
      expect(traffic.history.value.error).toBeNull()
    })

    it('瞬时失败不当作被拒绝：503 / 网络 / 本地校验失败保留已有记录与游标，可原样重试', async () => {
      for (const failure of [
        new TrafficApiError('unavailable', 503, 'traffic_history_unavailable'),
        new TrafficApiError('network'),
        new TrafficApiError('invalid'),
      ]) {
        const { fetchTargets, fetchHistory, traffic } = await withTargetsContinuation()

        fetchHistory.mockRejectedValueOnce(failure)
        await traffic.loadMoreHistory()
        expect(traffic.history.value.phase).toBe('ready')
        expect(traffic.history.value.items).toHaveLength(1)
        expect(traffic.history.value.summary?.first?.id).toBe(1)
        expect(traffic.history.value.next).toStrictEqual(cursor)
        expect(traffic.history.value.moreError).toBe(failure)

        fetchHistory.mockResolvedValueOnce(page([observation(2)], 'Observed', null))
        await traffic.loadMoreHistory()
        expect(fetchHistory).toHaveBeenLastCalledWith(
          'a',
          { limit: HISTORY_LIMIT, cursor },
          expect.anything(),
        )
        expect(traffic.history.value.items.map((item) => item.id)).toEqual([1, 2])
        expect(traffic.history.value.moreError).toBeNull()

        fetchTargets.mockRejectedValueOnce(failure)
        await traffic.loadMoreTargets()
        expect(traffic.targets.value.phase).toBe('ready')
        expect(traffic.targets.value.items.map((item) => item.target)).toEqual(['a', 'b'])
        expect(traffic.targets.value.next).toStrictEqual({ after: 'b' })
        expect(traffic.targets.value.moreError).toBe(failure)
        expect(traffic.history.value.target).toBe('a')
        expect(traffic.history.value.items).toHaveLength(2)
      }
    })

    it('目标续页 403 / 409 仍然清空目标与历史（既有行为不变）', async () => {
      for (const status of [403, 409] as const) {
        const { fetchTargets, traffic } = await withTargetsContinuation()
        fetchTargets.mockRejectedValueOnce(
          status === 403
            ? new TrafficApiError('forbidden', 403)
            : new TrafficApiError('conflict', 409, 'scope_changed'),
        )
        await traffic.loadMoreTargets()
        expect(traffic.targets.value.phase).toBe('error')
        expect(traffic.targets.value.items).toHaveLength(0)
        expect(traffic.history.value.target).toBeNull()
      }
    })
  })
})
