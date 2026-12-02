import { computed, getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import {
  accessApi,
  AccessApiError,
  isOutcomeUncertain,
  purposeNeedsTarget,
  type AccessApi,
  type CredentialCommand,
  type CredentialMeta,
  type CredentialQuery,
} from '@/api/access'

// 单个凭据槽位（实例 + 用途 + 可选目标）的元数据与只写操作。
// - 只显示存在、待配置、已撤销与验证器是否启用；不存在取回候选的途径。
// - 候选只作为 create/rotate 的参数进入请求体，这里不保存、不留重试副本。
// - 任何失败之后进入 recheck：必须显式重新读取成功才能再写，绝不自动重发。
// - 切换选择或关闭时旧槽位的迟到响应一律丢弃，不覆盖当前选择。

export type SlotPhase = 'idle' | 'loading' | 'ready' | 'error'
export type SlotRecheck = 'stale_version' | 'uncertain' | 'failed' | null
export type SlotOutcome = { ok: true } | { ok: false; error: unknown }

function refused(): SlotOutcome {
  return { ok: false, error: new AccessApiError('cancelled') }
}

export function useCredentialSlot(options: { api?: AccessApi } = {}) {
  const api = options.api ?? accessApi

  const query = shallowRef<CredentialQuery | null>(null)
  const phase = shallowRef<SlotPhase>('idle')
  const meta = shallowRef<CredentialMeta | null>(null)
  const error = shallowRef<unknown>(null)
  const busy = shallowRef(false)
  const recheck = shallowRef<SlotRecheck>(null)
  const failure = shallowRef<unknown>(null)

  let controller: AbortController | null = null
  let sequence = 0
  // 每次切换选择递增：在途写请求的结果只在选择未变时才生效。
  let selection = 0
  let stopped = false

  async function read(): Promise<void> {
    const target = query.value
    if (stopped || !target) return
    controller?.abort()
    const current = new AbortController()
    controller = current
    const id = ++sequence
    phase.value = 'loading'
    error.value = null
    try {
      const next = await api.fetchCredential(target, { signal: current.signal })
      if (stopped || id !== sequence) return
      meta.value = next
      phase.value = 'ready'
      recheck.value = null
      failure.value = null
    } catch (e) {
      if (stopped || id !== sequence) return
      if (e instanceof AccessApiError && e.kind === 'cancelled') return
      // 读不到当前状态时不能盲写：清掉旧元数据。
      meta.value = null
      phase.value = 'error'
      error.value = e
    }
  }

  /** 选择一个槽位；上游用途必须带目标，downstream_admin 不带。 */
  function open(next: CredentialQuery) {
    selection++
    sequence++
    controller?.abort()
    meta.value = null
    error.value = null
    failure.value = null
    recheck.value = null
    busy.value = false
    if (purposeNeedsTarget(next.purpose) !== (next.target_id !== null)) {
      query.value = null
      phase.value = 'error'
      error.value = new AccessApiError('invalid_request')
      return Promise.resolve()
    }
    query.value = next
    return read()
  }

  function close() {
    selection++
    sequence++
    controller?.abort()
    query.value = null
    meta.value = null
    error.value = null
    failure.value = null
    recheck.value = null
    busy.value = false
    phase.value = 'idle'
  }

  const ready = computed(
    () => !stopped && !busy.value && recheck.value === null && phase.value === 'ready' && meta.value !== null,
  )
  const writable = computed(() => meta.value?.write_status === 'enabled')
  /** 页面据此启用或禁用按钮；验证器未启用时只剩撤销。 */
  const actions = computed(() => {
    const m = meta.value
    return {
      create: ready.value && writable.value && m?.status === 'empty',
      rotate: ready.value && writable.value && m?.reference != null && m.status !== 'empty',
      revoke: ready.value && m?.status === 'present' && m.reference !== null,
    }
  })

  async function send(command: CredentialCommand): Promise<SlotOutcome> {
    const token = selection
    busy.value = true
    failure.value = null
    try {
      await api.writeCredential(command)
      if (stopped || token !== selection) return { ok: true }
      await read()
      return { ok: true }
    } catch (e) {
      if (stopped || token !== selection) return { ok: false, error: e }
      if (e instanceof AccessApiError && e.kind === 'cancelled') return { ok: false, error: e }
      failure.value = e
      if (e instanceof AccessApiError && (e.kind === 'stale_version' || e.kind === 'conflict')) {
        recheck.value = 'stale_version'
      } else {
        recheck.value = isOutcomeUncertain(e) ? 'uncertain' : 'failed'
      }
      return { ok: false, error: e }
    } finally {
      if (token === selection) busy.value = false
    }
  }

  function create(candidate: string): Promise<SlotOutcome> {
    const q = query.value
    if (!actions.value.create || !q) return Promise.resolve(refused())
    return send({
      command: 'create',
      scope: { instance_id: q.instance_id, upstream_target_id: q.target_id },
      purpose: q.purpose,
      expected_version: 0,
      candidate,
    })
  }

  /** 撤销槽位也走 rotate：以当前（墓碑）引用的版本恢复。 */
  function rotate(candidate: string): Promise<SlotOutcome> {
    const ref = meta.value?.reference ?? null
    if (!actions.value.rotate || !ref) return Promise.resolve(refused())
    return send({ command: 'rotate', reference: ref, expected_version: ref.version, candidate })
  }

  function revoke(): Promise<SlotOutcome> {
    const ref = meta.value?.reference ?? null
    if (!actions.value.revoke || !ref) return Promise.resolve(refused())
    return send({ command: 'revoke', reference: ref, expected_version: ref.version })
  }

  function stop() {
    stopped = true
    selection++
    sequence++
    controller?.abort()
    controller = null
  }

  if (getCurrentScope()) onScopeDispose(stop)

  return { query, phase, meta, error, busy, recheck, failure, actions, open, close, reload: read, create, rotate, revoke, stop }
}

export type CredentialSlotController = ReturnType<typeof useCredentialSlot>
