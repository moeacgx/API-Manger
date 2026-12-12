import { flushPromises } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { OperationsApiError, type OperationsApi, type ScopeChoice } from '@/api/operations'
import { homePayload } from '@/api/operations-fixtures'
import { reportUnauthorized, sessionEpoch } from '@/api/session-guard'
import { useOperationsHome } from './useOperationsHome'

// 状态机回归：进入只读选择范围；首页数据只在显式选择后读取；旧响应、停用、角色变化与 401/403 的清理。

const A: ScopeChoice = { category_key: 'codex', model_key: 'model-a' }
const B: ScopeChoice = { category_key: 'claude', model_key: 'model-b' }

type Home = Awaited<ReturnType<OperationsApi['fetchHome']>>
const makeHome = (): Home => homePayload() as unknown as Home

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function makeApi(overrides: Partial<OperationsApi> = {}): OperationsApi {
  return {
    fetchChoices: vi.fn(async () => ({ choices: [A, B], page: 1, hasMore: false })),
    fetchHome: vi.fn(async () => makeHome()),
    ...overrides,
  }
}

const live: Array<{ stop: () => void }> = []
function create(api: OperationsApi) {
  const controller = useOperationsHome({ api })
  live.push(controller)
  return controller
}

afterEach(() => {
  for (const controller of live.splice(0)) controller.stop()
})

describe('进入与选择', () => {
  it('进入只读取选择范围列表，不读取任何首页数据', async () => {
    const api = makeApi()
    const c = create(api)
    await flushPromises()
    expect(api.fetchChoices).toHaveBeenCalledTimes(1)
    expect(api.fetchHome).not.toHaveBeenCalled()
    expect(c.choices.value.items).toEqual([A, B])
    expect(c.home.value.phase).toBe('idle')
  })

  it('只接受列表里出现过的范围，不推断别名', async () => {
    const api = makeApi()
    const c = create(api)
    await flushPromises()
    c.select({ category_key: 'codex', model_key: 'model-a-alias' })
    await flushPromises()
    expect(api.fetchHome).not.toHaveBeenCalled()
    c.select(A)
    await flushPromises()
    expect(api.fetchHome).toHaveBeenCalledTimes(1)
    expect(vi.mocked(api.fetchHome).mock.calls[0]![0]).toEqual(A)
    expect(c.home.value.phase).toBe('ready')
  })

  it('续页追加不重复的范围', async () => {
    const fetchChoices = vi
      .fn()
      .mockResolvedValueOnce({ choices: [A], page: 1, hasMore: true })
      .mockResolvedValueOnce({ choices: [A, B], page: 2, hasMore: false })
    const c = create(makeApi({ fetchChoices }))
    await flushPromises()
    await c.loadMoreChoices()
    expect(fetchChoices.mock.calls[1]![0]).toBe(2)
    expect(c.choices.value.items).toEqual([A, B])
    expect(c.choices.value.hasMore).toBe(false)
  })

  it('autoSelectDefault：范围就绪后自动读取首个范围，且只读一个', async () => {
    const api = makeApi()
    const c = useOperationsHome({ api, autoSelectDefault: true })
    live.push(c)
    await flushPromises()
    expect(api.fetchHome).toHaveBeenCalledTimes(1)
    expect(vi.mocked(api.fetchHome).mock.calls[0]![0]).toEqual(A)
    expect(c.home.value.phase).toBe('ready')
    expect(c.home.value.scope).toEqual(A)
  })

  it('autoSelectDefault：没有可用范围时不读取首页，留给界面判断“暂不可核对”', async () => {
    const fetchChoices = vi.fn(async () => ({ choices: [], page: 1, hasMore: false }))
    const api = makeApi({ fetchChoices })
    const c = useOperationsHome({ api, autoSelectDefault: true })
    live.push(c)
    await flushPromises()
    expect(api.fetchHome).not.toHaveBeenCalled()
    expect(c.choices.value.phase).toBe('ready')
    expect(c.choices.value.items).toEqual([])
  })
})

