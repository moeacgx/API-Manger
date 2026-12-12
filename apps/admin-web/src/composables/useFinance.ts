import { computed, getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import {
  financeApi,
  FinanceApiError,
  MAX_SELECTED_TARGETS,
  TARGET_PAGE_DEFAULT,
  TARGET_PAGE_MAX,
  type FinanceApi,
  type FinanceDetail,
  type FinanceTargetChoice,
} from '@/api/finance'
import { onSessionUnauthorized, sessionEpoch } from '@/api/session-guard'

// 正式「财务总览」只读状态机。
//
// 一致性约束：
// - 每个读取都带序号、代际与会话代际；只允许“当前选择、当前代际、当前会话”的响应写入界面。
// - 选择变化、KeepAlive 停用、卸载或会话代际变化都会取消在途请求并栅栏化旧响应。
// - 游标由服务端原样返回、原样回传；空页也可能仍有后续授权目标，只按游标续查，不猜隐藏键。
// - 只为“当前列表里、被显式选中”的目标请求数据；不做轮询、不预取、不跨目标/币种聚合。
// - 403/401 清除已拒绝的数据；503 保留可重试状态；没有记录不补零。

export type FinanceTargetPhase = 'idle' | 'loading' | 'ready' | 'error'

export interface FinanceTargetsState {
  phase: FinanceTargetPhase
  items: FinanceTargetChoice[]
  nextCursor: string | null
  hasMore: boolean
  loadingMore: boolean
  error: unknown
}

export type FinanceDetailPhase = 'idle' | 'loading' | 'ready' | 'error' | 'forbidden' | 'unauthorized'

export interface FinanceDetailsState {
  phase: FinanceDetailPhase
  items: FinanceDetail[]
  asOf: number | null
  requestedTargets: string[]
  error: unknown
}

export interface UseFinanceOptions {
  /** 仅测试注入；生产使用同源客户端。 */
  api?: FinanceApi
  autoLoad?: boolean
  limit?: number
}

function idleTargets(): FinanceTargetsState {
  return { phase: 'idle', items: [], nextCursor: null, hasMore: false, loadingMore: false, error: null }
}

function idleDetails(): FinanceDetailsState {
  return { phase: 'idle', items: [], asOf: null, requestedTargets: [], error: null }
}

function isCancelled(error: unknown): boolean {
  return error instanceof FinanceApiError && error.kind === 'cancelled'
}

export function useFinance(options: UseFinanceOptions = {}) {
  const api = options.api ?? financeApi
  const limit = Math.min(TARGET_PAGE_MAX, Math.max(1, options.limit ?? TARGET_PAGE_DEFAULT))

  const targets = shallowRef<FinanceTargetsState>(idleTargets())
  const selection = shallowRef<string[]>([])
  const details = shallowRef<FinanceDetailsState>(idleDetails())

  let stopped = false

  let targetsController: AbortController | null = null
  let targetsSeq = 0
  let targetsEpoch = 0

  let detailsController: AbortController | null = null
  let detailsSeq = 0
  let detailsEpoch = 0

  function presentSelectors(): Set<string> {
    return new Set(targets.value.items.map((item) => item.selector))
  }

  /** 只保留当前列表里仍返回的选择器；被移除的目标不再请求。返回是否发生变化。 */
  function pruneSelection(): boolean {
    const present = presentSelectors()
    const next = selection.value.filter((selector) => present.has(selector))
    if (next.length === selection.value.length) return false
    selection.value = next
    return true
  }

  function clearDetails(error: unknown = null, phase: FinanceDetailPhase = 'idle') {
    detailsController?.abort()
    detailsController = null
    detailsSeq += 1
    details.value = { phase, items: [], asOf: null, requestedTargets: [], error }
  }

  /**
   * 选择器读取被当前 403 拒绝时失败即关闭：清空目标、续查游标、选择与详情，
   * 取消/栅栏化所有在途详情读取，但不结束登录会话；之后只能显式重新读取列表。
   */
  function failClosedSelector(error: FinanceApiError) {
    targetsEpoch += 1
    targetsSeq += 1
    targetsController?.abort()
    targetsController = null
    detailsEpoch += 1
    detailsSeq += 1
    detailsController?.abort()
    detailsController = null
    selection.value = []
    targets.value = { phase: 'error', items: [], nextCursor: null, hasMore: false, loadingMore: false, error }
    // 详情不是被单独拒绝，而是随选择一起清空；选择已空，页面回到“请选择目标”。
    details.value = idleDetails()
  }

  async function loadTargets(reset = true) {
    if (stopped) return
    const controller = new AbortController()
    targetsController?.abort()
    targetsController = controller
    const seq = ++targetsSeq
    const epoch = targetsEpoch
    const startedIn = sessionEpoch()

    const cursor = reset ? null : targets.value.nextCursor
    if (reset) {
      targets.value = { phase: 'loading', items: [], nextCursor: null, hasMore: false, loadingMore: false, error: null }
    } else {
      targets.value = { ...targets.value, phase: 'loading', loadingMore: true, error: null }
    }

    try {
      const page = await api.fetchTargets(
        reset ? { limit } : { limit, cursor },
        { signal: controller.signal },
      )
      if (stopped || seq !== targetsSeq || epoch !== targetsEpoch || startedIn !== sessionEpoch()) return
      const items = reset ? [] : targets.value.items.slice()
      for (const item of page.items) {
        if (!items.some((entry) => entry.selector === item.selector)) items.push(item)
      }
      // 空页也可能是“隐藏候选都被跳过”的可续页：只认 next_cursor，不推断隐藏键。
      targets.value = {
        phase: 'ready',
        items,
        nextCursor: page.next_cursor,
        hasMore: page.next_cursor !== null,
        loadingMore: false,
        error: null,
      }
      if (pruneSelection()) {
        // 刷新后选择被裁剪：重新读取剩余目标，绝不继续请求已不再返回的目标。
        if (selection.value.length === 0) clearDetails()
        else void loadDetails(selection.value)
      }
    } catch (error) {
      if (isCancelled(error)) {
        if (!stopped && seq === targetsSeq && epoch === targetsEpoch) {
          targets.value = { ...targets.value, phase: 'ready', loadingMore: false }
        }
        return
      }
      if (error instanceof FinanceApiError && error.kind === 'unauthorized') {
        // sendProtected 已经结束会话代际；这里是当前 401，清空所有数据。
        clearAll(error)
        return
      }
      if (stopped || seq !== targetsSeq || epoch !== targetsEpoch) return
      if (error instanceof FinanceApiError && error.kind === 'forbidden') {
        // 选择器分页/刷新被当前 403 拒绝：不能留下旧条目、旧选择或旧游标。
        failClosedSelector(error)
        return
      }
      targets.value = { ...targets.value, phase: 'error', loadingMore: false, error }
    }
  }

  function loadMoreTargets() {
    if (stopped || targets.value.phase === 'loading' || targets.value.loadingMore || !targets.value.hasMore) {
      return
    }
    return loadTargets(false)
  }

  function refreshTargets() {
    return loadTargets(true)
  }

  async function loadDetails(selectors: readonly string[]) {
    if (stopped) return
    const present = presentSelectors()
    const unique: string[] = []
    for (const selector of selectors) {
      if (!present.has(selector) || unique.includes(selector)) continue
      if (unique.length >= MAX_SELECTED_TARGETS) break
      unique.push(selector)
    }
    if (unique.length === 0) {
      clearDetails()
      return
    }

    const controller = new AbortController()
    detailsController?.abort()
    detailsController = controller
    const seq = ++detailsSeq
    const epoch = detailsEpoch
    const startedIn = sessionEpoch()

    details.value = { phase: 'loading', items: [], asOf: null, requestedTargets: unique, error: null }

    try {
      if (unique.length === 1) {
        const detail = await api.fetchDetail(unique[0]!, { signal: controller.signal })
        if (stopped || seq !== detailsSeq || epoch !== detailsEpoch || startedIn !== sessionEpoch()) return
        details.value = { phase: 'ready', items: [detail], asOf: detail.as_of, requestedTargets: unique, error: null }
      } else {
        const home = await api.fetchHome(unique, { signal: controller.signal })
        if (stopped || seq !== detailsSeq || epoch !== detailsEpoch || startedIn !== sessionEpoch()) return
        details.value = { phase: 'ready', items: home.items, asOf: home.as_of, requestedTargets: unique, error: null }
      }
    } catch (error) {
      if (isCancelled(error)) return
      if (error instanceof FinanceApiError && error.kind === 'unauthorized') {
        clearAll(error)
        return
      }
      if (stopped || seq !== detailsSeq || epoch !== detailsEpoch) return
      if (error instanceof FinanceApiError && error.kind === 'forbidden') {
        // 明确拒绝：清除已请求目标的数据，不保留旧内容。
        details.value = { phase: 'forbidden', items: [], asOf: null, requestedTargets: unique, error }
        return
      }
      details.value = { phase: 'error', items: [], asOf: null, requestedTargets: unique, error }
    }
  }

  function selectTargets(selectors: readonly string[]) {
    const present = presentSelectors()
    const next: string[] = []
    for (const selector of selectors) {
      if (!present.has(selector) || next.includes(selector)) continue
      if (next.length >= MAX_SELECTED_TARGETS) break
      next.push(selector)
    }
    selection.value = next
    if (next.length === 0) {
      clearDetails()
      return
    }
    void loadDetails(next)
  }

  function toggleTarget(selector: string) {
    if (!presentSelectors().has(selector)) return
    const current = selection.value.slice()
    const index = current.indexOf(selector)
    if (index >= 0) current.splice(index, 1)
    else {
      if (current.length >= MAX_SELECTED_TARGETS) return
      current.push(selector)
    }
    selectTargets(current)
  }

  function clearSelection() {
    selectTargets([])
  }

  function retryDetails() {
    if (selection.value.length === 0) return
    return loadDetails(selection.value)
  }

  /** KeepAlive 停用：取消在途请求并栅栏化旧响应，保留已加载的数据。 */
  function deactivate() {
    targetsEpoch += 1
    targetsSeq += 1
    targetsController?.abort()
    targetsController = null
    detailsEpoch += 1
    detailsSeq += 1
    detailsController?.abort()
    detailsController = null
    if (targets.value.phase === 'loading') {
      targets.value = { ...targets.value, phase: 'ready', loadingMore: false }
    }
    if (details.value.phase === 'loading') {
      details.value = { ...details.value, phase: 'idle' }
    }
  }

  /** 会话结束（当前代际 401）：清空所有财务数据，避免旧会话内容落到新会话。 */
  function clearAll(error: unknown) {
    targetsEpoch += 1
    targetsSeq += 1
    targetsController?.abort()
    targetsController = null
    detailsEpoch += 1
    detailsSeq += 1
    detailsController?.abort()
    detailsController = null
    selection.value = []
    targets.value = { phase: 'error', items: [], nextCursor: null, hasMore: false, loadingMore: false, error }
    details.value = { phase: 'unauthorized', items: [], asOf: null, requestedTargets: [], error }
  }

  const stopListening = onSessionUnauthorized(() => {
    if (stopped) return
    clearAll(new FinanceApiError('unauthorized'))
  })

  function stop() {
    if (stopped) return
    stopped = true
    targetsEpoch += 1
    targetsSeq += 1
    detailsEpoch += 1
    detailsSeq += 1
    targetsController?.abort()
    targetsController = null
    detailsController?.abort()
    detailsController = null
    stopListening()
  }

  const selectedChoices = computed<FinanceTargetChoice[]>(() => {
    const bySelector = new Map(targets.value.items.map((item) => [item.selector, item]))
    return selection.value
      .map((selector) => bySelector.get(selector))
      .filter((item): item is FinanceTargetChoice => item !== undefined)
  })

  const choiceBySelector = computed<Map<string, FinanceTargetChoice>>(
    () => new Map(targets.value.items.map((item) => [item.selector, item])),
  )

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoLoad !== false) void loadTargets(true)

  return {
    targets,
    selection,
    details,
    selectedChoices,
    choiceBySelector,
    loadTargets,
    loadMoreTargets,
    refreshTargets,
    selectTargets,
    toggleTarget,
    clearSelection,
    retryDetails,
    deactivate,
    stop,
  }
}

export type FinanceController = ReturnType<typeof useFinance>
