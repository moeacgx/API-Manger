// Agent 设置：按获准实例读取后端报告的范围与真实开关；写成功以服务端回执为准。
// 冲突、越权或未知结果都不覆盖本地旧值，也不乐观改开关。

import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { opsAgentApi, OpsAgentApiError, type OpsAgentApi } from '@/api/ops-agent'
import type { AgentSetting, PreviewTtlMinutes } from '@/api/ops-agent-contract'
import { onSessionUnauthorized, sessionEpoch } from '@/api/session-guard'

export type SettingsPhase = 'idle' | 'loading' | 'ready' | 'error'
export interface SettingsState {
  phase: SettingsPhase
  items: AgentSetting[]
  truncated: boolean
  error: unknown
}
export type SaveNotice = 'conflict' | 'unknown' | 'forbidden' | 'unavailable' | 'invalid' | null
export interface SaveState {
  saving: boolean
  notice: SaveNotice
  error: unknown
}

export interface UseAgentSettingsOptions {
  api?: OpsAgentApi
  autoLoad?: boolean
}

const idle = (): SettingsState => ({ phase: 'idle', items: [], truncated: false, error: null })
const idleSave = (): SaveState => ({ saving: false, notice: null, error: null })

function kindOf(error: unknown) {
  return error instanceof OpsAgentApiError ? error.kind : null
}

export function useAgentSettings(options: UseAgentSettingsOptions = {}) {
  const api = options.api ?? opsAgentApi
  const settings = shallowRef<SettingsState>(idle())
  const saves = shallowRef<Record<string, SaveState>>({})

  let stopped = false
  let ctl: AbortController | null = null
  let seq = 0
  const writeCtl = new Map<string, AbortController>()
  const writeSeq = new Map<string, number>()

  function fence() {
    seq += 1
    ctl?.abort()
    ctl = null
  }
  function fenceWrite(instanceId: string) {
    writeSeq.set(instanceId, (writeSeq.get(instanceId) ?? 0) + 1)
    writeCtl.get(instanceId)?.abort()
    writeCtl.delete(instanceId)
  }
  function fenceAllWrites() {
    for (const instanceId of new Set([...writeCtl.keys(), ...writeSeq.keys()])) fenceWrite(instanceId)
  }

  function setSave(instanceId: string, value: SaveState) {
    saves.value = { ...saves.value, [instanceId]: value }
  }

  function clearAll(error: unknown) {
    fence()
    fenceAllWrites()
    settings.value = { ...idle(), phase: 'error', error }
    saves.value = {}
  }

  async function load() {
    if (stopped) return
    fence()
    const current = new AbortController()
    ctl = current
    const id = seq
    const startedIn = sessionEpoch()
    settings.value = { ...idle(), phase: 'loading' }
    try {
      const page = await api.fetchSettings({ signal: current.signal })
      if (stopped || id !== seq || startedIn !== sessionEpoch()) return
      settings.value = { phase: 'ready', items: page.items, truncated: page.truncated, error: null }
    } catch (error) {
      if (stopped || id !== seq) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        settings.value = { ...settings.value, phase: settings.value.items.length > 0 ? 'ready' : 'idle' }
        return
      }
      if (kind === 'unauthorized') return clearAll(error)
      if (kind === 'forbidden') return clearAll(error)
      settings.value = { ...settings.value, phase: 'error', error }
    }
  }

  /**
   * 保存单个实例：以当前行 revision 作为 expected_revision。
   * 成功只用回执替换该行；409/未知结果保留旧值并提示刷新核对。
   */
  async function save(instanceId: string, enabled: boolean, previewTtlMinutes: PreviewTtlMinutes) {
    if (stopped) return
    const current = settings.value.items.find((item) => item.instanceId === instanceId)
    if (current === undefined) return
    if (saves.value[instanceId]?.saving) return
    fenceWrite(instanceId)
    const ctlWrite = new AbortController()
    writeCtl.set(instanceId, ctlWrite)
    const id = writeSeq.get(instanceId) ?? 0
    const startedIn = sessionEpoch()
    setSave(instanceId, { saving: true, notice: null, error: null })
    try {
      const receipt = await api.updateSetting(
        {
          instanceId,
          setting: {
            enabled,
            previewTtlMinutes,
            expectedRevision: current.revision,
          },
        },
        { signal: ctlWrite.signal },
      )
      if (stopped || id !== (writeSeq.get(instanceId) ?? 0) || startedIn !== sessionEpoch()) return
      // 写入期间列表若已被刷新到更新版本，旧回执不得覆盖新状态。
      const latest = settings.value.items.find((item) => item.instanceId === instanceId)
      if (latest === undefined || latest.revision !== current.revision) {
        setSave(instanceId, { saving: false, notice: 'conflict', error: null })
        return
      }
      settings.value = {
        ...settings.value,
        items: settings.value.items.map((item) => (item.instanceId === receipt.instanceId ? receipt : item)),
      }
      setSave(instanceId, { saving: false, notice: null, error: null })
    } catch (error) {
      if (stopped || id !== (writeSeq.get(instanceId) ?? 0)) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        setSave(instanceId, { saving: false, notice: null, error: null })
        return
      }
      if (kind === 'unauthorized') return clearAll(error)
      if (kind === 'forbidden') {
        setSave(instanceId, { saving: false, notice: 'forbidden', error })
        return
      }
      if (kind === 'context_changed' || kind === 'expired') {
        setSave(instanceId, { saving: false, notice: 'conflict', error })
        return
      }
      if (kind === 'unknown_write') {
        setSave(instanceId, { saving: false, notice: 'unknown', error })
        return
      }
      if (kind === 'unavailable') {
        setSave(instanceId, { saving: false, notice: 'unavailable', error })
        return
      }
      if (kind === 'invalid_input') {
        setSave(instanceId, { saving: false, notice: 'invalid', error })
        return
      }
      setSave(instanceId, { saving: false, notice: null, error })
    }
  }

  function reset() {
    fence()
    fenceAllWrites()
    settings.value = idle()
    saves.value = {}
  }

  const stopListening = onSessionUnauthorized(() => {
    if (!stopped) clearAll(new OpsAgentApiError('unauthorized'))
  })

  function stop() {
    if (stopped) return
    stopped = true
    fence()
    fenceAllWrites()
    stopListening()
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoLoad !== false) void load()

  return { settings, saves, load, refresh: load, save, reset, deactivate: reset, stop }
}

export type AgentSettingsController = ReturnType<typeof useAgentSettings>
