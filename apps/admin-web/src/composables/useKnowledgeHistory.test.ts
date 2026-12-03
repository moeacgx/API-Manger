import { afterEach, describe, expect, it, vi } from 'vitest'
import type { KnowledgeApi } from '@/api/knowledge'
import {
  KnowledgeApiError,
  parseKnowledgeEntries,
  parseKnowledgeHistory,
  type KnowledgeEntriesPage,
  type KnowledgeHistoryPage,
  type KnowledgeRevisionView,
} from '@/api/knowledge-contract'
import { KB_ENTRY_1, KB_ENTRY_2, KB_SELECTOR, entriesPage, historyPage, revision } from '@/api/knowledge-fixtures'
import { reportUnauthorized, sessionEpoch } from '@/api/session-guard'
import { useKnowledgeHistory } from './useKnowledgeHistory'

// 状态机竞态：不预取、显式打开、按末修订号续页、固定 through、切目标/条目/关闭/停用/401 后的迟到响应隔离、
// 403/409/422/503 的清除与人工重试。没有真实后端；接口全部由桩给出。

const A = KB_SELECTOR
const B = 'kb-selector-b'

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

// 有 next 的页必须恰好满页：按本页实际条数作为 limit 解析，保证夹具本身符合合同。
const entries = (items: Array<{ entry: string; head: number }>, next: string | null = null): KnowledgeEntriesPage =>
  parseKnowledgeEntries(entriesPage(items, next), Math.max(1, items.length))
const history = (revisions: KnowledgeRevisionView[], overrides: { head: number; through: number }): KnowledgeHistoryPage =>
  parseKnowledgeHistory(
    historyPage({
      head: overrides.head,
      through: overrides.through,
      revisions: revisions.map((item) => ({
        number: item.number,
        business_version: item.businessVersion,
        created_at: item.createdAt,
        details: null,
      })),
    }),
    { after: 0, through: null, limit: 10 },
  )

function rev(number: number): KnowledgeRevisionView {
  return { number, businessVersion: number, createdAt: 1_796_000_000 + number, details: null }
}

function makeApi(over: Partial<KnowledgeApi> = {}): KnowledgeApi {
  return {
    fetchEntries: vi.fn(async () => entries([{ entry: KB_ENTRY_1, head: 3 }, { entry: KB_ENTRY_2, head: 1 }])),
    fetchHistory: vi.fn(async () => history([rev(1), rev(2)], { head: 2, through: 2 })),
    ...over,
  }
}

const fail = (kind: ConstructorParameters<typeof KnowledgeApiError>[0], code?: string) => new KnowledgeApiError(kind, undefined, code)

const live: Array<{ stop: () => void }> = []
function create(api: KnowledgeApi, options: { historyLimit?: number } = {}) {
  const controller = useKnowledgeHistory({ api, ...options })
  live.push(controller)
  return controller
}
afterEach(() => {
  for (const controller of live.splice(0)) controller.stop()
})

describe('显式打开与不预取', () => {
  it('创建时不读取条目或历史', () => {
    const api = makeApi()
    const c = create(api)
    expect(api.fetchEntries).not.toHaveBeenCalled()
    expect(api.fetchHistory).not.toHaveBeenCalled()
    expect(c.entries.value.phase).toBe('idle')
    expect(c.history.value.entry).toBeNull()
  })

  it('显式打开才读取首屏条目，使用当前目标 selector', async () => {
    const api = makeApi()
    const c = create(api)
    await c.open(A)
    expect(vi.mocked(api.fetchEntries).mock.calls[0]![0]).toEqual({ selector: A, limit: 10 })
    expect(c.entries.value.phase).toBe('ready')
    expect(c.entries.value.items.map((item) => item.entry)).toEqual([KB_ENTRY_1, KB_ENTRY_2])
    expect(api.fetchHistory).not.toHaveBeenCalled()
  })

  it('未打开不选择条目；只接受本次列表实际返回的条目', async () => {
    const api = makeApi()
    const c = create(api)
    await c.selectEntry(KB_ENTRY_1)
    expect(api.fetchHistory).not.toHaveBeenCalled()
    await c.open(A)
    await c.selectEntry('not-returned')
    expect(api.fetchHistory).not.toHaveBeenCalled()
    await c.selectEntry(KB_ENTRY_1)
    expect(vi.mocked(api.fetchHistory).mock.calls[0]![0]).toEqual({ selector: A, entry: KB_ENTRY_1, limit: 10, after: 0 })
  })

  it('条目续页只带本页末项游标并去重追加', async () => {
    const fetchEntries = vi
      .fn()
      .mockResolvedValueOnce(entries([{ entry: KB_ENTRY_1, head: 1 }], KB_ENTRY_1))
      .mockResolvedValueOnce(entries([{ entry: KB_ENTRY_1, head: 1 }, { entry: KB_ENTRY_2, head: 1 }]))
    const c = create(makeApi({ fetchEntries }))
    await c.open(A)
    await c.loadMoreEntries()
    expect(fetchEntries.mock.calls[1]![0]).toEqual({ selector: A, limit: 10, after: KB_ENTRY_1 })
    expect(c.entries.value.items.map((item) => item.entry)).toEqual([KB_ENTRY_1, KB_ENTRY_2])
    expect(c.entries.value.next).toBeNull()
    await c.loadMoreEntries()
    expect(fetchEntries).toHaveBeenCalledTimes(2)
  })
})

