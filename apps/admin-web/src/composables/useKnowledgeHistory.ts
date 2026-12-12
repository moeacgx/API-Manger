// 运营助手知识条目与版本历史状态机（只读，无写入、轮询或自动重试）。
//
// - 只有显式打开知识区才读取条目列表；只有点击本次列表返回的条目才读取历史；列表与历史都不预取。
// - 每次读取带序号与会话代际：选择、切目标/条目、关闭、停用、卸载、退出与 401 后清除并隔离迟到响应。
// - 首屏 through 固定为浏览边界，后续页按“已展示末修订号”延续；当前头可变化，但绝不用它替换固定边界。
// - 401 清空全部；403 清除该范围的知识状态但保留登录；422/409 不复用无效页并要求刷新或重选；
//   503/暂时失败保留上下文，仅允许人工重试；从不展示其他目标的旧条目或旧证据。

import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { knowledgeApi, type KnowledgeApi, type HistoryRequest } from '@/api/knowledge'
import {
  ENTRY_PAGE_LIMIT,
  HISTORY_PAGE_LIMIT,
  KnowledgeApiError,
  isKnowledgeId,
  type KnowledgeEntryHead,
  type KnowledgeRevisionView,
} from '@/api/knowledge-contract'
import { onSessionUnauthorized, sessionEpoch } from '@/api/session-guard'

export const KNOWLEDGE_ENTRY_LIMIT = ENTRY_PAGE_LIMIT
export const KNOWLEDGE_HISTORY_LIMIT = HISTORY_PAGE_LIMIT

export type EntriesPhase = 'idle' | 'loading' | 'ready' | 'error'
export interface KnowledgeEntriesState {
  selector: string | null
  phase: EntriesPhase
  items: KnowledgeEntryHead[]
  next: string | null
  loadingMore: boolean
  error: unknown
}

export type HistoryPhase = 'idle' | 'loading' | 'ready' | 'error'
/** 历史区的固定提示：denied=403 已清范围；reselect=422/409 需刷新或重选；unavailable=503 需人工重试。 */
export type KnowledgeNotice = 'denied' | 'reselect' | 'unavailable' | null
export interface KnowledgeHistoryState {
  entry: string | null
  phase: HistoryPhase
  /** 条目列表当时的头版本（列表头）。 */
  listHead: number | null
  /** 本次历史读取返回的当前头（当前头），可随新写入增长。 */
  head: number | null
  /** 首屏固定浏览边界（through），后续页必须沿用它。 */
  through: number | null
  revisions: KnowledgeRevisionView[]
  loadingMore: boolean
  hasMore: boolean
  error: unknown
  notice: KnowledgeNotice
}

export interface UseKnowledgeHistoryOptions {
  /** 仅测试注入；生产使用同源客户端。 */
  api?: KnowledgeApi
  entryLimit?: number
  historyLimit?: number
}

const idleEntries = (selector: string | null = null): KnowledgeEntriesState => ({
  selector,
  phase: 'idle',
  items: [],
  next: null,
  loadingMore: false,
  error: null,
})
const idleHistory = (): KnowledgeHistoryState => ({
  entry: null,
  phase: 'idle',
  listHead: null,
  head: null,
  through: null,
  revisions: [],
  loadingMore: false,
  hasMore: false,
  error: null,
  notice: null,
})

function kindOf(error: unknown): KnowledgeErrorKindOrNull {
  return error instanceof KnowledgeApiError ? error.kind : null
}
type KnowledgeErrorKindOrNull = KnowledgeApiError['kind'] | null

function mergeRevisions(
  previous: KnowledgeRevisionView[],
  next: KnowledgeRevisionView[],
): KnowledgeRevisionView[] {
  const byNumber = new Map(previous.map((revision) => [revision.number, revision] as const))
  for (const revision of next) {
    if (!byNumber.has(revision.number)) byNumber.set(revision.number, revision)
  }
  return [...byNumber.values()].sort((a, b) => a.number - b.number)
}

