import { computed, getCurrentScope, onScopeDispose, ref, shallowRef } from 'vue'
import {
  SiteConnectionApiError,
  parseTestReceipt,
  siteConnectionApi,
  type ConnectionMethod,
  type SiteConnection,
  type SiteConnectionApi,
  type SiteConnectionDraft,
} from '@/api/site-api-connection'
import {
  accountFieldFor,
  connectionDraftProblem,
  describeConnectionError,
  findConnectionMethod,
  isUnknownConnectionResult,
  methodLabel,
  type ConnectionNotice,
} from '@/lib/site-api-connection'

// 「API 连接」页签的状态机（#172）。
//
// 约定：
// - 只在页签打开时读取；草稿、凭据与测试证明都只放在内存里。
// - 改任一字段就废止测试；改地址或方式还要清掉旧凭据。
// - 保存成功严格依赖客户端已校验的回执；冲突、撤权与未知结果分别处理，
//   未知结果只用重新 GET 核对，绝不自动重发写入。
// - 关闭页签、换站点或会话结束时清空全部内存状态；迟到的读取/测试/保存
//   结果按序号丢弃。
// - 没有任何演示预填，也不会自动切换接入方式。

export type SiteConnectionPhase = 'idle' | 'loading' | 'ready' | 'error'

/** 一次测试留下的证明；保存时必须与当前草稿逐项一致。 */
export interface ConnectionProofSnapshot {
  proof: string
  expires_at: string
  expected_version: number
  api_base_url: string
  method: ConnectionMethod
  account: string | null
  secret: string
}

export interface UseSiteApiConnectionOptions {
  api?: SiteConnectionApi
  accountId?: string | null
}

export interface SiteConnectionSaveResult {
  ok: boolean
  value?: SiteConnection
  error?: unknown
}

