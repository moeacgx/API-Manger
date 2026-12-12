// 运营首页只读状态机。
//
// - 进入页面只读取已授权目录线路里的精确（用途，模型）键；首页数据只在显式选择后读取，不预取。
// - 每次读取带序号与会话代际：重新选择、停用、卸载、角色变化与会话结束都会作废旧响应。
// - 401 清空全部；403：选择器被拒绝则失败即关闭并清空，首页被拒绝只清除该范围的数据。
// - 没有轮询、写入或自动重试；失败只能由操作者显式重新读取。

import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { onSessionUnauthorized, sessionEpoch } from '@/api/session-guard'
import {
  OperationsApiError,
  operationsApi,
  type OperationsApi,
  type OperationsHome,
  type ScopeChoice,
} from '@/api/operations'

export type LoadPhase = 'idle' | 'loading' | 'ready' | 'error'
export type HomePhase = LoadPhase | 'forbidden' | 'unauthorized'

export interface ChoicesState {
  phase: LoadPhase
  items: ScopeChoice[]
  page: number
  hasMore: boolean
  loadingMore: boolean
  error: unknown
}

export interface HomeState {
  phase: HomePhase
  scope: ScopeChoice | null
  data: OperationsHome | null
  error: unknown
}

export interface UseOperationsHomeOptions {
  /** 仅测试注入；生产使用同源客户端。 */
  api?: OperationsApi
  autoLoad?: boolean
  /**
   * 范围列表就绪后，自动读取首个已授权范围作为默认范围。
   * 只读取一个默认范围，不遍历多个范围；首页首屏（待办、最近上新、成本）因此无需先手动选择。
   */
  autoSelectDefault?: boolean
}

const noChoices = (): ChoicesState => ({
  phase: 'idle',
  items: [],
  page: 0,
  hasMore: false,
  loadingMore: false,
  error: null,
})
const noHome = (): HomeState => ({ phase: 'idle', scope: null, data: null, error: null })

function kindOf(error: unknown): string | null {
  return error instanceof OperationsApiError ? error.kind : null
}

export function sameScope(a: ScopeChoice | null, b: ScopeChoice | null): boolean {
  return a !== null && b !== null && a.category_key === b.category_key && a.model_key === b.model_key
}