export function useKnowledgeHistory(options: UseKnowledgeHistoryOptions = {}) {
  const api = options.api ?? knowledgeApi
  const entryLimit = Math.min(ENTRY_PAGE_LIMIT, Math.max(1, options.entryLimit ?? ENTRY_PAGE_LIMIT))
  const historyLimit = Math.min(HISTORY_PAGE_LIMIT, Math.max(1, options.historyLimit ?? KNOWLEDGE_HISTORY_LIMIT))
  const entries = shallowRef<KnowledgeEntriesState>(idleEntries())
  const history = shallowRef<KnowledgeHistoryState>(idleHistory())

  let stopped = false
  let entriesCtl: AbortController | null = null
  let entriesSeq = 0
  let historyCtl: AbortController | null = null
  let historySeq = 0

  function fenceEntries() {
    entriesSeq += 1
    entriesCtl?.abort()
    entriesCtl = null
  }
  function fenceHistory() {
    historySeq += 1
    historyCtl?.abort()
    historyCtl = null
  }
  function fenceAll() {
    fenceEntries()
    fenceHistory()
  }

  /** 401 / 会话结束：清空条目、历史与选择器，旧会话的结果不落到新会话。 */
  function clearAll(error: unknown) {
    fenceAll()
    entries.value = { ...idleEntries(), phase: 'error', error }
    history.value = idleHistory()
  }

  /** 403：清除被撤范围的知识状态（条目、游标、标注头），但保留登录会话。 */
  function failClosed(error: unknown) {
    fenceAll()
    entries.value = { ...idleEntries(), phase: 'error', error }
    history.value = { ...idleHistory(), notice: 'denied', error }
  }

  async function loadEntries(selector: string, after: string | null, reset: boolean) {
    if (stopped) return
    if (!reset && (entries.value.next === null || entries.value.phase === 'loading')) return
    fenceEntries()
    const ctl = new AbortController()
    entriesCtl = ctl
    const seq = entriesSeq
    const startedIn = sessionEpoch()
    const before = entries.value
    if (reset) {
      // 重新读取条目会替换选择：旧历史与在途历史一并作废。
      fenceHistory()
      history.value = idleHistory()
      entries.value = { selector, phase: 'loading', items: [], next: null, loadingMore: false, error: null }
    } else {
      entries.value = { ...before, phase: 'loading', loadingMore: true, error: null }
    }
    try {
      const page = await api.fetchEntries(
        after === null ? { selector, limit: entryLimit } : { selector, limit: entryLimit, after },
        { signal: ctl.signal },
      )
      if (stopped || seq !== entriesSeq || startedIn !== sessionEpoch() || entries.value.selector !== selector) return
      const items = reset ? [] : before.items.slice()
      for (const item of page.items) {
        if (!items.some((existing) => existing.entry === item.entry)) items.push(item)
      }
      entries.value = { selector, phase: 'ready', items, next: page.next, loadingMore: false, error: null }
    } catch (error) {
      if (stopped || seq !== entriesSeq || startedIn !== sessionEpoch()) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        entries.value = {
          ...entries.value,
          phase: entries.value.items.length > 0 ? 'ready' : 'idle',
          loadingMore: false,
        }
        return
      }
      if (kind === 'unauthorized') return clearAll(error)
      if (kind === 'forbidden') return failClosed(error)
      entries.value = { ...entries.value, phase: 'error', loadingMore: false, error }
    }
  }

  /** 显式打开知识区：使用当前已选可信目标的 selector 读取首屏条目。 */
  function open(selector: string) {
    if (stopped || !isKnowledgeId(selector)) return
    return loadEntries(selector, null, true)
  }

  function refreshEntries() {
    if (stopped) return
    const selector = entries.value.selector
    if (selector === null) return
    return loadEntries(selector, null, true)
  }

  function loadMoreEntries() {
    if (stopped) return
    const selector = entries.value.selector
    if (selector === null) return
    return loadEntries(selector, entries.value.next, false)
  }

  async function loadHistory(
    selector: string,
    entry: string,
    listHead: number,
    after: number,
    through: number | undefined,
    reset: boolean,
  ) {
    if (stopped) return
    fenceHistory()
    const ctl = new AbortController()
    historyCtl = ctl
    const seq = historySeq
    const startedIn = sessionEpoch()
    const before = history.value
    if (reset) {
      history.value = { ...idleHistory(), entry, listHead, phase: 'loading' }
    } else {
      if (before.entry !== entry || before.through === null) return
      history.value = { ...before, phase: 'loading', loadingMore: true, error: null, notice: null }
    }
    try {
      const request: HistoryRequest =
        through === undefined
          ? { selector, entry, limit: historyLimit, after }
          : { selector, entry, limit: historyLimit, after, through }
      const page = await api.fetchHistory(request, { signal: ctl.signal })
      if (stopped || seq !== historySeq || startedIn !== sessionEpoch()) return
      if (history.value.entry !== entry || entries.value.selector !== selector) return
      const revisions = reset ? page.revisions : mergeRevisions(before.revisions, page.revisions)
      const boundary = reset ? page.through : before.through
      const last = revisions[revisions.length - 1]
      const hasMore =
        page.revisions.length === historyLimit &&
        last !== undefined &&
        boundary !== null &&
        last.number < boundary
      history.value = {
        entry,
        phase: 'ready',
        listHead: history.value.listHead,
        head: page.head,
        through: boundary,
        revisions,
        loadingMore: false,
        hasMore,
        error: null,
        notice: null,
      }
    } catch (error) {
      if (stopped || seq !== historySeq || startedIn !== sessionEpoch() || history.value.entry !== entry) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        history.value = {
          ...history.value,
          phase: history.value.revisions.length > 0 ? 'ready' : 'idle',
          loadingMore: false,
        }
        return
      }
      if (kind === 'unauthorized') return clearAll(error)
      if (kind === 'forbidden') return failClosed(error)
      if (kind === 'context_changed' || kind === 'invalid') {
        // 409/422：不复用无效页；清空修订，保留条目与该条目的列表头，要求显式刷新或重选。
        history.value = {
          ...idleHistory(),
          entry,
          listHead: history.value.listHead,
          phase: 'error',
          notice: 'reselect',
          error,
        }
        return
      }
      if (kind === 'unavailable') {
        // 503：保留条目与已显示页，只提示人工重试；不自动重发。
        history.value = { ...history.value, phase: 'error', loadingMore: false, notice: 'unavailable', error }
        return
      }
      history.value = { ...history.value, phase: 'error', loadingMore: false, notice: null, error }
    }
  }

  /** 只接受当前列表实际返回的条目键；切换条目会取消在途历史读取。 */
  function selectEntry(entry: string) {
    if (stopped) return
    const selector = entries.value.selector
    if (selector === null) return
    const item = entries.value.items.find((candidate) => candidate.entry === entry)
    if (item === undefined) return
    return loadHistory(selector, entry, item.head, 0, undefined, true)
  }

  function loadMoreHistory() {
    if (stopped) return
    const state = history.value
    if (state.entry === null || state.through === null || state.listHead === null) return
    if (state.phase === 'loading' || state.phase === 'error' || state.revisions.length === 0 || !state.hasMore) return
    const selector = entries.value.selector
    if (selector === null) return
    const last = state.revisions[state.revisions.length - 1]!
    return loadHistory(selector, state.entry, state.listHead, last.number, state.through, false)
  }

  /** 人工重试：重读当前条目的首屏（重新获取固定浏览边界），绝不自动触发。 */
  function retryHistory() {
    if (stopped) return
    const selector = entries.value.selector
    const entry = history.value.entry
    const listHead = history.value.listHead
    if (selector === null || entry === null || listHead === null) return
    return loadHistory(selector, entry, listHead, 0, undefined, true)
  }

  /** 关闭知识区：取消在途读取并清空条目、历史与选择。 */
  function close() {
    fenceAll()
    entries.value = idleEntries()
    history.value = idleHistory()
  }

  /** 路由离开 / 切目标：取消在途读取并清空条目、历史与选择。 */
  function reset() {
    fenceAll()
    entries.value = idleEntries()
    history.value = idleHistory()
  }

  const stopListening = onSessionUnauthorized(() => {
    if (!stopped) clearAll(new KnowledgeApiError('unauthorized'))
  })

  function stop() {
    if (stopped) return
    stopped = true
    fenceAll()
    stopListening()
  }

  if (getCurrentScope()) onScopeDispose(stop)

  return {
    entries,
    history,
    open,
    refreshEntries,
    loadMoreEntries,
    selectEntry,
    loadMoreHistory,
    retryHistory,
    close,
    reset,
    deactivate: reset,
    stop,
  }
}

export type KnowledgeHistoryController = ReturnType<typeof useKnowledgeHistory>
