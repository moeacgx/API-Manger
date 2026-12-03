import { computed, getCurrentScope, onScopeDispose, ref, shallowRef } from 'vue'
import {
  CatalogApiError,
  metadataApi,
  type CatalogMetadata,
  type IconMode,
  type MetadataApi,
  type MetadataIconInput,
  type MetadataKind,
} from '@/api/catalog'
import { isUnknownSaveResult } from '@/lib/catalog-error'
import {
  ICON_MAX_BYTES,
  base64Bytes,
  buildIconPayload,
  displayNameMessage,
  normalizeDisplayName,
  type IconMediaType,
} from '@/lib/catalog-metadata'

// 目录资料的编辑状态机：读取当前资料、保留草稿、显式重读与人工再提交。
//
// 约定：
// - 草稿与提交快照分开：提交快照记录“这一次实际发出去的内容”，草稿可以继续改，
//   任何失败都不会用服务端值悄悄覆盖草稿。
// - 409 只标记冲突并保留草稿；只有管理员显式重读之后才允许再次提交，
//   绝不在失败回调里自动改版本重发。
// - 5xx、网络、超时与不合约回执都是“结果未知”：不宣称保存成功，先重读。
// - 403 保留登录、清掉本对话框的写权；重读后才恢复保存按钮。
// - 读取与文件解析都带序号：切换对象、关闭对话框或又选了别的文件后，
//   迟到的响应与迟到读完的文件一律丢弃。

export interface MetadataTarget {
  kind: MetadataKind
  id: string
  /** 打开对话框时的名称；读取成功后以服务端记录为准。 */
  name: string
}

export type MetadataPhase = 'idle' | 'loading' | 'ready' | 'error'

/** 图标草稿：保留当前、恢复自动，或选一张本机图片。 */
export interface CustomIconDraft {
  mediaType: IconMediaType
  base64: string
  byteLength: number
  fileName: string
  /** 仅用于本地预览的 data URL；从不发给服务端。 */
  previewUrl: string
}

export type IconDraftMode = 'keep' | 'automatic' | 'custom'

/** 本次提交的不可变快照。 */
export interface MetadataSubmission {
  readonly version: number
  readonly display_name: string
  readonly icon_mode: IconMode | null
}

export type MetadataActionResult =
  | { ok: true; value: CatalogMetadata }
  | { ok: false; error: unknown }

export interface UseCatalogMetadataOptions {
  api?: MetadataApi
}

const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47]
const JPEG_SIGNATURE = [0xff, 0xd8, 0xff]

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => {
      if (typeof reader.result === 'string') resolve(reader.result)
      else reject(new Error('not_text'))
    }
    reader.onerror = () => reject(reader.error ?? new Error('read_failed'))
    reader.readAsDataURL(file)
  })
}

/** 只按文件头判断真实类型：改了扩展名的文件不会当作 PNG/JPEG。 */
function iconMagicMatches(base64: string, mediaType: IconMediaType): boolean {
  let head: string
  try {
    head = atob(base64.slice(0, 12))
  } catch {
    return false
  }
  const signature = mediaType === 'image/png' ? PNG_SIGNATURE : JPEG_SIGNATURE
  if (head.length < signature.length) return false
  return signature.every((byte, index) => head.charCodeAt(index) === byte)
}

export function parseIconDataUrl(
  dataUrl: string,
  mediaType: IconMediaType,
): { ok: true; base64: string; byteLength: number } | { ok: false; message: string } {
  const prefix = `data:${mediaType};base64,`
  if (!dataUrl.startsWith(prefix)) {
    return { ok: false, message: '本机文件的内容类型与所选 PNG/JPEG 不一致，请重新选择。' }
  }
  const base64 = dataUrl.slice(prefix.length)
  const byteLength = base64Bytes(base64)
  if (byteLength === null) return { ok: false, message: '这个文件不是标准 base64 图片数据。' }
  if (byteLength > ICON_MAX_BYTES) {
    return {
      ok: false,
      message: `图片解码后 ${byteLength} 字节，超过 ${ICON_MAX_BYTES} 字节上限；没有发送。`,
    }
  }
  if (!iconMagicMatches(base64, mediaType)) {
    return { ok: false, message: '文件内容不是有效的 PNG 或 JPEG 图片。' }
  }
  return { ok: true, base64, byteLength }
}