describe('一致性', () => {
  it('先后选择两个范围：迟到的旧响应不会覆盖新的结果', async () => {
    const first = deferred<Home>()
    const second = deferred<Home>()
    const fetchHome = vi.fn().mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    const c = create(makeApi({ fetchHome }))
    await flushPromises()
    c.select(A)
    c.select(B)
    const newer = makeHome()
    second.resolve(newer)
    await flushPromises()
    first.resolve(makeHome())
    await flushPromises()
    expect(c.home.value.scope).toEqual(B)
    expect(c.home.value.data).toBe(newer)
  })

  it('停用会取消在途读取，晚到的响应不写入界面', async () => {
    let signal: AbortSignal | undefined
    const late = deferred<Home>()
    const fetchHome = vi.fn((_scope: ScopeChoice, options?: { signal?: AbortSignal }) => {
      signal = options?.signal
      return late.promise
    })
    const c = create(makeApi({ fetchHome }))
    await flushPromises()
    c.select(A)
    c.deactivate()
    expect(signal?.aborted).toBe(true)
    late.resolve(makeHome())
    await flushPromises()
    expect(c.home.value.phase).toBe('idle')
    expect(c.home.value.data).toBeNull()
  })

  it('角色或上下文变化重置：取消在途读取并清空全部数据', async () => {
    let signal: AbortSignal | undefined
    const fetchHome = vi.fn((_scope: ScopeChoice, options?: { signal?: AbortSignal }) => {
      signal = options?.signal
      return new Promise<Home>(() => {})
    })
    const c = create(makeApi({ fetchHome }))
    await flushPromises()
    c.select(A)
    c.reset()
    expect(signal?.aborted).toBe(true)
    expect(c.choices.value.items).toEqual([])
    expect(c.home.value).toEqual({ phase: 'idle', scope: null, data: null, error: null })
  })

  it('重新读取列表会清除旧选择及其数据', async () => {
    const api = makeApi()
    const c = create(api)
    await flushPromises()
    c.select(A)
    await flushPromises()
    expect(c.home.value.data).not.toBeNull()
    await c.refreshChoices()
    expect(c.home.value.data).toBeNull()
    expect(c.home.value.scope).toBeNull()
  })
})

describe('401 / 403 / 503', () => {
  it('当前会话 401 清空列表与首页数据', async () => {
    const c = create(makeApi())
    await flushPromises()
    c.select(A)
    await flushPromises()
    reportUnauthorized(sessionEpoch())
    expect(c.choices.value.items).toEqual([])
    expect(c.home.value.phase).toBe('unauthorized')
    expect(c.home.value.data).toBeNull()
  })

  it('选择器分页被 403 拒绝时失败即关闭：清空列表、选择与数据，并允许显式重新读取', async () => {
    const fetchChoices = vi
      .fn()
      .mockResolvedValueOnce({ choices: [A], page: 1, hasMore: true })
      .mockRejectedValueOnce(new OperationsApiError('forbidden', 403))
      .mockResolvedValueOnce({ choices: [B], page: 1, hasMore: false })
    const c = create(makeApi({ fetchChoices }))
    await flushPromises()
    c.select(A)
    await flushPromises()
    await c.loadMoreChoices()
    expect(c.choices.value.items).toEqual([])
    expect(c.choices.value.hasMore).toBe(false)
    expect(c.choices.value.phase).toBe('error')
    expect(c.home.value.data).toBeNull()
    await c.refreshChoices()
    expect(c.choices.value.items).toEqual([B])
  })

  it('首页 403 只清除该范围的数据，列表保留', async () => {
    const fetchHome = vi.fn().mockRejectedValue(new OperationsApiError('forbidden', 403))
    const c = create(makeApi({ fetchHome }))
    await flushPromises()
    c.select(A)
    await flushPromises()
    expect(c.home.value.phase).toBe('forbidden')
    expect(c.home.value.data).toBeNull()
    expect(c.choices.value.items).toEqual([A, B])
  })

  it('503 可重试：显式重新读取同一范围，没有自动重试', async () => {
    const fetchHome = vi
      .fn()
      .mockRejectedValueOnce(new OperationsApiError('unavailable', 503))
      .mockResolvedValueOnce(makeHome())
    const c = create(makeApi({ fetchHome }))
    await flushPromises()
    c.select(A)
    await flushPromises()
    expect(c.home.value.phase).toBe('error')
    expect(fetchHome).toHaveBeenCalledTimes(1)
    await c.reload()
    expect(fetchHome).toHaveBeenCalledTimes(2)
    expect(c.home.value.phase).toBe('ready')
  })
})
