import { computed, getCurrentScope, onScopeDispose, ref, shallowRef } from 'vue'
import { CatalogApiError, type CatalogMetadata, type MetadataKind } from '@/api/catalog'
import { manualCreateApi, type ManualCreateApi } from '@/api/catalog-manual'
import { isUnknownSaveResult } from '@/lib/catalog-error'
import {
  buildManualCreateBody,
  isUsableParentVersion,
  parseManualCreateReceipt,
  stableKeyMessage,
  validateStableKey,
  type ManualCreateBody,
  type ManualCreated,
  type ManualKind,
} from '@/lib/catalog-manual-create'
import { displayNameMessage, normalizeDisplayName } from '@/lib/catalog-metadata'

// 手动新增的状态机：打开时显式读取父级版本，草稿与提交快照分开，失败保留草稿。
// - 版本只来自打开或显式重读时的 metadata GET；不猜版本、不预取、不自动重发。
// - 409 / 403 / 404 / 结果未知都会阻止再提交，直到管理员显式重读；
//   重读只能刷新父级版本，不能证明上一次 POST 是否成功。
// - 提交中拒绝重复提交；已确认创建后也不再允许同一草稿再次提交。
// - 读取与提交都带序号：换父级、关闭或卸载后，迟到的结果一律丢弃。

export interface ManualTarget {
  kind: ManualKind
  /** group 的父级是当前站点，line 的父级是当前分组。 */
  parentId: string
  parentName: string
}

export type ManualPhase = 'idle' | 'loading' | 'ready' | 'error'
export type ManualBlock = 'conflict' | 'unknown' | 'denied' | 'missing'
export type ManualActionResult =
  | { ok: true; value: ManualCreated }
  | { ok: false; error: unknown }

export interface UseCatalogManualCreateOptions {
  api?: ManualCreateApi
}

export function parentKindOf(kind: ManualKind): MetadataKind {
  return kind === 'group' ? 'site' : 'group'
}