export function useCatalogMetadata(options: UseCatalogMetadataOptions = {}) {
  const api = options.api ?? metadataApi

  const target = shallowRef<MetadataTarget | null>(null)
  /** 服务端最近一次读到的记录；提交基线只看它。 */
  const record = shallowRef<CatalogMetadata | null>(null)
  const phase = shallowRef<MetadataPhase>('idle')
  const loadError = shallowRef<unknown>(null)
  const reloadError = shallowRef<unknown>(null)
  const reloading = ref(false)
  const reloaded = ref(false)

  const draftName = ref('')
  const draftIconMode = ref<IconDraftMode>('keep')
  const draftIconFile = shallowRef<CustomIconDraft | null>(null)
  const fileError = ref<string | null>(null)
  /** 本机图片读取是否仍在进行；失效的读取不能把它留在界面上。 */
  const fileReading = ref(false)

  const saving = ref(false)
  const saveError = shallowRef<unknown>(null)
  const submitted = shallowRef<MetadataSubmission | null>(null)
  const notice = ref<string | null>(null)

  const conflict = ref(false)
  const resultUnknown = ref(false)
  const denied = ref(false)

  let stopped = false
  let sequence = 0
  let fileSequence = 0
  let controller: AbortController | null = null

  /** 每次读取/提交都换序号：旧操作的迟到结果在落地前被丢弃。 */
  function begin(): { id: number; signal: AbortSignal } {
    controller?.abort()
    const current = new AbortController()
    controller = current
    reloading.value = false
    saving.value = false
    return { id: ++sequence, signal: current.signal }
  }

  function stillCurrent(captured: MetadataTarget | null): boolean {
    const now = target.value
    return (
      captured !== null &&
      now !== null &&
      now.kind === captured.kind &&
      now.id === captured.id
    )
  }

  /**
   * 回执必须仍是这次请求的对象。API 层已按白名单校验过一次，
   * 这里再挡一次注入或行为异常的客户端：错对象的记录不能写进草稿基线。
   */
  function receiptMatches(next: CatalogMetadata, captured: MetadataTarget): boolean {
    return next?.id === captured.id && next?.kind === captured.kind
  }

  /**
   * 放弃当前在途的本机文件读取：切换图标来源、保存开始/成功、换对象或重置时调用。
   * 迟到的读取既不会落地，也不会留下错误或“正在读取”状态。
   */
  function invalidateFileRead(): void {
    fileSequence++
    fileReading.value = false
  }

  function clearOutcome(): void {
    conflict.value = false
    resultUnknown.value = false
    denied.value = false
    saveError.value = null
    submitted.value = null
    notice.value = null
    reloadError.value = null
    reloaded.value = false
  }

  const nameResult = computed(() => normalizeDisplayName(draftName.value))

  const iconPayload = computed<{ value: MetadataIconInput | undefined; error: string | null }>(
    () => {
      if (draftIconMode.value === 'keep') return { value: undefined, error: null }
      if (draftIconMode.value === 'automatic') {
        return { value: { mode: 'automatic' }, error: null }
      }
      const file = draftIconFile.value
      if (!file) return { value: undefined, error: '请选择一张本机 PNG 或 JPEG 图片。' }
      return {
        value: {
          mode: 'custom',
          media_type: file.mediaType,
          content_base64: file.base64,
        },
        error: null,
      }
    },
  )

  /** 保存被阻止的原因；同时用文字写出来，不靠按钮变灰让人猜。 */
  const saveBlocker = computed<string | null>(() => {
    if (saving.value) return '正在保存…'
    if (phase.value !== 'ready' || !record.value) return '还没有读到当前资料，无法保存。'
    if (conflict.value) {
      return '版本冲突：草稿没有保存。请先读取当前版本，再决定是否重新提交。'
    }
    if (resultUnknown.value) {
      return '上次提交结果未知：请先重新读取当前资料；读取本身不代表上次保存成功。'
    }
    if (denied.value) {
      return '当前会话没有保存这份资料的权限：请先重新读取；仍被拒绝时联系管理员调整授权。'
    }
    if (!nameResult.value.ok) return displayNameMessage(nameResult.value.reason)
    if (iconPayload.value.error) return iconPayload.value.error
    return null
  })

  const canSave = computed(() => saveBlocker.value === null)

  function applyRecord(next: CatalogMetadata): void {
    record.value = next
    phase.value = 'ready'
    loadError.value = null
  }

  async function loadRecord(mode: 'initial' | 'reload'): Promise<void> {
    const captured = target.value
    if (stopped || !captured) return
    if (mode === 'reload' && (reloading.value || saving.value)) return

    const { id, signal } = begin()
    if (mode === 'reload') {
      reloading.value = true
      reloadError.value = null
    } else {
      phase.value = 'loading'
      loadError.value = null
    }

    try {
      const data = await api.fetchMetadata(captured.kind, captured.id, { signal })
      if (stopped || id !== sequence || !stillCurrent(captured)) return
      if (!receiptMatches(data, captured)) {
        throw new CatalogApiError('invalid_response', 200, '回执与当前编辑对象不一致。')
      }
      applyRecord(data)
      if (mode === 'initial') {
        // 只有首次读取才用服务端值初始化草稿；重读一律保留管理员正在编辑的内容。
        draftName.value = data.display_name
        draftIconMode.value = 'keep'
        draftIconFile.value = null
        fileError.value = null
      }
      if (mode === 'reload') {
        // 只换基线与服务端记录：草稿保持原样，提交与否由管理员自己决定。
        conflict.value = false
        resultUnknown.value = false
        denied.value = false
        submitted.value = null
        saveError.value = null
        reloaded.value = true
        notice.value = '已读取当前资料；草稿没有改动，确认后再决定是否保存。'
      }
    } catch (error) {
      if (stopped || id !== sequence || !stillCurrent(captured)) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      if (mode === 'reload') {
        reloadError.value = error
      } else {
        phase.value = 'error'
        loadError.value = error
      }
    } finally {
      if (id === sequence) reloading.value = false
    }
  }

  /** 打开/切换到某个对象：重新读取它的资料，草稿从服务端记录开始。 */
  async function open(next: MetadataTarget): Promise<void> {
    if (stopped) return
    target.value = { kind: next.kind, id: next.id, name: next.name }
    record.value = null
    phase.value = 'loading'
    loadError.value = null
    draftName.value = ''
    draftIconMode.value = 'keep'
    draftIconFile.value = null
    fileError.value = null
    invalidateFileRead()
    clearOutcome()
    await loadRecord('initial')
  }

  /** 显式重读：失败时保留冲突/未知状态与草稿，不自动重试。 */
  async function reload(): Promise<void> {
    await loadRecord('reload')
  }

  async function save(): Promise<MetadataActionResult> {
    if (stopped) return { ok: false, error: null }
    const captured = target.value
    const base = record.value
    if (!captured || !base) return { ok: false, error: null }
    if (!canSave.value) return { ok: false, error: null }

    const name = normalizeDisplayName(draftName.value)
    if (!name.ok) {
      const error = new CatalogApiError('invalid', undefined, displayNameMessage(name.reason))
      saveError.value = error
      return { ok: false, error }
    }
    const icon = iconPayload.value
    if (icon.error) {
      const error = new CatalogApiError('invalid', undefined, icon.error)
      saveError.value = error
      return { ok: false, error }
    }
    // 客户端再过一遍白名单；服务端仍是最终裁决者。
    const checkedIcon = buildIconPayload(captured.kind, icon.value)
    if (!checkedIcon.ok) {
      const error = new CatalogApiError('invalid', undefined, checkedIcon.message)
      saveError.value = error
      return { ok: false, error }
    }

    const submission: MetadataSubmission = Object.freeze({
      version: base.version,
      display_name: name.value,
      icon_mode: checkedIcon.payload === null ? null : checkedIcon.payload.mode,
    })
    submitted.value = submission
    saveError.value = null
    notice.value = null

    // 保存一旦开始，之前发出但未完成的文件读取全部作废：本次提交只包含已落地的草稿。
    invalidateFileRead()
    const { id, signal } = begin()
    saving.value = true
    try {
      const data = await api.saveMetadata(
        captured.kind,
        captured.id,
        {
          expected_version: base.version,
          display_name: name.value,
          ...(checkedIcon.payload ? { icon: checkedIcon.payload } : {}),
        },
        { signal },
      )
      if (stopped || id !== sequence || !stillCurrent(captured)) {
        return { ok: false, error: null }
      }
      if (!receiptMatches(data, captured)) {
        throw new CatalogApiError('invalid_response', 200, '保存回执与本次编辑对象不一致。')
      }
      // 回执已处理：清空草稿前再废弃一次旧读取，已放弃的文件不能重新填回自定义图标。
      invalidateFileRead()
      record.value = data
      draftName.value = data.display_name
      draftIconMode.value = 'keep'
      draftIconFile.value = null
      fileError.value = null
      conflict.value = false
      resultUnknown.value = false
      denied.value = false
      reloaded.value = false
      saveError.value = null
      notice.value = '资料已保存。入口、授权、收录、模型键、价格、标签与上架状态都没有变化。'
      return { ok: true, value: data }
    } catch (error) {
      if (stopped || id !== sequence || !stillCurrent(captured)) {
        return { ok: false, error: null }
      }
      if (error instanceof CatalogApiError && error.kind === 'cancelled') {
        return { ok: false, error: null }
      }
      saveError.value = error
      notice.value = null
      if (error instanceof CatalogApiError && error.kind === 'conflict') {
        conflict.value = true
      } else if (error instanceof CatalogApiError && error.kind === 'forbidden') {
        denied.value = true
      } else if (isUnknownSaveResult(error)) {
        resultUnknown.value = true
      }
      return { ok: false, error }
    } finally {
      if (id === sequence) saving.value = false
    }
  }

  function selectIconMode(mode: IconDraftMode): void {
    // 切换图标来源即放弃在途读取：迟到的文件不能把模式改回 custom，也不能覆盖后选模式。
    invalidateFileRead()
    draftIconMode.value = mode
    fileError.value = null
  }

  /**
   * 读取管理员选的本机图片。超限、类型不符或读取期间换了对象/文件时，
   * 都不进入草稿：迟到的读取不会覆盖新的选择。
   */
  async function chooseIconFile(file: File | null): Promise<void> {
    fileError.value = null
    if (!file) return
    const captured = target.value
    const token = ++fileSequence
    // 新的选择会让此前的读取作废；真正开始读取前，旧的加载状态不能残留。
    fileReading.value = false
    if (captured?.kind !== 'site') {
      fileError.value = '只有站点可以设置本机图片图标。'
      return
    }
    if (file.size <= 0) {
      fileError.value = '选择的是空文件，请换一张 PNG 或 JPEG 图片。'
      return
    }
    if (file.size > ICON_MAX_BYTES) {
      fileError.value = `图片 ${file.size} 字节，超过 ${ICON_MAX_BYTES} 字节上限；没有读取这个文件。`
      return
    }
    const mediaType = file.type
    if (mediaType !== 'image/png' && mediaType !== 'image/jpeg') {
      fileError.value = '只接受 PNG 或 JPEG 图片；没有读取这个文件。'
      return
    }

    let dataUrl: string
    fileReading.value = true
    try {
      dataUrl = await readFileAsDataUrl(file)
    } catch {
      // 只有这次读取仍然有效时才留下错误；被模式切换、换对象或保存作废的读取什么都不改。
      if (stopped || token !== fileSequence || !stillCurrent(captured)) return
      fileReading.value = false
      fileError.value = '读取本机图片失败，请重新选择。'
      return
    }
    if (stopped || token !== fileSequence || !stillCurrent(captured)) return
    fileReading.value = false

    const parsed = parseIconDataUrl(dataUrl, mediaType)
    if (!parsed.ok) {
      fileError.value = parsed.message
      return
    }
    draftIconFile.value = {
      mediaType,
      base64: parsed.base64,
      byteLength: parsed.byteLength,
      fileName: file.name,
      previewUrl: dataUrl,
    }
    draftIconMode.value = 'custom'
  }

  function reset(): void {
    sequence++
    invalidateFileRead()
    controller?.abort()
    controller = null
    target.value = null
    record.value = null
    phase.value = 'idle'
    loadError.value = null
    reloadError.value = null
    reloading.value = false
    reloaded.value = false
    draftName.value = ''
    draftIconMode.value = 'keep'
    draftIconFile.value = null
    fileError.value = null
    saving.value = false
    saveError.value = null
    submitted.value = null
    notice.value = null
    conflict.value = false
    resultUnknown.value = false
    denied.value = false
  }

  function stop(): void {
    stopped = true
    reset()
  }

  if (getCurrentScope()) onScopeDispose(stop)

  return {
    target,
    record,
    phase,
    loadError,
    reloadError,
    reloading,
    reloaded,
    draftName,
    draftIconMode,
    draftIconFile,
    fileError,
    fileReading,
    saving,
    saveError,
    submitted,
    notice,
    conflict,
    resultUnknown,
    denied,
    nameResult,
    saveBlocker,
    canSave,
    open,
    reload,
    save,
    selectIconMode,
    chooseIconFile,
    reset,
    stop,
  }
}

export type CatalogMetadataController = ReturnType<typeof useCatalogMetadata>
