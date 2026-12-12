import { flushPromises } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  FinanceApiError,
  parseDetail,
  parseHome,
  parseTargetPage,
  type FinanceApi,
  type FinanceDetail,
  type FinanceHome,
  type FinanceTargetPage,
} from '@/api/finance'
import { reportUnauthorized, rotateSessionEpoch, sessionEpoch } from '@/api/session-guard'
import {
  homePayload,
  insufficientDetail,
  targetPage,
} from '@/components/finance/finance-fixtures'
import { useFinance } from '@/composables/useFinance'

// 状态机测试：选择变化、分页游标、KeepAlive 停用、会话代际与 401 的栅栏。

function page(selectors: string[], next: string | null = null): FinanceTargetPage {
  return parseTargetPage(targetPage(selectors, next))
}

function detail(target: string): FinanceDetail {
  return parseDetail(insufficientDetail(target))
}

function home(targets: string[]): FinanceHome {
  return parseHome(homePayload(targets.map((target) => insufficientDetail(target))))
}

interface Deferred<T> {
  promise: Promise<T>
  resolve: (value: T) => void
  reject: (error: unknown) => void
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void
  let reject!: (error: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function makeApi(overrides: Partial<Record<keyof FinanceApi, ReturnType<typeof vi.fn>>> = {}) {
  return {
    fetchTargets: vi.fn().mockResolvedValue(page(['a', 'b', 'c'])),
    fetchDetail: vi.fn((target: string) => Promise.resolve(detail(target))),
    fetchHome: vi.fn((targets: readonly string[]) => Promise.resolve(home([...targets]))),
    ...overrides,
  }
}

function asApi(api: ReturnType<typeof makeApi>): FinanceApi {
  return api as unknown as FinanceApi
}

async function settle() {
  await flushPromises()
  await flushPromises()
}

afterEach(() => {
  rotateSessionEpoch()
})

describe('useFinance：载入与选择', () => {
  it('只读取目标列表；没有被选中的目标时不请求任何详情，也不轮询', async () => {
    vi.useFakeTimers()
    try {
      const api = makeApi()
      const finance = useFinance({ api: asApi(api) })
      await settle()
      expect(finance.targets.value.items.map((item) => item.selector)).toEqual(['a', 'b', 'c'])
      expect(api.fetchDetail).not.toHaveBeenCalled()
      expect(api.fetchHome).not.toHaveBeenCalled()
      await vi.advanceTimersByTimeAsync(10 * 60 * 1000)
      expect(api.fetchTargets).toHaveBeenCalledTimes(1)
      expect(api.fetchDetail).not.toHaveBeenCalled()
      finance.stop()
    } finally {
      vi.useRealTimers()
    }
  })

  it('选一个目标走详情端点，选多个走首页端点，参数就是被选目标的选择器', async () => {
    const api = makeApi()
    const finance = useFinance({ api: asApi(api) })
    await settle()

    finance.toggleTarget('b')
    await settle()
    expect(api.fetchDetail).toHaveBeenCalledTimes(1)
    expect(api.fetchDetail.mock.calls[0]![0]).toBe('b')
    expect(finance.details.value.items.map((item) => item.target)).toEqual(['b'])

    finance.toggleTarget('c')
    await settle()
    expect(api.fetchHome).toHaveBeenCalledTimes(1)
    expect(api.fetchHome.mock.calls[0]![0]).toEqual(['b', 'c'])
    expect(finance.details.value.items.map((item) => item.target)).toEqual(['b', 'c'])
    finance.stop()
  })

  it('只接受当前列表返回的目标：未返回的选择器既不进入选择，也不发请求', async () => {
    const api = makeApi()
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['hidden-guess', 'a', 'a'])
    await settle()
    expect(finance.selection.value).toEqual(['a'])
    expect(api.fetchDetail).toHaveBeenCalledTimes(1)
    expect(api.fetchDetail.mock.calls[0]![0]).toBe('a')
    finance.selectTargets(['hidden-guess'])
    await settle()
    expect(finance.selection.value).toEqual([])
    expect(api.fetchDetail).toHaveBeenCalledTimes(1)
    expect(finance.details.value.phase).toBe('idle')
    finance.stop()
  })

  it('最多同时选择 20 个目标', async () => {
    const selectors = Array.from({ length: 25 }, (_, index) => `t${index}`)
    const api = makeApi({ fetchTargets: vi.fn().mockResolvedValue(page(selectors)) })
    // 服务端单页最多 50，这里 25 条合法。
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(selectors)
    await settle()
    expect(finance.selection.value).toHaveLength(20)
    expect(api.fetchHome.mock.calls[0]![0]).toHaveLength(20)
    finance.toggleTarget('t24')
    await settle()
    expect(finance.selection.value).toHaveLength(20)
    expect(finance.selection.value).not.toContain('t24')
    finance.stop()
  })
})

describe('useFinance：不透明游标与空页续查', () => {
  it('授权页为空但带续查游标：仍可翻页，游标原样回传，不推断隐藏键', async () => {
    const fetchTargets = vi
      .fn()
      .mockResolvedValueOnce(page([], 'v2:-:3'))
      .mockResolvedValueOnce(page(['later'], null))
    const api = makeApi({ fetchTargets })
    const finance = useFinance({ api: asApi(api) })
    await settle()

    expect(finance.targets.value.items).toEqual([])
    expect(finance.targets.value.hasMore).toBe(true)
    expect(finance.targets.value.nextCursor).toBe('v2:-:3')

    await finance.loadMoreTargets()
    await settle()
    expect(fetchTargets).toHaveBeenCalledTimes(2)
    expect(fetchTargets.mock.calls[1]![0]).toEqual({ limit: 20, cursor: 'v2:-:3' })
    expect(finance.targets.value.items.map((item) => item.selector)).toEqual(['later'])
    expect(finance.targets.value.hasMore).toBe(false)
    finance.stop()
  })

  it('短页加游标继续续查；游标每次都用服务端最新一次返回的值，不自行构造', async () => {
    const fetchTargets = vi
      .fn()
      .mockResolvedValueOnce(page(['a'], 'v2:61:2'))
      .mockResolvedValueOnce(page([], 'v2:61:9'))
      .mockResolvedValueOnce(page(['z'], null))
    const finance = useFinance({ api: asApi(makeApi({ fetchTargets })) })
    await settle()
    await finance.loadMoreTargets()
    await settle()
    await finance.loadMoreTargets()
    await settle()
    expect(fetchTargets.mock.calls.map((call) => (call[0] as { cursor?: string }).cursor)).toEqual([
      undefined,
      'v2:61:2',
      'v2:61:9',
    ])
    expect(finance.targets.value.items.map((item) => item.selector)).toEqual(['a', 'z'])
    finance.stop()
  })

  it('没有续查游标时 loadMore 不请求；没有授权目标与“有游标的空页”是两种状态', async () => {
    const empty = useFinance({ api: asApi(makeApi({ fetchTargets: vi.fn().mockResolvedValue(page([], null)) })) })
    await settle()
    expect(empty.targets.value.hasMore).toBe(false)
    const api = makeApi({ fetchTargets: vi.fn().mockResolvedValue(page([], null)) })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    await finance.loadMoreTargets()
    expect(api.fetchTargets).toHaveBeenCalledTimes(1)
    empty.stop()
    finance.stop()
  })

  it('刷新从头开始：不沿用旧游标', async () => {
    const fetchTargets = vi
      .fn()
      .mockResolvedValueOnce(page(['a'], 'v2:61:1'))
      .mockResolvedValueOnce(page(['a'], 'v2:61:1'))
    const finance = useFinance({ api: asApi(makeApi({ fetchTargets })) })
    await settle()
    await finance.refreshTargets()
    await settle()
    expect((fetchTargets.mock.calls[1]![0] as { cursor?: string }).cursor).toBeUndefined()
    finance.stop()
  })

  it('刷新后被选目标不再返回：选择被裁剪，剩余目标重读，已移除目标不再请求', async () => {
    const fetchTargets = vi
      .fn()
      .mockResolvedValueOnce(page(['a', 'b']))
      .mockResolvedValueOnce(page(['b']))
    const api = makeApi({ fetchTargets })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a', 'b'])
    await settle()
    expect(api.fetchHome).toHaveBeenCalledTimes(1)

    await finance.refreshTargets()
    await settle()
    expect(finance.selection.value).toEqual(['b'])
    expect(api.fetchDetail).toHaveBeenCalledTimes(1)
    expect(api.fetchDetail.mock.calls[0]![0]).toBe('b')
    expect(finance.details.value.items.map((item) => item.target)).toEqual(['b'])
    finance.stop()
  })
})

describe('useFinance：选择变化、停用与会话代际的栅栏', () => {
  it('选择变化后，旧选择的迟到响应被丢弃，且旧请求被取消', async () => {
    const first = deferred<FinanceDetail>()
    const signals: AbortSignal[] = []
    const fetchDetail = vi.fn((target: string, options?: { signal?: AbortSignal }) => {
      if (options?.signal) signals.push(options.signal)
      return target === 'a' ? first.promise : Promise.resolve(detail(target))
    })
    const api = makeApi({ fetchDetail })
    const finance = useFinance({ api: asApi(api) })
    await settle()

    finance.selectTargets(['a'])
    await settle()
    expect(finance.details.value.phase).toBe('loading')
    finance.selectTargets(['b'])
    await settle()
    expect(signals[0]!.aborted).toBe(true)
    expect(finance.details.value.items.map((item) => item.target)).toEqual(['b'])

    first.resolve(detail('a'))
    await settle()
    expect(finance.details.value.items.map((item) => item.target)).toEqual(['b'])
    expect(finance.details.value.requestedTargets).toEqual(['b'])
    finance.stop()
  })

  it('清除选择后，迟到的详情响应不会写回', async () => {
    const pending = deferred<FinanceDetail>()
    const api = makeApi({ fetchDetail: vi.fn().mockReturnValue(pending.promise) })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a'])
    finance.clearSelection()
    pending.resolve(detail('a'))
    await settle()
    expect(finance.details.value.items).toEqual([])
    expect(finance.details.value.phase).toBe('idle')
    finance.stop()
  })

  it('KeepAlive 停用：取消在途请求，迟到响应不写入', async () => {
    const pending = deferred<FinanceDetail>()
    let signal: AbortSignal | undefined
    const api = makeApi({
      fetchDetail: vi.fn((_target: string, options?: { signal?: AbortSignal }) => {
        signal = options?.signal
        return pending.promise
      }),
    })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a'])
    await settle()
    finance.deactivate()
    expect(signal?.aborted).toBe(true)
    pending.resolve(detail('a'))
    await settle()
    expect(finance.details.value.items).toEqual([])
    expect(finance.details.value.phase).toBe('idle')
    finance.stop()
  })

  it('停用时在途的目标读取被取消，迟到的目标页不写入', async () => {
    const pending = deferred<FinanceTargetPage>()
    const api = makeApi({ fetchTargets: vi.fn().mockReturnValue(pending.promise) })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.deactivate()
    pending.resolve(page(['late']))
    await settle()
    expect(finance.targets.value.items).toEqual([])
    finance.stop()
  })

  it('卸载（stop）后，迟到响应不写入，也不再监听 401', async () => {
    const pending = deferred<FinanceTargetPage>()
    const api = makeApi({ fetchTargets: vi.fn().mockReturnValue(pending.promise) })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.stop()
    pending.resolve(page(['late']))
    await settle()
    expect(finance.targets.value.items).toEqual([])
    const before = finance.targets.value
    reportUnauthorized(sessionEpoch())
    expect(finance.targets.value).toBe(before)
  })

  it('会话代际变化后返回的响应被丢弃，不写进新会话', async () => {
    const pending = deferred<FinanceTargetPage>()
    const api = makeApi({ fetchTargets: vi.fn().mockReturnValue(pending.promise) })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    rotateSessionEpoch()
    pending.resolve(page(['stale-session']))
    await settle()
    expect(finance.targets.value.items).toEqual([])
    finance.stop()
  })

  it('当前代际的 401：清空目标、选择与详情，显示登录失效，不保留旧数据', async () => {
    const api = makeApi()
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a'])
    await settle()
    expect(finance.details.value.items).toHaveLength(1)

    expect(reportUnauthorized(sessionEpoch())).toBe(true)
    expect(finance.targets.value.items).toEqual([])
    expect(finance.selection.value).toEqual([])
    expect(finance.details.value.items).toEqual([])
    expect(finance.details.value.phase).toBe('unauthorized')
    finance.stop()
  })

  it('旧代际的 401 不会清除新会话的数据', async () => {
    const api = makeApi()
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a'])
    await settle()
    const stale = sessionEpoch()
    rotateSessionEpoch()
    expect(reportUnauthorized(stale)).toBe(false)
    expect(finance.targets.value.items).toHaveLength(3)
    expect(finance.details.value.items).toHaveLength(1)
    finance.stop()
  })

  it('请求返回 unauthorized 时同样清空数据（标准 401 流程）', async () => {
    const api = makeApi({
      fetchDetail: vi.fn().mockRejectedValue(new FinanceApiError('unauthorized', 401)),
    })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a'])
    await settle()
    expect(finance.details.value.phase).toBe('unauthorized')
    expect(finance.targets.value.items).toEqual([])
    finance.stop()
  })
})

describe('useFinance：拒绝、不可用与重试', () => {
  it('403 明确拒绝：清除已有数据并标记 forbidden，不保留上一次的内容', async () => {
    const fetchDetail = vi
      .fn()
      .mockResolvedValueOnce(detail('a'))
      .mockRejectedValueOnce(new FinanceApiError('forbidden', 403))
    const api = makeApi({ fetchDetail })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a'])
    await settle()
    expect(finance.details.value.items).toHaveLength(1)

    await finance.retryDetails()
    await settle()
    expect(finance.details.value.phase).toBe('forbidden')
    expect(finance.details.value.items).toEqual([])
    finance.stop()
  })

  it('首页 403 同样整体清除；503 保留可重试状态，重试成功后恢复', async () => {
    const fetchHome = vi
      .fn()
      .mockRejectedValueOnce(new FinanceApiError('forbidden', 403))
      .mockRejectedValueOnce(new FinanceApiError('not_configured', 503))
      .mockResolvedValueOnce(home(['a', 'b']))
    const api = makeApi({ fetchHome })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a', 'b'])
    await settle()
    expect(finance.details.value.phase).toBe('forbidden')
    await finance.retryDetails()
    await settle()
    expect(finance.details.value.phase).toBe('error')
    expect(finance.details.value.items).toEqual([])
    await finance.retryDetails()
    await settle()
    expect(finance.details.value.phase).toBe('ready')
    expect(finance.details.value.items).toHaveLength(2)
    finance.stop()
  })

  it('目标列表 503 进入 error 并可重试；重试从头读取', async () => {
    const fetchTargets = vi
      .fn()
      .mockRejectedValueOnce(new FinanceApiError('not_configured', 503))
      .mockResolvedValueOnce(page(['a']))
    const finance = useFinance({ api: asApi(makeApi({ fetchTargets })) })
    await settle()
    expect(finance.targets.value.phase).toBe('error')
    await finance.refreshTargets()
    await settle()
    expect(finance.targets.value.phase).toBe('ready')
    expect(finance.targets.value.items.map((item) => item.selector)).toEqual(['a'])
    finance.stop()
  })

  it('目标列表续页失败时保留已加载的目标与游标，可以重试同一游标', async () => {
    const fetchTargets = vi
      .fn()
      .mockResolvedValueOnce(page(['a'], 'v2:61:0'))
      .mockRejectedValueOnce(new FinanceApiError('timeout'))
      .mockResolvedValueOnce(page(['b'], null))
    const finance = useFinance({ api: asApi(makeApi({ fetchTargets })) })
    await settle()
    await finance.loadMoreTargets()
    await settle()
    expect(finance.targets.value.items.map((item) => item.selector)).toEqual(['a'])
    expect(finance.targets.value.nextCursor).toBe('v2:61:0')
    expect(finance.targets.value.phase).toBe('error')
    await finance.loadTargets(false)
    await settle()
    expect(fetchTargets.mock.calls[2]![0]).toEqual({ limit: 20, cursor: 'v2:61:0' })
    expect(finance.targets.value.items.map((item) => item.selector)).toEqual(['a', 'b'])
    finance.stop()
  })
})

describe('useFinance：选择器分页读取的当前 403 失败即关闭', () => {
  function pagedApi() {
    return makeApi({
      fetchTargets: vi
        .fn()
        .mockResolvedValueOnce(page(['a', 'b'], 'v2:62:0'))
        .mockRejectedValueOnce(new FinanceApiError('forbidden', 403)),
    })
  }

  it('第一页已加载且已选中详情后再翻页遇到 403：清空目标、游标、选择与详情', async () => {
    const api = pagedApi()
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a'])
    await settle()
    expect(finance.details.value.items).toHaveLength(1)

    const before = sessionEpoch()
    await finance.loadMoreTargets()
    await settle()

    expect(finance.targets.value.items).toEqual([])
    expect(finance.targets.value.nextCursor).toBeNull()
    expect(finance.targets.value.hasMore).toBe(false)
    expect(finance.targets.value.loadingMore).toBe(false)
    expect(finance.selection.value).toEqual([])
    expect(finance.details.value.items).toEqual([])
    expect(finance.details.value.requestedTargets).toEqual([])
    expect(finance.targets.value.error).toBeInstanceOf(FinanceApiError)
    // 会话未被结束：401 才是结束代际，403 只关闭财务数据面。
    expect(sessionEpoch()).toBe(before)
    finance.stop()
  })

  it('拒绝之后旧的在途详情响应迟到，也不再写入', async () => {
    const pending = deferred<FinanceDetail>()
    const fetchDetail = vi.fn().mockReturnValue(pending.promise)
    const finance = useFinance({
      api: asApi(
        makeApi({
          fetchDetail,
          fetchTargets: vi
            .fn()
            .mockResolvedValueOnce(page(['a', 'b'], 'v2:62:0'))
            .mockRejectedValueOnce(new FinanceApiError('forbidden', 403)),
        }),
      ),
    })
    await settle()
    finance.selectTargets(['a'])
    await settle()
    expect(finance.details.value.phase).toBe('loading')

    await finance.loadMoreTargets()
    await settle()
    pending.resolve(detail('a'))
    await settle()

    expect(finance.details.value.items).toEqual([])
    expect(finance.targets.value.items).toEqual([])
    expect(finance.selection.value).toEqual([])
    finance.stop()
  })

  it('拒绝后可以显式重新读取列表，并从第一页干净恢复', async () => {
    const fetchTargets = vi
      .fn()
      .mockResolvedValueOnce(page(['a', 'b'], 'v2:62:0'))
      .mockRejectedValueOnce(new FinanceApiError('forbidden', 403))
      .mockResolvedValueOnce(page(['c']))
    const api = makeApi({ fetchTargets })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a'])
    await settle()
    await finance.loadMoreTargets()
    await settle()

    await finance.refreshTargets()
    await settle()
    expect(fetchTargets.mock.calls[2]![0]).toEqual({ limit: 20 })
    expect(finance.targets.value.phase).toBe('ready')
    expect(finance.targets.value.items.map((item) => item.selector)).toEqual(['c'])
    expect(finance.details.value.items).toEqual([])
    finance.stop()
  })

  it('详情/首页的 403 只作用于该请求：目标列表与选择保留', async () => {
    const api = makeApi({
      fetchDetail: vi.fn().mockRejectedValue(new FinanceApiError('forbidden', 403)),
    })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a'])
    await settle()
    expect(finance.details.value.phase).toBe('forbidden')
    expect(finance.details.value.items).toEqual([])
    expect(finance.targets.value.items.map((item) => item.selector)).toEqual(['a', 'b', 'c'])
    expect(finance.selection.value).toEqual(['a'])
    // 换选另一个仍被授权的目标可以继续读取（仍被服务端拒绝，但列表与选择不被牵连）。
    finance.selectTargets(['b'])
    await settle()
    expect(finance.details.value.phase).toBe('forbidden')
    expect(finance.targets.value.items).toHaveLength(3)
    expect(finance.selection.value).toEqual(['b'])
    finance.stop()
  })

  it('空集合、缺失或错配的详情结果按 invalid_response 处理，不显示任何值', async () => {
    const api = makeApi({
      fetchHome: vi.fn().mockRejectedValue(new FinanceApiError('invalid_response')),
    })
    const finance = useFinance({ api: asApi(api) })
    await settle()
    finance.selectTargets(['a', 'b'])
    await settle()
    expect(finance.details.value.phase).toBe('error')
    expect(finance.details.value.items).toEqual([])
    expect(finance.targets.value.items).toHaveLength(3)
    finance.stop()
  })
})
