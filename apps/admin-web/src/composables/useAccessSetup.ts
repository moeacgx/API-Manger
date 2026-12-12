import { computed, getCurrentScope, onScopeDispose, shallowRef } from 'vue'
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
// - 只有成功读取达到 ready 才允许提交：加载中或读取失败时旧快照只读供核对，不是最新数据。
//   读取失败仍可能基于旧数据重复创建同名实例，因此页面与组合式守卫都必须看 phase。
// - 命令只发一次：结果为 409 或不确定（网络、超时、5xx、响应不可解析）后进入 recheck，
//   必须由人显式重新读取成功后才能再提交；绝不自动换新版本重试。
// - 写入成功后立即保留已投影的安全回执（操作号与对象标识），随后刷新失败也继续显示，
//   并标明列表未更新；恢复只有重新读取，不重发。不确定的传输结果不产生回执。
// - 页面卸载（会话代际结束、切页）、失去读取许可时丢弃回执：它只描述这一次已确认的写入。
// - 命令里的密码只在本次调用的参数里存在，这里不保存、不记录；回执不含输入或服务端原文。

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
  /**
   * 最近一次已确认成功的写入回执（只含白名单字段：操作号、对象类型与标识、版本、目标）。
   * 快照刷新失败时继续显示；重新读取成功、切页、失去读取许可或会话结束时清空。
   */
  const receipt = shallowRef<SetupReceipt | null>(null)

  /** 旧快照只读供核对：非 ready 但仍有快照时，列表不是最新。 */
  const stale = computed(() => phase.value !== 'ready' && snapshot.value !== null)

  let controller: AbortController | null = null
  let sequence = 0
  let stopped = false

  function clearReceipt() {
    receipt.value = null
  }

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
      // 列表已经是服务端最新：之前那条写入回执不再需要。
      receipt.value = null
    } catch (e) {
      if (stopped || id !== sequence) return
      if (e instanceof AccessApiError && e.kind === 'cancelled') return
      // 403：权限已经没有了，不继续展示旧快照或旧回执；其余失败保留旧快照供核对。
      if (e instanceof AccessApiError && e.kind === 'forbidden') {
        snapshot.value = null
        receipt.value = null
      }
      phase.value = 'error'
      error.value = e
    }
  }

  async function run(command: SetupCommand): Promise<SetupOutcome> {
    // 重复激活、待重新读取、没有快照、加载中或读取失败时都不发请求：
    // 旧快照只读，不能据它创建或修改对象。
    if (stopped || busy.value || recheck.value !== null || phase.value !== 'ready' || snapshot.value === null) {
      return refused()
    }
    busy.value = true
    failure.value = null
    try {
      const confirmed = await api.runSetupCommand(command)
      if (stopped) return refused()
      // 先保留已确认的写入回执，再刷新列表：刷新失败时它仍然可见。
      receipt.value = {
        operation_id: confirmed.operation_id,
        object_kind: confirmed.object_kind,
        object_id: confirmed.object_id,
        version: confirmed.version,
        stable_key: confirmed.stable_key,
        target_id: confirmed.target_id,
      }
      // 成功后以服务端快照为准；读取失败不改变命令已成功的事实，也不会重发命令。
      await load()
      return { ok: true, receipt: confirmed }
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
    receipt.value = null
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoLoad !== false) void load()

  return { phase, snapshot, stale, error, busy, recheck, failure, receipt, load, run, clearReceipt, stop }
}

export type AccessSetupController = ReturnType<typeof useAccessSetup>