export function useSiteApiConnection(options: UseSiteApiConnectionOptions = {}) {
  const api = options.api ?? siteConnectionApi
  const accountId = options.accountId ?? null

  const siteId = shallowRef<string | null>(null)
  const record = shallowRef<SiteConnection | null>(null)
  const phase = shallowRef<SiteConnectionPhase>('idle')
  const loadError = shallowRef<unknown>(null)
  const reloading = ref(false)

  const draftAddress = ref('')
  const draftMethod = shallowRef<ConnectionMethod | null>(null)
  const draftAccount = ref('')
  const draftSecret = ref('')

  const proof = shallowRef<ConnectionProofSnapshot | null>(null)
  const testing = ref(false)
  const testError = shallowRef<unknown>(null)
  const saving = ref(false)
  const saveError = shallowRef<unknown>(null)

  const conflict = ref(false)
  const denied = ref(false)
  const unknownResult = ref(false)
  const notice = shallowRef<ConnectionNotice | null>(null)

  let stopped = false
  let sequence = 0
  let controller: AbortController | null = null

  /** 每次读取/测试/保存都换序号：旧操作的迟到结果在落地前被丢弃。 */
  function begin(): { id: number; signal: AbortSignal } {
    controller?.abort()
    const current = new AbortController()
    controller = current
    return { id: ++sequence, signal: current.signal }
  }

  function isCancelled(error: unknown): boolean {
    return error instanceof SiteConnectionApiError && error.kind === 'cancelled'
  }

  function stillCurrent(capturedSite: string, id: number): boolean {
    return !stopped && id === sequence && siteId.value === capturedSite
  }

  const methods = computed(() => record.value?.methods ?? [])

  const accountField = computed(() => accountFieldFor(methods.value, draftMethod.value))

  const methodUnavailable = computed(() => {
    const saved = record.value?.connection
    return saved !== null && saved !== undefined && findConnectionMethod(methods.value, saved.method) === null
  })

  const controlsDisabled = computed(
    () => record.value?.availability !== 'available' || testing.value || saving.value || reloading.value,
  )

  const busy = computed(() => testing.value || saving.value || reloading.value)

  const addressProblem = computed(() => {
    const problem = connectionDraftProblem(
      {
        api_base_url: draftAddress.value,
        method: draftMethod.value,
        account: draftAccount.value,
        secret: draftSecret.value,
      },
      methods.value,
    )
    // 地址单独显示在输入框下方；这里只返回地址相关的问题。
    if (problem !== null && /地址/.test(problem)) return problem
    return null
  })

  const draftProblem = computed(() =>
    connectionDraftProblem(
      {
        api_base_url: draftAddress.value,
        method: draftMethod.value,
        account: draftAccount.value,
        secret: draftSecret.value,
      },
      methods.value,
    ),
  )

  function proofExpired(tested: ConnectionProofSnapshot): boolean {
    const expires = Date.parse(tested.expires_at)
    return !Number.isFinite(expires) || expires <= Date.now()
  }

  function proofMatchesDraft(tested: ConnectionProofSnapshot): boolean {
    const base = record.value
    if (!base) return false
    if (tested.expected_version !== base.version) return false
    if (draftMethod.value === null) return false
    return (
      tested.api_base_url === draftAddress.value.trim() &&
      tested.method === draftMethod.value &&
      tested.account === effectiveAccount() &&
      tested.secret === draftSecret.value
    )
  }

  const saveBlocker = computed<string | null>(() => {
    if (saving.value) return '正在保存…'
    const base = record.value
    if (phase.value !== 'ready' || !base) return '还没有读到当前连接，无法保存。'
    if (base.availability !== 'available') return '此站点尚未开放 API 连接配置。'
    if (conflict.value) return '连接已被更新：请先重新读取当前连接，再重新测试。'
    if (denied.value) {
      return '当前会话没有保存这个连接的权限：请重新读取；仍被拒绝时联系管理员调整授权。'
    }
    if (unknownResult.value) {
      return '上次保存结果未知：请先重新读取核对；读取本身不代表上次保存成功。'
    }
    if (draftProblem.value !== null) return draftProblem.value
    const tested = proof.value
    if (!tested) return '请先测试连接；测试通过后才能保存。'
    if (!proofMatchesDraft(tested)) return '草稿与测试时不一致，请重新测试连接。'
    if (proofExpired(tested)) return '测试已过期，请重新测试连接。'
    return null
  })

  const canSave = computed(() => saveBlocker.value === null)

  const canTest = computed(() => {
    const base = record.value
    if (phase.value !== 'ready' || !base) return false
    if (base.availability !== 'available') return false
    if (conflict.value || denied.value || unknownResult.value) return false
    if (busy.value) return false
    return draftProblem.value === null
  })

  const testBlocker = computed<string | null>(() => {
    if (testing.value) return '正在测试连接…'
    const base = record.value
    if (phase.value !== 'ready' || !base) return '还没有读到当前连接，无法测试。'
    if (base.availability !== 'available') return '此站点尚未开放 API 连接配置。'
    if (conflict.value) return '连接已被更新：请先重新读取当前连接。'
    if (denied.value) return '当前会话没有测试权限：请重新读取后再试。'
    if (unknownResult.value) return '上次保存结果未知：请先重新读取核对。'
    return draftProblem.value
  })

  function clearOutcome(): void {
    conflict.value = false
    denied.value = false
    unknownResult.value = false
    notice.value = null
    testError.value = null
    saveError.value = null
    reloading.value = false
  }

  function clearCredentialAndProof(): void {
    draftSecret.value = ''
    proof.value = null
  }

  function effectiveAccount(): string | null {
    return accountField.value === null ? null : draftAccount.value
  }

  function applyDraftFromRecord(data: SiteConnection): void {
    const saved = data.connection
    draftAddress.value = saved?.api_base_url ?? ''
    draftAccount.value = ''
    draftSecret.value = ''
    proof.value = null
    if (saved === null) {
      // 没有已保存连接时，默认选服务端登记的第一种方式；这不是演示预填。
      draftMethod.value = data.methods[0]?.kind ?? null
      return
    }
    // 已保存的方式若已不在允许集里，留空让管理员显式重选，绝不悄悄换方式。
    draftMethod.value = findConnectionMethod(data.methods, saved.method) ? saved.method : null
  }

  async function open(id: string): Promise<void> {
    if (stopped) return
    siteId.value = id
    record.value = null
    phase.value = 'loading'
    loadError.value = null
    draftAddress.value = ''
    draftMethod.value = null
    draftAccount.value = ''
    draftSecret.value = ''
    proof.value = null
    testing.value = false
    saving.value = false
    clearOutcome()

    const { id: seq, signal } = begin()
    try {
      const data = await api.fetchConnection(id, { signal, accountId })
      if (!stillCurrent(id, seq)) return
      record.value = data
      phase.value = 'ready'
      loadError.value = null
      applyDraftFromRecord(data)
    } catch (error) {
      if (!stillCurrent(id, seq) || isCancelled(error)) return
      phase.value = 'error'
      loadError.value = error
    }
  }

  async function reload(): Promise<void> {
    const captured = siteId.value
    if (!captured || reloading.value || testing.value || saving.value) return
    const { id: seq, signal } = begin()
    reloading.value = true
    try {
      const data = await api.fetchConnection(captured, { signal, accountId })
      if (!stillCurrent(captured, seq)) return
      record.value = data
      phase.value = 'ready'
      loadError.value = null
      conflict.value = false
      denied.value = false
      unknownResult.value = false
      proof.value = null
      notice.value = {
        variant: 'default',
        title: '已重新读取当前连接',
        detail: '草稿没有改动；确认后重新测试，测试通过才能保存。',
      }
    } catch (error) {
      if (!stillCurrent(captured, seq) || isCancelled(error)) return
      notice.value = {
        ...describeConnectionError(error),
        title: '重新读取失败',
      }
    } finally {
      if (seq === sequence) reloading.value = false
    }
  }

  /** 保存结果未知时只做一次 GET 核对；不重发写入。 */
  async function verifyAfterUnknown(): Promise<void> {
    const captured = siteId.value
    if (!captured) return
    const { id: seq, signal } = begin()
    reloading.value = true
    try {
      const data = await api.fetchConnection(captured, { signal, accountId })
      if (!stillCurrent(captured, seq)) return
      record.value = data
      phase.value = 'ready'
      unknownResult.value = false
      notice.value = {
        variant: 'warning',
        title: '保存结果未知：已重新读取核对',
        detail: '重新读取只显示服务端当前的值，不能证明上次保存成功；请核对后重新测试再决定。',
      }
    } catch (error) {
      if (!stillCurrent(captured, seq) || isCancelled(error)) return
      notice.value = {
        ...describeConnectionError(error),
        title: '保存结果未知，重新读取也没能完成',
      }
    } finally {
      if (seq === sequence) reloading.value = false
    }
  }

  async function test(): Promise<void> {
    const captured = siteId.value
    const base = record.value
    const method = draftMethod.value
    if (!canTest.value || !captured || !base || method === null) return

    const draft: SiteConnectionDraft = {
      account_id: accountId,
      expected_version: base.version,
      api_base_url: draftAddress.value.trim(),
      method,
      account: effectiveAccount(),
      secret: draftSecret.value,
    }

    const { id: seq, signal } = begin()
    testing.value = true
    testError.value = null
    notice.value = null
    proof.value = null
    try {
      const rawReceipt = await api.testConnection(captured, draft, { signal, accountId })
      if (!stillCurrent(captured, seq)) return
      const receipt = parseTestReceipt(rawReceipt, { siteId: captured, draft })
      // 等待期间草稿被改过：这次结果不再对应现在的输入，直接作废。
      const stillSame =
        draft.api_base_url === draftAddress.value.trim() &&
        draft.method === draftMethod.value &&
        draft.account === effectiveAccount() &&
        draft.secret === draftSecret.value &&
        base.version === record.value?.version
      if (!stillSame) {
        notice.value = {
          variant: 'warning',
          title: '草稿已改动',
          detail: '测试结果对应的是改动前的内容，已作废；请重新测试。',
        }
        return
      }
      // 采用服务端规范化后的地址，保存时才能与测试逐字对上。
      draftAddress.value = receipt.api_base_url
      proof.value = {
        proof: receipt.proof,
        expires_at: receipt.expires_at,
        expected_version: draft.expected_version,
        api_base_url: receipt.api_base_url,
        method: receipt.method,
        account: draft.account,
        secret: draft.secret,
      }
      notice.value = {
        variant: 'default',
        title: '测试通过',
        detail:
          receipt.method === 'key'
            ? 'API Key 只验证了模型列表读取能力，仅用于模型调用。现在可以保存连接。'
            : '现在可以保存连接。',
      }
    } catch (error) {
      if (!stillCurrent(captured, seq) || isCancelled(error)) return
      testError.value = error
      notice.value = describeConnectionError(error)
      proof.value = null
      if (
        error instanceof SiteConnectionApiError &&
        (error.kind === 'forbidden' || error.kind === 'unauthorized')
      ) {
        denied.value = error.kind === 'forbidden'
        clearCredentialAndProof()
      }
      if (error instanceof SiteConnectionApiError && error.kind === 'version_conflict') {
        conflict.value = true
      }
    } finally {
      if (seq === sequence) testing.value = false
    }
  }

  async function save(): Promise<SiteConnectionSaveResult> {
    const captured = siteId.value
    const tested = proof.value
    if (!canSave.value || !captured || !tested) return { ok: false }
    // 计算属性不会因为时间流逝自己失效：保存前再核对一次草稿与有效期。
    if (!proofMatchesDraft(tested)) {
      proof.value = null
      notice.value = {
        variant: 'warning',
        title: '草稿与测试时不一致',
        detail: '请重新测试连接后再保存。',
      }
      return { ok: false }
    }
    if (proofExpired(tested)) {
      proof.value = null
      notice.value = {
        variant: 'warning',
        title: '测试已过期',
        detail: '测试证明只在一段时间内有效，请重新测试连接后再保存。',
      }
      return { ok: false }
    }

    const { id: seq, signal } = begin()
    saving.value = true
    saveError.value = null
    notice.value = null
    let recheck = false
    let failure: unknown = null
    try {
      const data = await api.saveConnection(
        captured,
        {
          account_id: accountId,
          expected_version: tested.expected_version,
          api_base_url: tested.api_base_url,
          method: tested.method,
          account: tested.account,
          secret: tested.secret,
          proof: tested.proof,
        },
        { signal, accountId },
      )
      if (!stillCurrent(captured, seq)) return { ok: false }
      record.value = data
      phase.value = 'ready'
      // 保存成功：清掉凭据与证明，草稿回到服务端记录的地址和方式。
      proof.value = null
      draftSecret.value = ''
      draftAccount.value = ''
      draftAddress.value = data.connection?.api_base_url ?? tested.api_base_url
      draftMethod.value = data.connection?.method ?? tested.method
      conflict.value = false
      denied.value = false
      unknownResult.value = false
      notice.value = {
        variant: 'default',
        title: '连接已保存',
        detail:
          '只更新了这个站点自己的 API 连接配置；现有作业不会因此自动改用新连接。',
      }
      return { ok: true, value: data }
    } catch (error) {
      if (!stillCurrent(captured, seq)) return { ok: false }
      if (isCancelled(error)) return { ok: false }
      saveError.value = error
      failure = error
      proof.value = null
      if (error instanceof SiteConnectionApiError) {
        if (error.kind === 'forbidden' || error.kind === 'unauthorized') {
          denied.value = error.kind === 'forbidden'
          clearCredentialAndProof()
        }
        if (error.kind === 'version_conflict') conflict.value = true
        if (isUnknownConnectionResult(error)) {
          unknownResult.value = true
          recheck = true
        }
      } else {
        unknownResult.value = true
        recheck = true
      }
      notice.value = describeConnectionError(error)
    } finally {
      if (seq === sequence) saving.value = false
    }
    // 未知结果只在写入结束后重新 GET 核对；失败也保留 unknownResult 阻止再保存。
    if (recheck) await verifyAfterUnknown()
    return { ok: false, error: failure }
  }

  function invalidateProof(): void {
    proof.value = null
    notice.value = null
    testError.value = null
    saveError.value = null
  }

  function setAddress(value: string): void {
    if (value === draftAddress.value) return
    draftAddress.value = value
    // 改地址清旧凭据：旧密码不能跟着新地址继续用。
    draftSecret.value = ''
    invalidateProof()
  }

  function setMethod(value: ConnectionMethod): void {
    if (value === draftMethod.value) return
    draftMethod.value = value
    draftSecret.value = ''
    if (accountFieldFor(methods.value, value) === null) draftAccount.value = ''
    invalidateProof()
  }

  function setAccount(value: string): void {
    if (value === draftAccount.value) return
    draftAccount.value = value
    invalidateProof()
  }

  function setSecret(value: string): void {
    if (value === draftSecret.value) return
    draftSecret.value = value
    invalidateProof()
  }

  function reset(): void {
    sequence++
    controller?.abort()
    controller = null
    siteId.value = null
    record.value = null
    phase.value = 'idle'
    loadError.value = null
    reloading.value = false
    draftAddress.value = ''
    draftMethod.value = null
    draftAccount.value = ''
    draftSecret.value = ''
    proof.value = null
    testing.value = false
    testError.value = null
    saving.value = false
    saveError.value = null
    conflict.value = false
    denied.value = false
    unknownResult.value = false
    notice.value = null
  }

  function stop(): void {
    stopped = true
    reset()
  }

  if (getCurrentScope()) onScopeDispose(stop)

  return {
    siteId,
    record,
    phase,
    loadError,
    reloading,
    draftAddress,
    draftMethod,
    draftAccount,
    draftSecret,
    proof,
    testing,
    testError,
    saving,
    saveError,
    conflict,
    denied,
    unknownResult,
    notice,
    methods,
    accountField,
    methodUnavailable,
    controlsDisabled,
    busy,
    addressProblem,
    draftProblem,
    canTest,
    testBlocker,
    saveBlocker,
    canSave,
    effectiveAccount,
    methodLabel,
    open,
    reload,
    test,
    save,
    setAddress,
    setMethod,
    setAccount,
    setSecret,
    reset,
    stop,
  }
}

export type SiteApiConnectionController = ReturnType<typeof useSiteApiConnection>
