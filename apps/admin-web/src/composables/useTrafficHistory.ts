// 流量历史只读组合式函数。
//
// 契约要点：
// - 只展示 GET /traffic/targets 返回的已授权登记；不接受调用方自报范围。
// - 只有显式选择某个返回的 target 后才读取该目标的 /history。
// - 分页完全显式：首次读取与“加载更早记录”分开；游标由服务端签发，原样回传。
// - 第一页摘要单独保存，续页只追加较早记录，不重算摘要。
// - 选择、翻页、KeepAlive 停用、卸载和会话代际变化都会作废在途响应；
//   403 清空被拒绝的数据；409 要求显式恢复；没有自动轮询、预取或自动翻页。

import {
  computed,
  getCurrentInstance,
  getCurrentScope,
  onActivated,
  onDeactivated,
  onScopeDispose,
  shallowRef,
} from 'vue'
import { sessionEpoch } from '@/api/session-guard'
import {
  HISTORY_LIMIT,
  TARGETS_LIMIT,
  TrafficApiError,
  trafficApi,
  type TrafficApi,
  type TrafficCursor,
  type TrafficHistoryPage,
  type TrafficObservation,
  type TrafficState,
  type TrafficTarget,
  type TrafficTargetCursor,
} from '@/api/traffic'

export type TrafficLoadPhase = 'idle' | 'loading' | 'ready' | 'error'

export interface TrafficTargetsView {
  phase: TrafficLoadPhase
  items: TrafficTarget[]
  next: TrafficTargetCursor | null
  error: unknown
  loadingMore: boolean
  moreError: unknown
}

/** 第一页的状态与首条记录；续页到达后不再改变。 */
export interface TrafficSummaryView {
  target: string
  pageState: TrafficState
  first: TrafficObservation | null
  complete: false
  suitability: 'AggregateOnly'
}

export interface TrafficHistoryView {
  phase: TrafficLoadPhase
  target: string | null
  items: TrafficObservation[]
  summary: TrafficSummaryView | null
  next: TrafficCursor | null
  /** 最近一次响应页的状态；续页可能为 EndOfPage，但不会覆盖第一页摘要。 */
  lastPageState: TrafficState | null
  error: unknown
  loadingMore: boolean
  moreError: unknown
  /** 读取被停用或外部取消而中断；需要显式重新读取。 */
  interrupted: boolean
}

export interface UseTrafficHistoryOptions {
  api?: TrafficApi
  /** 默认创建后立即读取一次授权目标；不会自动读取历史。 */
  autoLoad?: boolean
  targetsLimit?: number
  historyLimit?: number
}

function emptyTargets(): TrafficTargetsView {
  return {
    phase: 'idle',
    items: [],
    next: null,
    error: null,
    loadingMore: false,
    moreError: null,
  }
}

function emptyHistory(): TrafficHistoryView {
  return {
    phase: 'idle',
    target: null,
    items: [],
    summary: null,
    next: null,
    lastPageState: null,
    error: null,
    loadingMore: false,
    moreError: null,
    interrupted: false,
  }
}

function isCancelled(error: unknown): boolean {
  return error instanceof TrafficApiError && error.kind === 'cancelled'
}

/** 403 与 409 都意味着当前数据不再属于可展示范围，必须清空。 */
function isDenied(error: unknown): boolean {
  return (
    error instanceof TrafficApiError &&
    (error.kind === 'forbidden' || error.kind === 'conflict')
  )
}

/**
 * 后端只在续页位置不可用时返回 HTTP 422 invalid_query（例如已不再授权的目标锚点）。
 * 它与本地校验失败（invalid，无状态码）和瞬时 503（unavailable）不同：位置已不可用，
 * 但响应本身不能证明授权被撤销，也不能据此结束会话。
 */
function isRejected(error: unknown): boolean {
  return error instanceof TrafficApiError && error.kind === 'rejected'
}

function sameCursor(left: TrafficCursor | null, right: TrafficCursor | null): boolean {
  return left !== null && right !== null && JSON.stringify(left) === JSON.stringify(right)
}

function sameTargetCursor(
  left: TrafficTargetCursor | null,
  right: TrafficTargetCursor | null,
): boolean {
  return left !== null && right !== null && left.after === right.after
}

