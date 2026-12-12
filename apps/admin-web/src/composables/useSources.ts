import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { CatalogApiError } from '@/api/catalog'
import {
  fetchDiscoverySources,
  fetchFetchOperation,
  fetchReceipts,
  fetchSiteSources,
  refreshSource,
  type DiscoveryCapabilities,
  type DiscoverySource,
  type FetchOperation,
  type FetchState,
  type SourceHistoryItem,
  type SourceReceipts,
} from '@/api/sources'
import { decodeFetchOperation, UNKNOWN_FETCH_STATES } from '@/lib/source-fetch-operation'

// 来源状态：能力清单、回执、固定路径刷新与站点来源历史。
// - 是否可刷新只看服务端声明，不推断；没有声明就不提供可执行的刷新。
// - 每次刷新用新的操作号，只发一次 POST；结果未知时只查询同一操作（GET），不再 POST。
// - 服务端状态 reserved / unknown / blocked_unknown 也视为结果未知。
// - 刷新成功只代表来源资料被导入；不授权、不收录、不上架，也不是同步。

export type SourcesApi = {
  fetchDiscoverySources: typeof fetchDiscoverySources
  fetchReceipts: typeof fetchReceipts
  refreshSource: typeof refreshSource
  fetchFetchOperation: typeof fetchFetchOperation
  fetchSiteSources: typeof fetchSiteSources
}

export type LoadPhase = 'idle' | 'loading' | 'ready' | 'error'

export interface CapabilityState {
  phase: LoadPhase
  data: DiscoveryCapabilities | null
  error: unknown
}

export interface ReceiptState {
  phase: LoadPhase
  data: SourceReceipts | null
  error: unknown
}

export type RefreshPhase = 'sending' | 'unknown' | 'rejected' | 'done' | 'not_recorded'

export interface RefreshAttempt {
  sourceId: string
  operationId: string
  phase: RefreshPhase
  /** 服务端操作状态；尚未收到时为 null。 */
  state: FetchState | null
  failureCode: string | null
  error: unknown
  checking: boolean
}

export interface HistoryState {
  siteId: string | null
  sourceId: string | null
  phase: LoadPhase
  items: SourceHistoryItem[]
  total: number
  cursor: string | null
  error: unknown
}

export type ActionResult = { ok: true; value: FetchOperation } | { ok: false; error: unknown }

export interface UseSourcesOptions {
  api?: SourcesApi
  autoLoad?: boolean
  /** 测试注入；生产使用时间戳加随机后缀。 */
  newOperationId?: () => string
}

const UNKNOWN_STATES: readonly FetchState[] = UNKNOWN_FETCH_STATES

function defaultOperationId(): string {
  const random = Math.random().toString(36).slice(2, 10)
  return `refresh_${Date.now().toString(36)}_${random}`
}

function isDefinitiveRejection(error: unknown): boolean {
  if (!(error instanceof CatalogApiError)) return false
  if (error.status === 429) return true
  return (
    error.kind === 'unauthorized' ||
    error.kind === 'forbidden' ||
    error.kind === 'not_found' ||
    error.kind === 'conflict' ||
    error.kind === 'invalid'
  )
}

const EMPTY_HISTORY: HistoryState = {
  siteId: null,
  sourceId: null,
  phase: 'idle',
  items: [],
  total: 0,
  cursor: null,
  error: null,
}