describe('历史分页与固定浏览边界', () => {
  it('首屏固定 through；续页按已展示末修订号延续，边界不漂移', async () => {
    const fetchHistory = vi
      .fn()
      .mockResolvedValueOnce(history([rev(1), rev(2)], { head: 5, through: 5 }))
      .mockResolvedValueOnce(history([rev(3), rev(4)], { head: 5, through: 5 }))
      .mockResolvedValueOnce(history([rev(5)], { head: 5, through: 5 }))
    const c = create(makeApi({ fetchHistory }), { historyLimit: 2 })
    await c.open(A)
    await c.selectEntry(KB_ENTRY_1)
    expect(c.history.value.through).toBe(5)
    expect(c.history.value.hasMore).toBe(true)
    await c.loadMoreHistory()
    expect(fetchHistory.mock.calls[1]![0]).toEqual({ selector: A, entry: KB_ENTRY_1, limit: 2, after: 2, through: 5 })
    expect(c.history.value.revisions.map((item) => item.number)).toEqual([1, 2, 3, 4])
    await c.loadMoreHistory()
    expect(fetchHistory.mock.calls[2]![0]).toEqual({ selector: A, entry: KB_ENTRY_1, limit: 2, after: 4, through: 5 })
    expect(c.history.value.revisions.map((item) => item.number)).toEqual([1, 2, 3, 4, 5])
    expect(c.history.value.hasMore).toBe(false)
  })

  it('当前头可增长，但固定边界保持首屏值', async () => {
    const fetchHistory = vi
      .fn()
      .mockResolvedValueOnce(history([rev(1)], { head: 3, through: 3 }))
      .mockResolvedValueOnce(history([rev(2)], { head: 4, through: 4 }))
    const c = create(makeApi({ fetchHistory }), { historyLimit: 1 })
    await c.open(A)
    await c.selectEntry(KB_ENTRY_1)
    expect(c.history.value.head).toBe(3)
    expect(c.history.value.through).toBe(3)
    // 服务端在本页仍以首屏 through 为准；响应中的 through 必须等于固定边界。
    await c.loadMoreHistory()
    expect(c.history.value.through).toBe(3)
  })
})

describe('选择/切换/关闭/停用的隔离', () => {
  it('切目标会清除条目与历史，迟到的旧响应不写入', async () => {
    const late = deferred<KnowledgeEntriesPage>()
    const fetchEntries = vi.fn().mockReturnValueOnce(late.promise)
    const c = create(makeApi({ fetchEntries }))
    const pending = c.open(A)
    c.reset()
    late.resolve(entries([{ entry: KB_ENTRY_1, head: 1 }]))
    await pending
    expect(c.entries.value.items).toEqual([])
    expect(c.entries.value.selector).toBeNull()
    expect(c.history.value.entry).toBeNull()
  })

  it('切条目取消在途历史，旧条目的响应不覆盖新条目', async () => {
    const late = deferred<KnowledgeHistoryPage>()
    const fetchHistory = vi
      .fn()
      .mockReturnValueOnce(late.promise)
      .mockResolvedValueOnce(history([rev(1)], { head: 1, through: 1 }))
    const c = create(makeApi({ fetchHistory }))
    await c.open(A)
    const pending = c.selectEntry(KB_ENTRY_1)
    await c.selectEntry(KB_ENTRY_2)
    late.resolve(history([rev(9)], { head: 9, through: 9 }))
    await pending
    expect(c.history.value.entry).toBe(KB_ENTRY_2)
    expect(c.history.value.revisions.map((item) => item.number)).toEqual([1])
  })

  it('关闭与停用清空条目、历史与选择', async () => {
    const c = create(makeApi())
    await c.open(A)
    await c.selectEntry(KB_ENTRY_1)
    c.close()
    expect(c.entries.value.phase).toBe('idle')
    expect(c.entries.value.selector).toBeNull()
    expect(c.history.value.entry).toBeNull()

    await c.open(A)
    c.deactivate()
    expect(c.entries.value.items).toEqual([])
    expect(c.history.value.entry).toBeNull()
  })
})

