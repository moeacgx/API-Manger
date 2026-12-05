// 运行历史状态机：只在打开历史页签时读取，按服务端返回的最近记录展示并展开详情。
// 过滤只作用于已读列表，不触发新请求；401/403 清空旧视图；切页或卸载取消在途读取。

import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { opsAgentApi, OpsAgentApiError, type OpsAgentApi } from '@/api/ops-agent'
import type { Run } from '@/api/ops-agent-contract'
import { onSessionUnauthorized, sessionEpoch } from '@/api/session-guard'

export type RunsPhase = 'idle' | 'loading' | 'ready' | 'error'
export interface RunsState {
  phase: RunsPhase
  items: Run[]
  truncated: boolean
  error: unknown
}

export interface UseAgentRunsOptions {
  api?: OpsAgentApi
  autoLoad?: boolean
}

const idle = (): RunsState => ({ phase: 'idle', items: [], truncated: false, error: null })

function kindOf(error: unknown) {
  return error instanceof OpsAgentApiError ? error.kind : null
}

export function useAgentRuns(options: UseAgentRunsOptions = {}) {
  const api = options.api ?? opsAgentApi
  const runs = shallowRef<RunsState>(idle())

  let stopped = false
  let ctl: AbortController | null = null
  let seq = 0

  function fence() {
    seq += 1
    ctl?.abort()
    ctl = null
  }

  function clearAll(error: unknown) {
    fence()
    runs.value = { ...idle(), phase: 'error', error }
  }

  async function load() {
    if (stopped) return
    fence()
    const current = new AbortController()
    ctl = current
    const id = seq
    const startedIn = sessionEpoch()
    runs.value = { ...idle(), phase: 'loading' }
    try {
      const page = await api.fetchRuns({ signal: current.signal })
      if (stopped || id !== seq || startedIn !== sessionEpoch()) return
      runs.value = { phase: 'ready', items: page.items, truncated: page.truncated, error: null }
    } catch (error) {
      if (stopped || id !== seq) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        runs.value = { ...runs.value, phase: runs.value.items.length > 0 ? 'ready' : 'idle' }
        return
      }
      if (kind === 'unauthorized') return clearAll(error)
      if (kind === 'forbidden') return clearAll(error)
      runs.value = { ...runs.value, phase: 'error', error }
    }
  }

  function reset() {
    fence()
    runs.value = idle()
  }

  const stopListening = onSessionUnauthorized(() => {
    if (!stopped) clearAll(new OpsAgentApiError('unauthorized'))
  })

  function stop() {
    if (stopped) return
    stopped = true
    fence()
    stopListening()
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoLoad !== false) void load()

  return { runs, load, refresh: load, reset, deactivate: reset, stop }
}

export type AgentRunsController = ReturnType<typeof useAgentRuns>