export function useSources(options: UseSourcesOptions = {}) {
  const api: SourcesApi = options.api ?? {
    fetchDiscoverySources,
    fetchReceipts,
    refreshSource,
    fetchFetchOperation,
    fetchSiteSources,
  }
  const newOperationId = options.newOperationId ?? defaultOperationId

  const capabilities = shallowRef<CapabilityState>({ phase: 'idle', data: null, error: null })
  const receipts = shallowRef<Readonly<Record<string, ReceiptState>>>({})
  const attempts = shallowRef<Readonly<Record<string, RefreshAttempt>>>({})
  const history = shallowRef<HistoryState>({ ...EMPTY_HISTORY })

  let stopped = false
  let capabilityController: AbortController | null = null
  let historyController: AbortController | null = null
  let capabilitySequence = 0
  let historySequence = 0

  function cancelled(): { ok: false; error: unknown } {
    return { ok: false, error: new CatalogApiError('cancelled') }
  }

  function findSource(sourceId: string): DiscoverySource | undefined {
    return capabilities.value.data?.sources?.find((entry) => entry.id === sourceId)
  }

  /** 不可刷新的原因；可刷新时为 null。 */
  function refreshBlockReason(sourceId: string): string | null {
    const entry = findSource(sourceId)
    if (!entry) return '服务端没有列出这个来源，不能刷新。'
    if (!entry.enabled) return '来源未启用，不能刷新。'
    if (!entry.permission_configured) return '来源许可未登记或已过期，不能刷新。'
    if (!entry.refresh_available) return '服务端没有声明这个来源可固定路径刷新，不能刷新。'
    return null
  }

  function canRefresh(sourceId: string): boolean {
    return refreshBlockReason(sourceId) === null
  }

  async function loadCapabilities() {
    if (stopped) return
    capabilityController?.abort()
    const controller = new AbortController()
    capabilityController = controller
    const id = ++capabilitySequence
    capabilities.value = { ...capabilities.value, phase: 'loading', error: null }
    try {
      const data = await api.fetchDiscoverySources({ signal: controller.signal })
      if (id !== capabilitySequence) return
      capabilities.value = { phase: 'ready', data, error: null }
    } catch (error) {
      if (id !== capabilitySequence) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      capabilities.value = { phase: 'error', data: null, error }
    }
  }

  async function loadReceipts(sourceId: string) {
    if (stopped) return
    const before = receipts.value[sourceId]
    receipts.value = {
      ...receipts.value,
      [sourceId]: { phase: 'loading', data: before?.data ?? null, error: null },
    }
    try {
      const data = await api.fetchReceipts(sourceId, {})
      if (stopped) return
      receipts.value = { ...receipts.value, [sourceId]: { phase: 'ready', data, error: null } }
    } catch (error) {
      if (stopped) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      receipts.value = {
        ...receipts.value,
        [sourceId]: { phase: 'error', data: before?.data ?? null, error },
      }
    }
  }

  function setAttempt(sourceId: string, next: RefreshAttempt) {
    attempts.value = { ...attempts.value, [sourceId]: next }
  }

  interface AppliedOperation {
    attempt: RefreshAttempt
    accepted: FetchOperation | null
  }

  /**
   * POST 与 GET 共用同一解码：串来源/操作、未知状态、无界字段、缺失或错误的
   * 同身份成功回执都只能保持结果未知，不能显示成功、刷新回执或解锁再次提交。
   */
  function applyOperation(base: RefreshAttempt, operation: FetchOperation): AppliedOperation {
    const decoded = decodeFetchOperation(operation, {
      sourceId: base.sourceId,
      operationId: base.operationId,
    })
    if (!decoded.ok) {
      return {
        attempt: {
          ...base,
          phase: 'unknown',
          state: null,
          failureCode: null,
          error: new CatalogApiError('invalid_response', undefined, decoded.reason),
          checking: false,
        },
        accepted: null,
      }
    }
    const trusted = decoded.operation
    const unknown = UNKNOWN_STATES.includes(trusted.state)
    return {
      attempt: {
        ...base,
        phase: unknown ? 'unknown' : 'done',
        state: trusted.state,
        failureCode: trusted.failure_code,
        error: null,
        checking: false,
      },
      accepted: trusted,
    }
  }

  /** 刷新：只发一次 POST。结果未知或仍在途时不允许再发，只能查询同一操作。 */
  async function refresh(sourceId: string): Promise<ActionResult> {
    if (stopped) return cancelled()
    const reason = refreshBlockReason(sourceId)
    if (reason !== null) {
      return { ok: false, error: new CatalogApiError('invalid', undefined, reason) }
    }
    const current = attempts.value[sourceId]
    if (current && (current.phase === 'sending' || current.phase === 'unknown')) return cancelled()

    const base: RefreshAttempt = {
      sourceId,
      operationId: newOperationId(),
      phase: 'sending',
      state: null,
      failureCode: null,
      error: null,
      checking: false,
    }
    setAttempt(sourceId, base)
    try {
      const operation = await api.refreshSource(sourceId, base.operationId, {})
      if (stopped) return cancelled()
      const applied = applyOperation(base, operation)
      setAttempt(sourceId, applied.attempt)
      if (applied.attempt.phase === 'done') void loadReceipts(sourceId)
      return applied.accepted
        ? { ok: true, value: applied.accepted }
        : { ok: false, error: applied.attempt.error }
    } catch (error) {
      if (stopped) return cancelled()
      setAttempt(sourceId, {
        ...base,
        phase: isDefinitiveRejection(error) ? 'rejected' : 'unknown',
        error,
      })
      return { ok: false, error }
    }
  }

  /** 结果未知时的唯一恢复路径：GET 查询同一操作，永远不重新 POST。 */
  async function checkOperation(sourceId: string): Promise<ActionResult> {
    if (stopped) return cancelled()
    const current = attempts.value[sourceId]
    if (!current || current.phase !== 'unknown' || current.checking) return cancelled()
    setAttempt(sourceId, { ...current, checking: true })
    try {
      const operation = await api.fetchFetchOperation(sourceId, current.operationId, {})
      if (stopped) return cancelled()
      const applied = applyOperation(current, operation)
      setAttempt(sourceId, applied.attempt)
      if (applied.attempt.phase === 'done') void loadReceipts(sourceId)
      return applied.accepted
        ? { ok: true, value: applied.accepted }
        : { ok: false, error: applied.attempt.error }
    } catch (error) {
      if (stopped) return cancelled()
      if (error instanceof CatalogApiError && error.kind === 'not_found') {
        // 服务端没有这个操作的记录：没有预留，也就没有发出过请求。
        setAttempt(sourceId, { ...current, phase: 'not_recorded', error, checking: false })
      } else {
        setAttempt(sourceId, { ...current, error, checking: false })
      }
      return { ok: false, error }
    }
  }

  async function runHistory(siteId: string, sourceId: string | null, cursor: string | null) {
    if (stopped) return
    historyController?.abort()
    const controller = new AbortController()
    historyController = controller
    const id = ++historySequence
    const append = cursor !== null
    const base = history.value
    history.value = append
      ? { ...base, phase: 'loading', error: null }
      : { ...EMPTY_HISTORY, siteId, sourceId, phase: 'loading' }
    try {
      const page = await api.fetchSiteSources(
        siteId,
        { source_id: sourceId ?? undefined, cursor: cursor ?? undefined },
        { signal: controller.signal },
      )
      if (id !== historySequence) return
      history.value = {
        siteId,
        sourceId,
        phase: 'ready',
        items: append ? [...base.items, ...(page.items ?? [])] : (page.items ?? []),
        total: page.total ?? 0,
        cursor: page.cursor ?? null,
        error: null,
      }
    } catch (error) {
      if (id !== historySequence) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      history.value = { ...history.value, phase: 'error', error }
    }
  }

  function loadHistory(siteId: string, sourceId: string | null = null) {
    return runHistory(siteId, sourceId, null)
  }

  function loadMoreHistory() {
    const current = history.value
    if (current.siteId === null || current.cursor === null || current.phase === 'loading') {
      return Promise.resolve()
    }
    return runHistory(current.siteId, current.sourceId, current.cursor)
  }

  function stop() {
    stopped = true
    capabilityController?.abort()
    historyController?.abort()
    capabilitySequence++
    historySequence++
  }

  if (getCurrentScope()) onScopeDispose(stop)

  if (options.autoLoad !== false) void loadCapabilities()

  return {
    capabilities,
    receipts,
    attempts,
    history,
    canRefresh,
    refreshBlockReason,
    loadCapabilities,
    loadReceipts,
    refresh,
    checkOperation,
    loadHistory,
    loadMoreHistory,
    stop,
  }
}