describe('失败语义与恢复', () => {
  it('403 清除该范围知识状态但保留登录会话', async () => {
    const before = sessionEpoch()
    const c = create(makeApi({ fetchEntries: vi.fn().mockRejectedValue(fail('forbidden')) }))
    await c.open(A)
    expect(c.entries.value.phase).toBe('error')
    expect(c.entries.value.items).toEqual([])
    expect(c.entries.value.selector).toBeNull()
    expect(c.history.value.notice).toBe('denied')
    // 登录未被结束：403 不轮换会话代际。
    expect(sessionEpoch()).toBe(before)
  })

  it('历史 409 清空无效页并要求重新选择/刷新，不复用旧修订', async () => {
    const fetchHistory = vi
      .fn()
      .mockResolvedValueOnce(history([rev(1), rev(2)], { head: 5, through: 5 }))
      .mockRejectedValueOnce(fail('context_changed'))
    const c = create(makeApi({ fetchHistory }), { historyLimit: 2 })
    await c.open(A)
    await c.selectEntry(KB_ENTRY_1)
    expect(c.history.value.revisions).toHaveLength(2)
    await c.loadMoreHistory()
    expect(c.history.value.revisions).toEqual([])
    expect(c.history.value.through).toBeNull()
    expect(c.history.value.head).toBeNull()
    expect(c.history.value.notice).toBe('reselect')
    expect(c.history.value.entry).toBe(KB_ENTRY_1)
  })

  it('历史 422 同样清空无效页并要求重选', async () => {
    const c = create(makeApi({ fetchHistory: vi.fn().mockRejectedValue(fail('invalid')) }))
    await c.open(A)
    await c.selectEntry(KB_ENTRY_1)
    expect(c.history.value.revisions).toEqual([])
    expect(c.history.value.notice).toBe('reselect')
  })

  it('历史 503 保留上下文，仅人工重试，不自动重发', async () => {
    const fetchHistory = vi
      .fn()
      .mockRejectedValueOnce(fail('unavailable', 'knowledge_not_configured'))
      .mockResolvedValueOnce(history([rev(1)], { head: 1, through: 1 }))
    const c = create(makeApi({ fetchHistory }))
    await c.open(A)
    await c.selectEntry(KB_ENTRY_1)
    expect(c.history.value.entry).toBe(KB_ENTRY_1)
    expect(c.history.value.notice).toBe('unavailable')
    expect(c.history.value.phase).toBe('error')
    await Promise.resolve()
    expect(fetchHistory).toHaveBeenCalledTimes(1)
    await c.retryHistory()
    expect(fetchHistory).toHaveBeenCalledTimes(2)
    expect(c.history.value.phase).toBe('ready')
    expect(c.history.value.revisions.map((item) => item.number)).toEqual([1])
  })

  it('条目 503 保留选择器，可人工刷新', async () => {
    const fetchEntries = vi
      .fn()
      .mockRejectedValueOnce(fail('unavailable'))
      .mockResolvedValueOnce(entries([{ entry: KB_ENTRY_1, head: 1 }]))
    const c = create(makeApi({ fetchEntries }))
    await c.open(A)
    expect(c.entries.value.phase).toBe('error')
    expect(c.entries.value.selector).toBe(A)
    await c.refreshEntries()
    expect(c.entries.value.items.map((item) => item.entry)).toEqual([KB_ENTRY_1])
  })

  it('401 清空全部；会话 401 通知后迟到的条目响应不再写入', async () => {
    const late = deferred<KnowledgeEntriesPage>()
    const c = create(makeApi({ fetchEntries: vi.fn().mockReturnValueOnce(late.promise) }))
    const pending = c.open(A)
    reportUnauthorized(sessionEpoch())
    late.resolve(entries([{ entry: KB_ENTRY_1, head: 1 }]))
    await pending
    expect(c.entries.value.items).toEqual([])
    expect(c.entries.value.selector).toBeNull()
  })

  it('条目 API 401 也清空全部', async () => {
    const c = create(makeApi({ fetchEntries: vi.fn().mockRejectedValue(fail('unauthorized')) }))
    await c.open(A)
    expect(c.entries.value.items).toEqual([])
    expect(c.entries.value.phase).toBe('error')
    expect(c.history.value.entry).toBeNull()
  })
})
