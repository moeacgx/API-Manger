// Agent 模型连接草稿状态机（合同：.tmp/agent-model-connection-20261206/contract.md）。
// - 只在设置抽屉打开后读取一次；获取模型与保存只在用户显式点击时发出，没有轮询或自动重试。
// - 未提交的令牌只存在这份内存状态里：保存成功、改地址、重新读取、关闭（reset/stop）、401/403、会话换代都会清除，
//   不写浏览器存储，不进日志，也不出现在任何反馈里；反馈只用固定枚举。
// - 改地址或改令牌会作废在途请求并清空模型列表；换了地址必须重新提交令牌，只有同一已保存地址才可复用已存令牌。
// - 每次请求带序号、会话代际与配置版本；迟到的回执一律丢弃，保存以服务端成功回执为准。

import { computed, getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { modelConnectionApi, type ModelConnectionApi } from '@/api/agent-model-connection'
import {
  ModelConnectionApiError,
  isApiToken,
  normalizeBaseUrl,
  sameBaseUrl,
  type ModelConnection,
  type ModelConnectionErrorKind,
} from '@/api/agent-model-connection-contract'
import { onSessionUnauthorized, sessionEpoch } from '@/api/session-guard'

export type ConnectionPhase = 'idle' | 'loading' | 'ready' | 'error'
export interface ConnectionState {
  phase: ConnectionPhase
  connection: ModelConnection | null
  error: ModelConnectionErrorKind | null
}
export interface Draft {
  baseUrl: string
  /** 未提交的令牌：只在内存里，保存确认、改地址、关闭、权限丢失时清除。 */
  token: string
  models: string[]
  model: string
}
export interface Busy {
  fetching: boolean
  saving: boolean
}
export type Feedback =
  | { kind: 'models'; count: number }
  | { kind: 'saved' }
  | { kind: 'address_changed' }
  | { kind: 'error'; error: ModelConnectionErrorKind }
  | null

export interface UseAgentModelConnectionOptions {
  api?: ModelConnectionApi
  autoLoad?: boolean
}

const emptyDraft = (): Draft => ({ baseUrl: '', token: '', models: [], model: '' })
const idleBusy = (): Busy => ({ fetching: false, saving: false })
const kindOf = (error: unknown): ModelConnectionErrorKind => (error instanceof ModelConnectionApiError ? error.kind : 'failed')

export function useAgentModelConnection(options: UseAgentModelConnectionOptions = {}) {
  const api = options.api ?? modelConnectionApi
  const state = shallowRef<ConnectionState>({ phase: 'idle', connection: null, error: null })
  const draft = shallowRef<Draft>(emptyDraft())
  const busy = shallowRef<Busy>(idleBusy())
  const feedback = shallowRef<Feedback>(null)

  let stopped = false
  let loadCtl: AbortController | null = null
  let loadSeq = 0
  let opCtl: AbortController | null = null
  let opSeq = 0

  function fenceLoad() {
    loadSeq += 1
    loadCtl?.abort()
    loadCtl = null
  }
  function fenceOp() {
    opSeq += 1
    opCtl?.abort()
    opCtl = null
    busy.value = idleBusy()
  }

  const canManage = computed(() => state.value.connection?.canManage === true)
  const reuse = computed(() => {
    const c = state.value.connection
    return c !== null && c.tokenConfigured && sameBaseUrl(draft.value.baseUrl, c.baseUrl)
  })
  /** 令牌字段为空且不是同一已保存地址时没有可用令牌（undefined）；空且可复用发 null。 */
  function tokenToSend(): string | null | undefined {
    if (draft.value.token !== '') return isApiToken(draft.value.token) ? draft.value.token : undefined
    return reuse.value ? null : undefined
  }
  const canFetch = computed(
    () =>
      canManage.value &&
      !busy.value.fetching &&
      !busy.value.saving &&
      normalizeBaseUrl(draft.value.baseUrl) !== null &&
      tokenToSend() !== undefined,
  )
  const dirty = computed(() => {
    const c = state.value.connection
    if (c === null) return false
    return draft.value.token !== '' || !sameBaseUrl(draft.value.baseUrl, c.baseUrl) || draft.value.model !== (c.defaultModel ?? '')
  })
  const canSave = computed(() => canFetch.value && draft.value.models.includes(draft.value.model) && dirty.value)

  function savedDefaultFor(address: string): string {
    const c = state.value.connection
    return c !== null && sameBaseUrl(address, c.baseUrl) ? (c.defaultModel ?? '') : ''
  }

  /** 401/403：清空连接、草稿与未提交的令牌，旧会话的任何内容都不留。 */
  function clearAll(error: ModelConnectionErrorKind) {
    fenceLoad()
    fenceOp()
    state.value = { phase: 'error', connection: null, error }
    draft.value = emptyDraft()
    feedback.value = null
  }

  function applyConnection(connection: ModelConnection) {
    state.value = { phase: 'ready', connection, error: null }
    draft.value = { baseUrl: connection.baseUrl ?? '', token: '', models: [], model: connection.defaultModel ?? '' }
  }

  async function load() {
    if (stopped) return
    fenceLoad()
    fenceOp()
    const ctl = new AbortController()
    loadCtl = ctl
    const seq = loadSeq
    const startedIn = sessionEpoch()
    state.value = { phase: 'loading', connection: state.value.connection, error: null }
    draft.value = { ...draft.value, token: '', models: [] }
    feedback.value = null
    try {
      const connection = await api.fetchModelConnection({ signal: ctl.signal })
      if (stopped || seq !== loadSeq || startedIn !== sessionEpoch()) return
      applyConnection(connection)
    } catch (error) {
      if (stopped || seq !== loadSeq) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        state.value = { ...state.value, phase: state.value.connection === null ? 'idle' : 'ready' }
        return
      }
      if (kind === 'unauthorized' || kind === 'forbidden') return clearAll(kind)
      state.value = { phase: 'error', connection: state.value.connection, error: kind }
    }
  }

  /** 改地址：令牌与模型列表一并作废；回到已保存地址时恢复已保存的默认模型。 */
  function setBaseUrl(value: string) {
    if (value === draft.value.baseUrl) return
    fenceOp()
    draft.value = { baseUrl: value, token: '', models: [], model: savedDefaultFor(value) }
    const c = state.value.connection
    feedback.value =
      c !== null && c.configured && value.trim() !== '' && !sameBaseUrl(value, c.baseUrl) ? { kind: 'address_changed' } : null
  }

  /** 改令牌：此前获取的列表不再对应当前令牌，一并作废。 */
  function setToken(value: string) {
    if (value === draft.value.token) return
    fenceOp()
    draft.value = { ...draft.value, token: value, models: [], model: savedDefaultFor(draft.value.baseUrl) }
    feedback.value = null
  }

  function selectModel(model: string) {
    if (!draft.value.models.includes(model)) return
    draft.value = { ...draft.value, model }
    feedback.value = null
  }

  /** 保存之外的失败：401/403 失败即关闭；冲突与未知结果清掉令牌与列表并要求重新读取核对。 */
  function failOp(error: unknown, seq: number) {
    if (stopped || seq !== opSeq) return
    const kind = kindOf(error)
    busy.value = idleBusy()
    if (kind === 'cancelled') return
    if (kind === 'unauthorized' || kind === 'forbidden') return clearAll(kind)
    if (kind === 'version_conflict' || kind === 'unknown_write') {
      draft.value = { ...draft.value, token: '', models: [], model: savedDefaultFor(draft.value.baseUrl) }
    }
    feedback.value = { kind: 'error', error: kind }
  }

  async function fetchModels() {
    const c = state.value.connection
    const d = draft.value
    const token = tokenToSend()
    if (stopped || c === null || !canFetch.value || token === undefined) return
    fenceOp()
    const ctl = new AbortController()
    opCtl = ctl
    const seq = opSeq
    const startedIn = sessionEpoch()
    busy.value = { fetching: true, saving: false }
    feedback.value = null
    try {
      const list = await api.fetchModels({ expectedRevision: c.revision, baseUrl: d.baseUrl, apiToken: token }, { signal: ctl.signal })
      if (stopped || seq !== opSeq || startedIn !== sessionEpoch() || state.value.connection !== c) return
      draft.value = { ...draft.value, models: list.models, model: list.models.includes(d.model) ? d.model : '' }
      busy.value = idleBusy()
      feedback.value = { kind: 'models', count: list.models.length }
    } catch (error) {
      failOp(error, seq)
    }
  }

  async function save() {
    const c = state.value.connection
    const d = draft.value
    const token = tokenToSend()
    if (stopped || c === null || !canSave.value || token === undefined) return
    fenceOp()
    const ctl = new AbortController()
    opCtl = ctl
    const seq = opSeq
    const startedIn = sessionEpoch()
    busy.value = { fetching: false, saving: true }
    feedback.value = null
    try {
      const receipt = await api.saveModelConnection(
        { expectedRevision: c.revision, baseUrl: d.baseUrl, apiToken: token, defaultModel: d.model },
        { signal: ctl.signal },
      )
      if (stopped || seq !== opSeq || startedIn !== sessionEpoch() || state.value.connection !== c) return
      applyConnection(receipt)
      busy.value = idleBusy()
      feedback.value = { kind: 'saved' }
    } catch (error) {
      failOp(error, seq)
    }
  }

  /** 关闭抽屉、离开页面或换账号：取消在途请求并清除连接、草稿与未提交的令牌。 */
  function reset() {
    fenceLoad()
    fenceOp()
    state.value = { phase: 'idle', connection: null, error: null }
    draft.value = emptyDraft()
    feedback.value = null
  }

  const stopListening = onSessionUnauthorized(() => {
    if (!stopped) clearAll('unauthorized')
  })

  function stop() {
    if (stopped) return
    stopped = true
    fenceLoad()
    fenceOp()
    draft.value = emptyDraft()
    stopListening()
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoLoad !== false) void load()

  return {
    state,
    draft,
    busy,
    feedback,
    canManage,
    reuse,
    canFetch,
    canSave,
    dirty,
    load,
    refresh: load,
    setBaseUrl,
    setToken,
    selectModel,
    fetchModels,
    save,
    reset,
    deactivate: reset,
    stop,
  }
}

export type ModelConnectionController = ReturnType<typeof useAgentModelConnection>
