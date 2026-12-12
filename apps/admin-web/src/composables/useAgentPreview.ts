// 对话旁“操作预览”的状态机：显式选择已有资格任务，先预览再提交，管理员明确批准或驳回。
//
// - 候选、选中任务与运行都只来自本次服务端响应；切换选中即清掉上一项的运行与结果。
// - 每次读写带序号与会话代际：切页、卸载、401 后取消在途请求，迟到响应不落回界面。
// - 未知写结果只提供“读取运行历史核对”；不自动重试，也不把写入乐观标成功。
// - 批准成功后的文案只按 status/binding_status 说明队列，不宣称已分配、已同步或已执行。

import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { opsAgentApi, OpsAgentApiError, type OpsAgentApi } from '@/api/ops-agent'
import type { CandidatesPage, JobRef, Run, RunAction, RunEventKind } from '@/api/ops-agent-contract'
import { onSessionUnauthorized, sessionEpoch } from '@/api/session-guard'

export type CandidatesPhase = 'idle' | 'loading' | 'ready' | 'error'
export interface CandidatesState {
  phase: CandidatesPhase
  items: JobRef[]
  truncated: boolean
  error: unknown
}

export type WritePhase = 'idle' | 'loading' | 'ready' | 'error' | 'unknown'
/** 需要用户操作的紧凑状态：过期、上下文变化、结果未知、无权限、未开通、输入无效。 */
export type WriteNotice = 'expired' | 'context_changed' | 'unknown' | 'forbidden' | 'unavailable' | 'invalid' | null

export interface WriteState {
  phase: WritePhase
  /** 最近一次写动作；只用于显示进度，不改变事实。 */
  action: RunAction | 'preview' | null
  error: unknown
  notice: WriteNotice
}

export interface UseAgentPreviewOptions {
  api?: OpsAgentApi
  autoLoad?: boolean
}

const idleCandidates = (): CandidatesState => ({ phase: 'idle', items: [], truncated: false, error: null })
const idleWrite = (): WriteState => ({ phase: 'idle', action: null, error: null, notice: null })

function kindOf(error: unknown) {
  return error instanceof OpsAgentApiError ? error.kind : null
}