export function useCatalogManualCreate(options: UseCatalogManualCreateOptions = {}) {
  const api = options.api ?? manualCreateApi

  const target = shallowRef<ManualTarget | null>(null)
  const parent = shallowRef<CatalogMetadata | null>(null)
  const phase = shallowRef<ManualPhase>('idle')
  const loadError = shallowRef<unknown>(null)
  const reloadError = shallowRef<unknown>(null)
  const reloading = ref(false)
  const draftKey = ref('')
  const draftName = ref('')
  const saving = ref(false)
  const saveError = shallowRef<unknown>(null)
  const submitted = shallowRef<Readonly<ManualCreateBody> | null>(null)
  const created = shallowRef<ManualCreated | null>(null)
  const block = ref<ManualBlock | null>(null)
  const notice = ref<string | null>(null)

  let stopped = false
  let sequence = 0
  let controller: AbortController | null = null

  function begin(): { id: number; signal: AbortSignal } {
    controller?.abort()
    const current = new AbortController()
    controller = current
    reloading.value = false
    saving.value = false
    return { id: ++sequence, signal: current.signal }
  }

  function stillCurrent(captured: ManualTarget | null): boolean {
    const now = target.value
    return (
      captured !== null &&
      now !== null &&
      now.kind === captured.kind &&
      now.parentId === captured.parentId
    )
  }

  const keyResult = computed(() => validateStableKey(draftKey.value))
  const nameResult = computed(() => normalizeDisplayName(draftName.value))

  const submitBlocker = computed<string | null>(() => {
    if (saving.value) return '正在提交…'
    if (created.value) return '已创建；如需继续新增，请关闭后重新打开。'
    if (phase.value !== 'ready' || !parent.value) return '还没有读到当前父级版本，无法提交。'
    if (block.value === 'conflict') return '版本或重复冲突：草稿没有提交。请先读取当前版本并人工核对。'
    if (block.value === 'unknown') return '上次提交结果未知：请先重新读取并到目录里核对，再决定是否提交。'
    if (block.value === 'denied') return '当前会话没有新增权限：请先重新读取；仍被拒绝时联系管理员。'
    if (block.value === 'missing') return '所选父级已不存在：请重新读取，或关闭后重新选择。'
    if (!keyResult.value.ok) return stableKeyMessage(keyResult.value.reason)
    if (!nameResult.value.ok) return displayNameMessage(nameResult.value.reason)
    return null
  })
  const canSubmit = computed(() => submitBlocker.value === null)

  async function loadParent(mode: 'initial' | 'reload'): Promise<void> {
    const captured = target.value
    if (stopped || !captured) return
    if (mode === 'reload' && (reloading.value || saving.value)) return
    const { id, signal } = begin()
    const hadBlock = block.value
    if (mode === 'reload') {
      reloading.value = true
      reloadError.value = null
    } else {
      phase.value = 'loading'
      loadError.value = null
    }
    try {
      const kind = parentKindOf(captured.kind)
      const data = await api.fetchParent(kind, captured.parentId, { signal })
      if (stopped || id !== sequence || !stillCurrent(captured)) return
      if (data?.id !== captured.parentId || data.kind !== kind || !isUsableParentVersion(data.version)) {
        throw new CatalogApiError('invalid_response', 200, '父级资料与当前选择不一致，或版本不可用。')
      }
      parent.value = data
      phase.value = 'ready'
      loadError.value = null
      if (mode === 'reload') {
        block.value = null
        saveError.value = null
        submitted.value = null
        notice.value =
          hadBlock === 'unknown'
            ? '已读取当前父级版本；这不能证明上一次提交是否成功。请先到目录核对是否已有同键对象，再决定是否重新提交。'
            : '已读取当前父级版本；草稿没有改动，确认后再决定是否提交。'
      }
    } catch (error) {
      if (stopped || id !== sequence || !stillCurrent(captured)) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      if (mode === 'reload') reloadError.value = error
      else {
        phase.value = 'error'
        loadError.value = error
      }
    } finally {
      if (id === sequence) reloading.value = false
    }
  }

  function clearOutcome(): void {
    block.value = null
    saveError.value = null
    submitted.value = null
    created.value = null
    notice.value = null
    reloadError.value = null
  }

  async function open(next: ManualTarget): Promise<void> {
    if (stopped) return
    target.value = { kind: next.kind, parentId: next.parentId, parentName: next.parentName }
    parent.value = null
    phase.value = 'loading'
    loadError.value = null
    draftKey.value = ''
    draftName.value = ''
    clearOutcome()
    await loadParent('initial')
  }

  async function reload(): Promise<void> {
    await loadParent('reload')
  }

  async function submit(): Promise<ManualActionResult> {
    if (stopped || saving.value) return { ok: false, error: null }
    const captured = target.value
    const base = parent.value
    if (!captured || !base || !canSubmit.value) return { ok: false, error: null }

    const built = buildManualCreateBody({
      expected_parent_version: base.version,
      stable_key: draftKey.value,
      display_name: draftName.value,
    })
    if (!built.ok) {
      const error = new CatalogApiError('invalid', undefined, built.message)
      saveError.value = error
      return { ok: false, error }
    }
    const body = Object.freeze({ ...built.body })
    submitted.value = body
    saveError.value = null
    notice.value = null

    const { id, signal } = begin()
    saving.value = true
    try {
      const data = await api.createManual(captured.kind, captured.parentId, body, { signal })
      if (stopped || id !== sequence || !stillCurrent(captured)) return { ok: false, error: null }
      // 注入的客户端也要过一遍白名单：身份、精确父级、版本、键与名称都对上才算已创建。
      const checked = parseManualCreateReceipt(data, {
        kind: captured.kind,
        parentId: captured.parentId,
        submitted: body,
      })
      if (!checked.ok) throw new CatalogApiError('invalid_response', 201, checked.message)
      created.value = checked.value
      block.value = null
      saveError.value = null
      notice.value =
        '已创建，状态为「人工录入 · 未上架」。授权、报价、试测、分类与来源仍各自处理，这里没有触发它们。'
      return { ok: true, value: checked.value }
    } catch (error) {
      if (stopped || id !== sequence || !stillCurrent(captured)) return { ok: false, error: null }
      if (error instanceof CatalogApiError && error.kind === 'cancelled') {
        return { ok: false, error: null }
      }
      saveError.value = error
      if (error instanceof CatalogApiError && error.kind === 'conflict') block.value = 'conflict'
      else if (error instanceof CatalogApiError && error.kind === 'forbidden') block.value = 'denied'
      else if (error instanceof CatalogApiError && error.kind === 'not_found') block.value = 'missing'
      else if (isUnknownSaveResult(error)) block.value = 'unknown'
      return { ok: false, error }
    } finally {
      if (id === sequence) saving.value = false
    }
  }

  function reset(): void {
    sequence++
    controller?.abort()
    controller = null
    target.value = null
    parent.value = null
    phase.value = 'idle'
    loadError.value = null
    reloading.value = false
    draftKey.value = ''
    draftName.value = ''
    saving.value = false
    clearOutcome()
  }

  function stop(): void {
    stopped = true
    reset()
  }

  if (getCurrentScope()) onScopeDispose(stop)

  return {
    target,
    parent,
    phase,
    loadError,
    reloadError,
    reloading,
    draftKey,
    draftName,
    saving,
    saveError,
    submitted,
    created,
    block,
    notice,
    keyResult,
    nameResult,
    submitBlocker,
    canSubmit,
    open,
    reload,
    submit,
    reset,
    stop,
  }
}

export type CatalogManualCreateController = ReturnType<typeof useCatalogManualCreate>
