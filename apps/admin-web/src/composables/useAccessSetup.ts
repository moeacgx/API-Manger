import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import {
  accessApi,
  AccessApiError,
  isOutcomeUncertain,
  type AccessApi,
  type SetupCommand,
  type SetupReceipt,
  type SetupSnapshot,
} from '@/api/access'

// 安装设置状态：快照、单命令串行提交与“先重新读取”门禁。
// - 命令只发一次：结果为 409 或不确定（网络、超时、5xx、响应不可解析）后进入 recheck，
//   必须由人显式重新读取成功后才能再提交；绝不自动换新版本重试。
// - 页面卸载（会话代际结束、切页）后 stopped：不再发请求，迟到响应不写入状态。
// - 命令里的密码只在本次调用的参数里存在，这里不保存、不记录。

export type SetupPhase = 'idle' | 'loading' | 'ready' | 'error'
export type SetupRecheck = 'stale_version' | 'uncertain' | null
export type SetupOutcome =
  | { ok: true; receipt: SetupReceipt }
  | { ok: false; error: unknown; uncertain: boolean }

export interface UseAccessSetupOptions {
  api?: AccessApi
  /** 默认创建后立即读取快照。 */
  autoLoad?: boolean
}

function refused(): SetupOutcome {
  return { ok: false, error: new AccessApiError('cancelled'), uncertain: false }
}

export function useAccessSetup(options: UseAccessSetupOptions = {}) {
  const api = options.api ?? accessApi

  const phase = shallowRef<SetupPhase>('idle')
  const snapshot = shallowRef<SetupSnapshot | null>(null)
  const error = shallowRef<unknown>(null)
  const busy = shallowRef(false)
  const recheck = shallowRef<SetupRecheck>(null)
  /** 最近一次失败的命令错误；重新读取成功或下一次成功提交后清除。 */
  const failure = shallowRef<unknown>(null)

  let controller: AbortController | null = null
  let sequence = 0
  let stopped = false

  async function load(): Promise<void> {
    if (stopped) return
    controller?.abort()
    const current = new AbortController()
    controller = current
    const id = ++sequence
    phase.value = 'loading'
    error.value = null
    try {
      const next = await api.fetchSetup({ signal: current.signal })
      if (stopped || id !== sequence) return
      snapshot.value = next
      phase.value = 'ready'
      recheck.value = null
      failure.value = null
    } catch (e) {
      if (stopped || id !== sequence) return
      if (e instanceof AccessApiError && e.kind === 'cancelled') return
      // 403：权限已经没有了，不继续展示旧快照；其余失败保留旧快照供核对。
      if (e instanceof AccessApiError && e.kind === 'forbidden') snapshot.value = null
      phase.value = 'error'
      error.value = e
    }
  }

  async function run(command: SetupCommand): Promise<SetupOutcome> {
    // 重复激活、待重新读取、尚无快照时都不发请求。
    if (stopped || busy.value || recheck.value !== null || snapshot.value === null) return refused()
    busy.value = true
    failure.value = null
    try {
      const receipt = await api.runSetupCommand(command)
      if (stopped) return refused()
      // 成功后以服务端快照为准；读取失败不改变命令已成功的事实。
      await load()
      return { ok: true, receipt }
    } catch (e) {
      if (stopped) return refused()
      if (e instanceof AccessApiError && e.kind === 'cancelled') {
        return { ok: false, error: e, uncertain: false }
      }
      const uncertain = isOutcomeUncertain(e)
      failure.value = e
      if (e instanceof AccessApiError && (e.kind === 'stale_version' || e.kind === 'conflict')) {
        recheck.value = 'stale_version'
      } else if (uncertain) {
        recheck.value = 'uncertain'
      }
      return { ok: false, error: e, uncertain }
    } finally {
      if (!stopped) busy.value = false
    }
  }

  function stop() {
    stopped = true
    sequence++
    controller?.abort()
    controller = null
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoLoad !== false) void load()

  return { phase, snapshot, error, busy, recheck, failure, load, run, stop }
}

export type AccessSetupController = ReturnType<typeof useAccessSetup>