export function useOperationsHome(options: UseOperationsHomeOptions = {}) {
  const api = options.api ?? operationsApi
  const choices = shallowRef<ChoicesState>(noChoices())
  const home = shallowRef<HomeState>(noHome())

  let stopped = false
  let choicesCtl: AbortController | null = null
  let choicesSeq = 0
  let homeCtl: AbortController | null = null
  let homeSeq = 0

  function fenceChoices() {
    choicesSeq += 1
    choicesCtl?.abort()
    choicesCtl = null
  }

  function fenceHome() {
    homeSeq += 1
    homeCtl?.abort()
    homeCtl = null
  }

  /** 选择器被当前 403 拒绝：失败即关闭，清空列表、选择与首页数据，但不结束会话。 */
  function failClosed(error: unknown) {
    fenceChoices()
    fenceHome()
    choices.value = { ...noChoices(), phase: 'error', error }
    home.value = noHome()
  }

  /** 当前会话 401：清空所有数据，避免旧会话内容落到新会话。 */
  function clearAll(error: unknown) {
    fenceChoices()
    fenceHome()
    choices.value = { ...noChoices(), phase: 'error', error }
    home.value = { phase: 'unauthorized', scope: null, data: null, error }
  }

  async function loadChoices(reset = true) {
    if (stopped) return
    fenceChoices()
    const ctl = new AbortController()
    choicesCtl = ctl
    const seq = choicesSeq
    const startedIn = sessionEpoch()
    const before = choices.value
    const page = reset ? 1 : before.page + 1
    if (reset) {
      // 重新读取列表会替换所有选择，旧选择与其数据一并清除。
      fenceHome()
      home.value = noHome()
      choices.value = { ...noChoices(), phase: 'loading' }
    } else {
      choices.value = { ...before, phase: 'loading', loadingMore: true, error: null }
    }
    try {
      const result = await api.fetchChoices(page, { signal: ctl.signal })
      if (stopped || seq !== choicesSeq || startedIn !== sessionEpoch()) return
      const items = reset ? [] : before.items.slice()
      for (const choice of result.choices) {
        if (!items.some((item) => sameScope(item, choice))) items.push(choice)
      }
      choices.value = { phase: 'ready', items, page, hasMore: result.hasMore, loadingMore: false, error: null }
      // 自动读取首个已授权范围：只读一个默认范围，保证首屏待办/上新/成本有数据，不遍历多个范围。
      if (options.autoSelectDefault === true && reset && items.length > 0) {
        void loadHome(items[0]!)
      }
    } catch (error) {
      if (stopped || seq !== choicesSeq) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        const items = choices.value.items
        choices.value = { ...choices.value, phase: items.length > 0 ? 'ready' : 'idle', loadingMore: false }
        return
      }
      if (kind === 'unauthorized') return clearAll(error)
      if (kind === 'forbidden') return failClosed(error)
      choices.value = { ...choices.value, phase: 'error', loadingMore: false, error }
    }
  }

  async function loadHome(scope: ScopeChoice) {
    if (stopped) return
    fenceHome()
    const ctl = new AbortController()
    homeCtl = ctl
    const seq = homeSeq
    const startedIn = sessionEpoch()
    home.value = { phase: 'loading', scope, data: null, error: null }
    try {
      const data = await api.fetchHome(scope, { signal: ctl.signal })
      if (stopped || seq !== homeSeq || startedIn !== sessionEpoch()) return
      home.value = { phase: 'ready', scope, data, error: null }
    } catch (error) {
      if (stopped || seq !== homeSeq) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        home.value = { phase: 'idle', scope, data: null, error: null }
        return
      }
      if (kind === 'unauthorized') return clearAll(error)
      home.value = { phase: kind === 'forbidden' ? 'forbidden' : 'error', scope, data: null, error }
    }
  }

  function loadMoreChoices() {
    const state = choices.value
    if (stopped || state.phase === 'loading' || state.loadingMore || !state.hasMore) return
    return loadChoices(false)
  }

  function refreshChoices() {
    return loadChoices(true)
  }

  /** 只接受当前列表里出现过的范围；不推断别名，也不读取列表之外的键。 */
  function select(scope: ScopeChoice) {
    if (!choices.value.items.some((item) => sameScope(item, scope))) return
    return loadHome(scope)
  }

  function reload() {
    const scope = home.value.scope
    if (scope === null) return
    return loadHome(scope)
  }

  function clearSelection() {
    fenceHome()
    home.value = noHome()
  }

  /** 角色或页面上下文变化：作废在途读取并清空所有数据，由调用方显式重新读取。 */
  function reset() {
    fenceChoices()
    fenceHome()
    choices.value = noChoices()
    home.value = noHome()
  }

  /** KeepAlive 停用：取消在途读取并栅栏化旧响应，不留后台请求。 */
  function deactivate() {
    fenceChoices()
    fenceHome()
    const state = choices.value
    if (state.phase === 'loading') {
      choices.value = { ...state, phase: state.items.length > 0 ? 'ready' : 'idle', loadingMore: false }
    }
    if (home.value.phase === 'loading') home.value = { ...home.value, phase: 'idle', data: null }
  }

  const stopListening = onSessionUnauthorized(() => {
    if (!stopped) clearAll(new OperationsApiError('unauthorized'))
  })

  function stop() {
    if (stopped) return
    stopped = true
    fenceChoices()
    fenceHome()
    stopListening()
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoLoad !== false) void loadChoices(true)

  return {
    choices,
    home,
    loadChoices,
    loadMoreChoices,
    refreshChoices,
    select,
    reload,
    clearSelection,
    reset,
    deactivate,
    stop,
  }
}

export type OperationsHomeController = ReturnType<typeof useOperationsHome>