export function useAgentPreview(options: UseAgentPreviewOptions = {}) {
  const api = options.api ?? opsAgentApi
  const candidates = shallowRef<CandidatesState>(idleCandidates())
  const selected = shallowRef<JobRef | null>(null)
  const run = shallowRef<Run | null>(null)
  const write = shallowRef<WriteState>(idleWrite())

  let stopped = false
  let candidatesCtl: AbortController | null = null
  let candidatesSeq = 0
  let writeCtl: AbortController | null = null
  let writeSeq = 0
  let reconcileSeq = 0

  function fenceCandidates() {
    candidatesSeq += 1
    candidatesCtl?.abort()
    candidatesCtl = null
  }
  function fenceWrite() {
    writeSeq += 1
    writeCtl?.abort()
    writeCtl = null
  }
  function fenceReconcile() {
    reconcileSeq += 1
  }

  /** 401：清空候选、选中与运行；旧会话结果不落到新会话。 */
  function clearAll(error: unknown) {
    fenceCandidates()
    fenceWrite()
    fenceReconcile()
    candidates.value = { ...idleCandidates(), phase: 'error', error }
    selected.value = null
    run.value = null
    write.value = idleWrite()
  }

  /** 403：范围/角色无权，清除候选与运行，但保留登录会话。 */
  function failClosed(error: unknown) {
    fenceCandidates()
    fenceWrite()
    fenceReconcile()
    candidates.value = { ...idleCandidates(), phase: 'error', error }
    selected.value = null
    run.value = null
    write.value = { ...idleWrite(), phase: 'error', notice: 'forbidden', error }
  }

  async function loadCandidates() {
    if (stopped) return
    fenceCandidates()
    const ctl = new AbortController()
    candidatesCtl = ctl
    const seq = candidatesSeq
    const startedIn = sessionEpoch()
    candidates.value = { ...idleCandidates(), phase: 'loading' }
    try {
      const page = await api.fetchCandidates({ signal: ctl.signal })
      if (stopped || seq !== candidatesSeq || startedIn !== sessionEpoch()) return
      candidates.value = { phase: 'ready', items: page.items, truncated: page.truncated, error: null }
      // 选中项只保留仍在本次列表里的任务；候选变化后旧运行不再可用。
      if (selected.value !== null && !page.items.some((item) => item.jobId === selected.value!.jobId)) {
        selected.value = null
        run.value = null
        write.value = idleWrite()
      }
    } catch (error) {
      if (stopped || seq !== candidatesSeq) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        candidates.value = {
          ...candidates.value,
          phase: candidates.value.items.length > 0 ? 'ready' : 'idle',
        }
        return
      }
      if (kind === 'unauthorized') return clearAll(error)
      if (kind === 'forbidden') return failClosed(error)
      candidates.value = { ...candidates.value, phase: 'error', error }
    }
  }

  /** 只接受本次候选列表里出现过的任务；切换选中清空上一项的运行与写入结果。 */
  function select(jobId: string) {
    if (stopped) return
    const found = candidates.value.items.find((item) => item.jobId === jobId)
    if (found === undefined) return
    if (selected.value?.jobId === found.jobId) return
    fenceWrite()
    selected.value = found
    run.value = null
    write.value = idleWrite()
  }

  function clearSelection() {
    fenceWrite()
    selected.value = null
    run.value = null
    write.value = idleWrite()
  }

  async function perform(action: RunAction | 'preview') {
    // 结果未知时禁止再发写请求：先读回历史核对，避免重复排队或重复审批。
    if (stopped || write.value.phase === 'loading' || write.value.phase === 'unknown') return
    const target = selected.value
    const current = run.value
    if (target === null) return
    // 已过期（服务端状态或本机时间）的预览不能再提交，但允许对同一任务重新生成预览。
    const expiredCurrent = current !== null && Date.parse(current.expiresAt) <= Date.now()
    if (action === 'preview' && current !== null && current.status !== 'expired' && !expiredCurrent) return
    if (action !== 'preview' && (current === null || current.status !== 'previewed' && current.status !== 'awaiting_approval')) return
    fenceWrite()
    const ctl = new AbortController()
    writeCtl = ctl
    const seq = writeSeq
    const startedIn = sessionEpoch()
    write.value = { phase: 'loading', action, error: null, notice: null }
    try {
      let next: Run
      if (action === 'preview') {
        next = await api.createPreview(target, { signal: ctl.signal })
        if (stopped || seq !== writeSeq || startedIn !== sessionEpoch() || selected.value?.jobId !== target.jobId) return
      } else {
        if (current === null) return
        next = await api.transitionRun({ run: current, action }, { signal: ctl.signal })
        if (stopped || seq !== writeSeq || startedIn !== sessionEpoch() || run.value?.id !== current.id) return
      }
      run.value = next
      write.value = { phase: 'ready', action, error: null, notice: null }
    } catch (error) {
      if (stopped || seq !== writeSeq) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        write.value = { ...write.value, phase: 'idle' }
        return
      }
      if (kind === 'unauthorized') return clearAll(error)
      if (kind === 'forbidden') return failClosed(error)
      if (kind === 'expired') {
        write.value = { phase: 'error', action, error, notice: 'expired' }
        return
      }
      if (kind === 'context_changed') {
        // 版本或状态变化：旧运行不可再提交/批准，清掉运行并要求重新预览。
        run.value = null
        write.value = { phase: 'error', action, error, notice: 'context_changed' }
        return
      }
      if (kind === 'unknown_write') {
        write.value = { phase: 'unknown', action, error, notice: 'unknown' }
        return
      }
      if (kind === 'unavailable') {
        write.value = { phase: 'error', action, error, notice: 'unavailable' }
        return
      }
      if (kind === 'invalid_input') {
        write.value = { phase: 'error', action, error, notice: 'invalid' }
        return
      }
      write.value = { phase: 'error', action, error, notice: null }
    }
  }

  const preview = () => perform('preview')
  const submit = () => perform('submit')
  const approve = () => perform('approve')
  const reject = () => perform('reject')

  /**
   * 未知写结果核对：只读运行历史，按 run id 找同一条；预览未知时按选中任务找唯一的新预览。
   * 找不到就保持“未确认”，不自动重试、不推测成功。
   */
  async function reconcile() {
    if (stopped || write.value.phase !== 'unknown') return
    fenceReconcile()
    const seq = reconcileSeq
    const startedIn = sessionEpoch()
    const known = run.value
    const target = selected.value
    write.value = { ...write.value, phase: 'loading' }
    try {
      const page = await api.fetchRuns()
      if (stopped || seq !== reconcileSeq || startedIn !== sessionEpoch()) return
      let found: Run | undefined
      if (known !== null) {
        found = page.items.find((item) => item.id === known.id)
      } else if (target !== null) {
        const matches = page.items.filter(
          (item) => item.job.jobId === target.jobId && item.status === 'previewed',
        )
        found = matches.length === 1 ? matches[0] : undefined
      }
      if (found !== undefined) {
        run.value = found
        write.value = { phase: 'ready', action: write.value.action, error: null, notice: null }
        return
      }
      write.value = { phase: 'unknown', action: write.value.action, error: write.value.error, notice: 'unknown' }
    } catch (error) {
      if (stopped || seq !== reconcileSeq) return
      const kind = kindOf(error)
      if (kind === 'unauthorized') return clearAll(error)
      if (kind === 'forbidden') return failClosed(error)
      write.value = { phase: 'unknown', action: write.value.action, error, notice: 'unknown' }
    }
  }

  /** 停用、离开页面或切页：取消在途请求并清除候选、选中与运行。 */
  function reset() {
    fenceCandidates()
    fenceWrite()
    fenceReconcile()
    candidates.value = idleCandidates()
    selected.value = null
    run.value = null
    write.value = idleWrite()
  }

  const stopListening = onSessionUnauthorized(() => {
    if (!stopped) clearAll(new OpsAgentApiError('unauthorized'))
  })

  function stop() {
    if (stopped) return
    stopped = true
    fenceCandidates()
    fenceWrite()
    fenceReconcile()
    stopListening()
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoLoad !== false) void loadCandidates()

  return {
    candidates,
    selected,
    run,
    write,
    loadCandidates,
    select,
    clearSelection,
    preview,
    submit,
    approve,
    reject,
    reconcile,
    reset,
    deactivate: reset,
    stop,
  }
}

export type AgentPreviewController = ReturnType<typeof useAgentPreview>
export { type CandidatesPage, type RunEventKind }