export function useTrafficHistory(options: UseTrafficHistoryOptions = {}) {
  const api = options.api ?? trafficApi
  const targetsLimit = options.targetsLimit ?? TARGETS_LIMIT
  const historyLimit = options.historyLimit ?? HISTORY_LIMIT

  const targets = shallowRef<TrafficTargetsView>(emptyTargets())
  const history = shallowRef<TrafficHistoryView>(emptyHistory())
  const selectedTarget = computed(() => history.value.target)
  const pausedNotice = shallowRef<string | null>(null)
  const sessionNotice = shallowRef<string | null>(null)

  let stopped = false
  let paused = false
  let epoch = sessionEpoch()

  let targetsController: AbortController | null = null
  let moreTargetsController: AbortController | null = null
  let historyController: AbortController | null = null
  let moreHistoryController: AbortController | null = null

  let targetsSeq = 0
  let moreTargetsSeq = 0
  let historySeq = 0
  let moreHistorySeq = 0

  function abortAll(): void {
    targetsController?.abort()
    moreTargetsController?.abort()
    historyController?.abort()
    moreHistoryController?.abort()
    targetsController = null
    moreTargetsController = null
    historyController = null
    moreHistoryController = null
  }

  /** 会话代际一变就清空旧会话的全部数据；返回 true 表示已作废当前操作。 */
  function syncEpoch(): boolean {
    if (sessionEpoch() === epoch) return false
    epoch = sessionEpoch()
    abortAll()
    targetsSeq++
    moreTargetsSeq++
    historySeq++
    moreHistorySeq++
    targets.value = emptyTargets()
    history.value = emptyHistory()
    pausedNotice.value = null
    sessionNotice.value = '会话已更换：旧会话的流量数据已清除。请重新读取授权目标。'
    return true
  }

  function current(
    sequence: number,
    expectedSequence: number,
    expectedEpoch: number,
  ): boolean {
    if (sessionEpoch() !== epoch) {
      syncEpoch()
      return false
    }
    return !stopped && !paused && sequence === expectedSequence && expectedEpoch === epoch
  }

  function clearHistory(): void {
    historyController?.abort()
    moreHistoryController?.abort()
    historyController = null
    moreHistoryController = null
    historySeq++
    moreHistorySeq++
    history.value = emptyHistory()
  }

  async function loadTargets(): Promise<void> {
    if (stopped) return
    if (syncEpoch()) return
    const controller = new AbortController()
    targetsController?.abort()
    targetsController = controller
    const sequence = ++targetsSeq
    const expectedEpoch = epoch
    targets.value = { ...targets.value, phase: 'loading', error: null, moreError: null }

    try {
      const page = await api.fetchTargets({ limit: targetsLimit }, { signal: controller.signal })
      if (!current(sequence, targetsSeq, expectedEpoch)) return
      targets.value = {
        phase: 'ready',
        items: page.items,
        next: page.next,
        error: null,
        loadingMore: false,
        moreError: null,
      }
      // 已选目标若不再出现在授权列表中，旧结果不能继续显示。
      if (history.value.target && !page.items.some((item) => item.target === history.value.target)) {
        clearHistory()
      }
    } catch (error) {
      if (!current(sequence, targetsSeq, expectedEpoch)) return
      if (isCancelled(error)) {
        if (targets.value.phase === 'loading') {
          targets.value = {
            ...targets.value,
            phase: targets.value.items.length > 0 ? 'ready' : 'idle',
          }
        }
        return
      }
      targets.value = {
        phase: 'error',
        items: [],
        next: null,
        error,
        loadingMore: false,
        moreError: null,
      }
      clearHistory()
    }
  }

  function applyFirstPage(target: string, page: TrafficHistoryPage): void {
    history.value = {
      phase: 'ready',
      target,
      items: page.items,
      summary: {
        target,
        pageState: page.state,
        first: page.items[0] ?? null,
        complete: page.complete,
        suitability: page.suitability,
      },
      next: page.next,
      lastPageState: page.state,
      error: null,
      loadingMore: false,
      moreError: null,
      interrupted: false,
    }
  }

  function startHistory(target: string, force: boolean): void {
    if (stopped || paused) return
    if (syncEpoch()) return
    // 只允许读取服务端当前返回的 selector，绝不按名称或猜测拼接目标。
    if (!targets.value.items.some((item) => item.target === target)) return
    if (!force && history.value.target === target && history.value.phase !== 'error') return

    historyController?.abort()
    moreHistoryController?.abort()
    historyController = null
    moreHistoryController = null
    moreHistorySeq++
    const controller = new AbortController()
    historyController = controller
    const sequence = ++historySeq
    const expectedEpoch = epoch

    history.value = {
      phase: 'loading',
      target,
      items: [],
      summary: null,
      next: null,
      lastPageState: null,
      error: null,
      loadingMore: false,
      moreError: null,
      interrupted: false,
    }

    void (async () => {
      try {
        const page = await api.fetchHistory(
          target,
          { limit: historyLimit },
          { signal: controller.signal },
        )
        if (!current(sequence, historySeq, expectedEpoch)) return
        applyFirstPage(target, page)
      } catch (error) {
        if (!current(sequence, historySeq, expectedEpoch)) return
        if (isCancelled(error)) {
          history.value = { ...history.value, phase: 'idle', interrupted: true }
          return
        }
        history.value = {
          phase: 'error',
          target,
          items: [],
          summary: null,
          next: null,
          lastPageState: null,
          error,
          loadingMore: false,
          moreError: null,
          interrupted: false,
        }
      }
    })()
  }

  function selectTarget(target: string): void {
    startHistory(target, false)
  }

  /** 显式重新读取当前目标；不会自动发生。 */
  function reloadHistory(): void {
    const target = history.value.target
    if (!target) return
    startHistory(target, true)
  }

  async function loadMoreHistory(): Promise<void> {
    const view = history.value
    if (stopped || paused) return
    if (view.phase !== 'ready' || !view.target || !view.next || view.loadingMore) return
    if (syncEpoch()) return

    const target = view.target
    const cursor = view.next
    const controller = new AbortController()
    moreHistoryController?.abort()
    moreHistoryController = controller
    const sequence = ++moreHistorySeq
    const expectedEpoch = epoch

    history.value = { ...view, loadingMore: true, moreError: null }
    try {
      const page = await api.fetchHistory(
        target,
        { limit: historyLimit, cursor },
        { signal: controller.signal },
      )
      if (!current(sequence, moreHistorySeq, expectedEpoch) || history.value.target !== target) {
        return
      }
      const existing = new Set(history.value.items.map((item) => item.id))
      const appended = page.items.filter((item) => !existing.has(item.id))
      // 空页且游标未前进时停止，避免对同一位置无限翻页。
      const next =
        appended.length === 0 && sameCursor(cursor, page.next) ? null : page.next
      history.value = {
        ...history.value,
        items: [...history.value.items, ...appended],
        next,
        lastPageState: page.state,
        loadingMore: false,
        moreError: null,
      }
    } catch (error) {
      if (!current(sequence, moreHistorySeq, expectedEpoch) || history.value.target !== target) {
        return
      }
      if (isCancelled(error)) {
        history.value = { ...history.value, loadingMore: false }
        return
      }
      // 403/409 或被拒绝的续页：该目标的旧记录、摘要与游标都不能再展示。
      // 被拒绝时仍保留目标与目标列表，便于显式从第一页重新读取。
      if (isDenied(error) || isRejected(error)) {
        history.value = {
          phase: 'error',
          target,
          items: [],
          summary: null,
          next: null,
          lastPageState: null,
          error,
          loadingMore: false,
          moreError: null,
          interrupted: false,
        }
        return
      }
      history.value = { ...history.value, loadingMore: false, moreError: error }
    }
  }

  async function loadMoreTargets(): Promise<void> {
    const view = targets.value
    if (stopped || paused) return
    if (view.phase !== 'ready' || !view.next || view.loadingMore) return
    if (syncEpoch()) return

    const cursor = view.next
    const controller = new AbortController()
    moreTargetsController?.abort()
    moreTargetsController = controller
    const sequence = ++moreTargetsSeq
    const expectedEpoch = epoch

    targets.value = { ...view, loadingMore: true, moreError: null }
    try {
      const page = await api.fetchTargets(
        { limit: targetsLimit, cursor },
        { signal: controller.signal },
      )
      if (!current(sequence, moreTargetsSeq, expectedEpoch)) return
      const existing = new Set(targets.value.items.map((item) => item.target))
      const appended = page.items.filter((item) => !existing.has(item.target))
      const next =
        appended.length === 0 && sameTargetCursor(cursor, page.next) ? null : page.next
      targets.value = {
        phase: 'ready',
        items: [...targets.value.items, ...appended],
        next,
        error: null,
        loadingMore: false,
        moreError: null,
      }
    } catch (error) {
      if (!current(sequence, moreTargetsSeq, expectedEpoch)) return
      if (isCancelled(error)) {
        targets.value = { ...targets.value, loadingMore: false }
        return
      }
      // 403/409 或后端拒绝续页位置：缓存的目标、游标、选择与历史全部作废。
      // 被拒绝不结束会话，也不自动恢复；只能由调用方显式发起不带游标的第一页读取。
      if (isDenied(error) || isRejected(error)) {
        targets.value = {
          phase: 'error',
          items: [],
          next: null,
          error,
          loadingMore: false,
          moreError: null,
        }
        clearHistory()
        return
      }
      targets.value = { ...targets.value, loadingMore: false, moreError: error }
    }
  }

  /** 授权范围可能变化时的显式恢复：清空选择与旧数据后重新读取目标。 */
  function refreshTargets(): void {
    if (stopped) return
    targetsController?.abort()
    moreTargetsController?.abort()
    targetsSeq++
    moreTargetsSeq++
    clearHistory()
    targets.value = emptyTargets()
    pausedNotice.value = null
    sessionNotice.value = null
    void loadTargets()
  }

  /** KeepAlive 停用：中止在途读取并作废其响应，但不清除已显示的只读记录。 */
  function deactivate(): void {
    if (paused) return
    paused = true
    abortAll()
    targetsSeq++
    moreTargetsSeq++
    historySeq++
    moreHistorySeq++

    if (targets.value.phase === 'loading') {
      targets.value = {
        ...targets.value,
        phase: targets.value.items.length > 0 ? 'ready' : 'idle',
        loadingMore: false,
      }
    } else if (targets.value.loadingMore) {
      targets.value = { ...targets.value, loadingMore: false }
    }

    if (history.value.phase === 'loading') {
      history.value = {
        ...history.value,
        phase: history.value.items.length > 0 ? 'ready' : 'idle',
        loadingMore: false,
        interrupted: true,
      }
    } else if (history.value.loadingMore) {
      history.value = { ...history.value, loadingMore: false, interrupted: true }
    }
  }

  function activate(): void {
    if (!paused) return
    paused = false
    if (syncEpoch()) return
    if (history.value.interrupted) {
      pausedNotice.value =
        '离开页面后读取已暂停，不会自动刷新。如需最新证据，请手动重新读取当前目标。'
    } else if (history.value.phase === 'ready') {
      pausedNotice.value = '页面已重新激活；历史数据不会自动刷新。如需最新证据，请手动重新读取。'
    }
  }

  function dismissPausedNotice(): void {
    pausedNotice.value = null
  }

  function dismissSessionNotice(): void {
    sessionNotice.value = null
  }

  function stop(): void {
    stopped = true
    paused = false
    abortAll()
    targetsSeq++
    moreTargetsSeq++
    historySeq++
    moreHistorySeq++
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (getCurrentInstance()) {
    onActivated(activate)
    onDeactivated(deactivate)
  }

  if (options.autoLoad !== false) void loadTargets()

  return {
    targets,
    history,
    selectedTarget,
    pausedNotice,
    sessionNotice,
    loadTargets,
    loadMoreTargets,
    refreshTargets,
    selectTarget,
    loadMoreHistory,
    reloadHistory,
    dismissPausedNotice,
    dismissSessionNotice,
    deactivate,
    activate,
    stop,
  }
}

export type TrafficHistoryController = ReturnType<typeof useTrafficHistory>
