import { flushPromises } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ConsultationApi } from '@/api/consultation'
import { ConsultationApiError, parseConsultation, type Consultation, type TargetChoice } from '@/api/consultation-contract'
import { SEL_A, SEL_B, consultation } from '@/api/consultation-fixtures'
import { reportUnauthorized, sessionEpoch } from '@/api/session-guard'
import { MAX_TURNS, useConsultation } from './useConsultation'

// 状态机竞态：目标切换、停用、401/403/409/503 与失败不展示旧答案。没有真实后端；接口全部由桩给出。

const A: TargetChoice = { selector: SEL_A, businessVersion: 4 }
const B: TargetChoice = { selector: SEL_B, businessVersion: 4 }

const answer = (selector = SEL_A, version = 4, overrides = {}): Consultation =>
  parseConsultation(consultation(selector, version, overrides), { selector, businessVersion: version })

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function makeApi(overrides: Partial<ConsultationApi> = {}): ConsultationApi {
  return {
    fetchTargets: vi.fn(async () => ({ targets: [A, B], next: null })),
    consult: vi.fn(async (request) => answer(request.selector, request.business_version)),
    ...overrides,
  }
}

const live: Array<{ stop: () => void }> = []
function create(api: ConsultationApi) {
  const controller = useConsultation({ api })
  live.push(controller)
  return controller
}
afterEach(() => {
  for (const controller of live.splice(0)) controller.stop()
})

const fail = (kind: ConstructorParameters<typeof ConsultationApiError>[0]) => new ConsultationApiError(kind)

describe('进入与选择', () => {
  it('进入只读取目标列表，不自动提问', async () => {
    const api = makeApi()
    const c = create(api)
    await flushPromises()
    expect(api.fetchTargets).toHaveBeenCalledTimes(1)
    expect(api.consult).not.toHaveBeenCalled()
    expect(c.targets.value.items).toEqual([A, B])
    expect(c.chat.value.target).toBeNull()
  })

  it('只接受列表里出现过的 (selector, 版本)；未知目标或旧版本不能提问', async () => {
    const api = makeApi()
    const c = create(api)
    await flushPromises()
    c.select({ selector: '99999999-9999-4999-8999-999999999999', businessVersion: 4 })
    c.select({ selector: SEL_A, businessVersion: 3 })
    expect(c.chat.value.target).toBeNull()
    await c.ask('质量')
    expect(api.consult).not.toHaveBeenCalled()
    c.select(A)
    expect(c.chat.value.target).toEqual(A)
  })

  it('续页只带本页末项的游标，并去重追加', async () => {
    const fetchTargets = vi
      .fn()
      .mockResolvedValueOnce({ targets: [A], next: SEL_A })
      .mockResolvedValueOnce({ targets: [A, B], next: null })
    const c = create(makeApi({ fetchTargets }))
    await flushPromises()
    await c.loadMore()
    expect(fetchTargets.mock.calls[1]![0]).toEqual({ limit: 10, after: SEL_A })
    expect(c.targets.value.items).toEqual([A, B])
    expect(c.targets.value.next).toBeNull()
    await c.loadMore()
    expect(fetchTargets).toHaveBeenCalledTimes(2)
  })
})

describe('提问与回合', () => {
  it('成功后追加回合；请求只含当前目标与其业务版本', async () => {
    const api = makeApi()
    const c = create(api)
    await flushPromises()
    c.select(A)
    await c.ask('为什么要复核？')
    expect(vi.mocked(api.consult).mock.calls[0]![0]).toEqual({ selector: SEL_A, question: '为什么要复核？', business_version: 4 })
    expect(c.chat.value.turns).toHaveLength(1)
    expect(c.chat.value.phase).toBe('idle')
  })

  it('回合在内存中有上限，只保留最近的', async () => {
    const c = create(makeApi())
    await flushPromises()
    c.select(A)
    for (let i = 0; i < MAX_TURNS + 3; i++) await c.ask(`问题 ${i}`)
    expect(c.chat.value.turns).toHaveLength(MAX_TURNS)
    expect(c.chat.value.turns.at(-1)!.question).toBe(`问题 ${MAX_TURNS + 2}`)
  })

  it('不合规的问题不发请求', async () => {
    const api = makeApi()
    const c = create(api)
    await flushPromises()
    c.select(A)
    await c.ask('  ')
    await c.ask('x'.repeat(257))
    expect(api.consult).not.toHaveBeenCalled()
    expect(c.chat.value.phase).toBe('failed')
    expect(c.chat.value.turns).toEqual([])
  })

  it('切换目标：迟到的旧响应不写入，回合被清除', async () => {
    const late = deferred<Consultation>()
    const consult = vi.fn().mockReturnValueOnce(late.promise)
    const c = create(makeApi({ consult }))
    await flushPromises()
    c.select(A)
    const pending = c.ask('质量')
    c.select(B)
    late.resolve(answer(SEL_A))
    await pending
    await flushPromises()
    expect(c.chat.value.target).toEqual(B)
    expect(c.chat.value.turns).toEqual([])
    expect(c.chat.value.phase).toBe('idle')
  })

  it('停用/重置会取消在途提问，晚到的响应不写入界面', async () => {
    let signal: AbortSignal | undefined
    const late = deferred<Consultation>()
    const consult = vi.fn((_request: unknown, options?: { signal?: AbortSignal }) => {
      signal = options?.signal
      return late.promise
    })
    const c = create(makeApi({ consult: consult as ConsultationApi['consult'] }))
    await flushPromises()
    c.select(A)
    const pending = c.ask('质量')
    c.deactivate()
    expect(signal?.aborted).toBe(true)
    late.resolve(answer(SEL_A))
    await pending
    expect(c.chat.value.turns).toEqual([])
    expect(c.chat.value.target).toBeNull()
    expect(c.targets.value.items).toEqual([])
  })

  it('重新提问期间不叠加第二个请求', async () => {
    const late = deferred<Consultation>()
    const consult = vi.fn().mockReturnValue(late.promise)
    const c = create(makeApi({ consult }))
    await flushPromises()
    c.select(A)
    void c.ask('质量')
    await c.ask('质量')
    expect(consult).toHaveBeenCalledTimes(1)
    late.resolve(answer(SEL_A))
    await flushPromises()
  })
})

describe('失败与清除', () => {
  async function withTurn(second: ConsultationApi['consult']) {
    const consult = vi.fn().mockImplementationOnce(async () => answer(SEL_A)).mockImplementation(second)
    const api = makeApi({ consult })
    const c = create(api)
    await flushPromises()
    c.select(A)
    await c.ask('第一个问题')
    expect(c.chat.value.turns).toHaveLength(1)
    return { c, api }
  }

  it('提问失败只显示失败，不把旧答案当作新结果；503 保留目标且不自动重试', async () => {
    const { c, api } = await withTurn(vi.fn().mockRejectedValue(fail('unavailable')))
    await c.ask('第二个问题')
    expect(c.chat.value.phase).toBe('failed')
    expect(c.chat.value.pending).toBe('第二个问题')
    expect(c.chat.value.turns).toHaveLength(1)
    expect(c.chat.value.turns[0]!.question).toBe('第一个问题')
    expect(c.chat.value.target).toEqual(A)
    await flushPromises()
    expect(api.consult).toHaveBeenCalledTimes(2)
    expect(api.fetchTargets).toHaveBeenCalledTimes(1)
  })

  it('提供者失败是正常的人工复核结果，可再次提问', async () => {
    const { c } = await withTurn(vi.fn(async () => answer(SEL_A, 4, { status: 'manual_review', provider_failure: 'deadline' })))
    await c.ask('第二个问题')
    expect(c.chat.value.turns[1]!.result.providerFailure).toBe('deadline')
    expect(c.chat.value.phase).toBe('idle')
  })

  it('401 清空列表、目标与回合', async () => {
    const { c } = await withTurn(vi.fn().mockRejectedValue(fail('unauthorized')))
    await c.ask('第二个问题')
    expect(c.chat.value.turns).toEqual([])
    expect(c.chat.value.target).toBeNull()
    expect(c.targets.value.items).toEqual([])
    expect(c.targets.value.phase).toBe('error')
  })

  it('403 清除旧目标、游标与证据，保留登录，只能显式重新读取', async () => {
    const { c, api } = await withTurn(vi.fn().mockRejectedValue(fail('forbidden')))
    await c.ask('第二个问题')
    expect(c.chat.value.turns).toEqual([])
    expect(c.chat.value.target).toBeNull()
    expect(c.chat.value.notice).toBe('denied')
    expect(c.targets.value).toMatchObject({ items: [], next: null, phase: 'error' })
    await flushPromises()
    expect(api.fetchTargets).toHaveBeenCalledTimes(1)
  })

  it('409 清除旧结果并要求重选；只重读目标列表，不自动再次提问', async () => {
    const { c, api } = await withTurn(vi.fn().mockRejectedValue(fail('context_changed')))
    await c.ask('第二个问题')
    await flushPromises()
    expect(c.chat.value.turns).toEqual([])
    expect(c.chat.value.target).toBeNull()
    expect(c.chat.value.notice).toBe('reselect')
    expect(api.fetchTargets).toHaveBeenCalledTimes(2)
    expect(api.consult).toHaveBeenCalledTimes(2)
  })

  it('目标列表 403 失败即关闭：清除列表与已选目标', async () => {
    const fetchTargets = vi.fn().mockResolvedValueOnce({ targets: [A], next: SEL_A }).mockRejectedValueOnce(fail('forbidden'))
    const c = create(makeApi({ fetchTargets }))
    await flushPromises()
    c.select(A)
    await c.loadMore()
    expect(c.targets.value).toMatchObject({ items: [], next: null, phase: 'error' })
    expect(c.chat.value.target).toBeNull()
    expect(c.chat.value.notice).toBe('denied')
  })

  it('目标列表 503 可显式重读，且重读会清除旧选择', async () => {
    const fetchTargets = vi.fn().mockRejectedValueOnce(fail('unavailable')).mockResolvedValueOnce({ targets: [A], next: null })
    const c = create(makeApi({ fetchTargets }))
    await flushPromises()
    expect(c.targets.value.phase).toBe('error')
    await c.refresh()
    expect(c.targets.value.items).toEqual([A])
    expect(c.chat.value.target).toBeNull()
  })

  it('会话 401 通知：清空所有数据，且迟到的响应不再写入', async () => {
    const late = deferred<Consultation>()
    const c = create(makeApi({ consult: vi.fn().mockReturnValue(late.promise) }))
    await flushPromises()
    c.select(A)
    const pending = c.ask('质量')
    reportUnauthorized(sessionEpoch())
    late.resolve(answer(SEL_A))
    await pending
    await flushPromises()
    expect(c.chat.value.turns).toEqual([])
    expect(c.chat.value.target).toBeNull()
    expect(c.targets.value.items).toEqual([])
  })
})
