import { computed, getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { CatalogApiError } from '@/api/catalog'
import {
  fetchReceipts,
  importSource,
  type ImportRequest,
  type SourceKind,
  type SourceReceipt,
  type SourceReceipts,
} from '@/api/sources'
import {
  inspectImportText,
  newImportOperationId,
  validateReceiptsEnvelope,
  validateSourceReceipt,
  type ImportValidation,
} from '@/lib/discovery-import'

// 结构化导入状态机。规则与 POST .../imports 契约一致：
// - 只发送本地检查通过、且来源类型匹配的请求；服务端仍是权威。
// - 200 只代表收到回执。POST 响应必须通过严格、有限的回执校验（来源、操作号、
//   来源类型、状态、时间、许可、快照）；不合格或与本次不一致按结果未知处理，
//   不能当作成功，也不能刷新成成功。
// - GET 回执只显示可见的历史记录。它没有请求指纹，即使来源与操作号相同，
//   也不能证明当前请求体已写入，不能结算未知结果或冲突。
// - 结果未知时保留来源、操作号和不可变请求；先读回执，之后只允许用同一来源、
//   同一操作号与同一请求体显式重放。只有校验过的 POST 回执能结算。
// - 409 表示同一来源与操作号已有不同内容；匹配的历史回执也不能改判。必须
//   成功读取回执并换一个操作号后才能重新提交，草稿保留。
// - POST 与 GET 互斥：任一在途时另一个不能开始，忙标记总会在当前请求结束时复位。
// - 来源、会话或页面变化时丢弃在途响应。

export type ImportPhase =
  | 'empty'
  | 'invalid'
  | 'ready'
  | 'submitting'
  | 'receipt'
  | 'unknown'
  | 'conflict'
  | 'rejected'

export interface SubmittedImport {
  sourceId: string
  operationId: string
  /** 不可变请求快照；重放只用它，不读取之后可能被编辑的草稿。 */
  request: ImportRequest
  body: string
}

export type ImportResult =
  | { kind: 'receipt'; receipt: SourceReceipt }
  /** responseInvalid 表示 POST 的成功响应本身不合格，仍按未知处理。 */
  | { kind: 'unknown'; error: unknown; responseInvalid?: boolean }
  | { kind: 'conflict'; error: unknown }
  | { kind: 'rejected'; error: unknown }

export interface ImportState {
  sourceId: string | null
  kind: SourceKind | null
  text: string
  validation: ImportValidation | null
  submitted: SubmittedImport | null
  result: ImportResult | null
  busy: boolean
  /** 未知或冲突后是否已完成一次成功的回执读取。 */
  receiptsRead: boolean
  receipts: SourceReceipts | null
  receiptsError: unknown
  reading: boolean
}

export type ImportActionResult = { ok: true } | { ok: false; error: unknown }

export interface SourceImportApi {
  importSource: typeof importSource
  fetchReceipts: typeof fetchReceipts
}

export interface UseSourceImportOptions {
  api?: SourceImportApi
  newOperationId?: (prefix?: string) => string
}

function emptyState(sourceId: string | null = null, kind: SourceKind | null = null): ImportState {
  return {
    sourceId,
    kind,
    text: '',
    validation: null,
    submitted: null,
    result: null,
    busy: false,
    receiptsRead: false,
    receipts: null,
    receiptsError: null,
    reading: false,
  }
}

function cancelled(): ImportActionResult {
  return { ok: false, error: new CatalogApiError('cancelled') }
}

function rejected(message: string): ImportActionResult {
  return { ok: false, error: new CatalogApiError('invalid', undefined, message) }
}

/** 明确拒绝：4xx 中扣除 408/409；服务端在这些情况下没有写回执。 */
function isDefinitiveRejection(error: unknown): boolean {
  if (!(error instanceof CatalogApiError)) return false
  if (error.kind === 'unauthorized' || error.kind === 'forbidden' || error.kind === 'not_found') {
    return true
  }
  if (error.kind === 'invalid') return true
  if (typeof error.status === 'number') {
    return error.status >= 400 && error.status < 500 && error.status !== 408
  }
  return false
}

export function useSourceImport(options: UseSourceImportOptions = {}) {
  const api: SourceImportApi = options.api ?? { importSource, fetchReceipts }
  const newOperationId =
    options.newOperationId ?? ((prefix?: string) => newImportOperationId(prefix))

  const state = shallowRef<ImportState>(emptyState())
  let sendSequence = 0
  let readSequence = 0
  let controller: AbortController | null = null
  let readController: AbortController | null = null

  function abortInFlight() {
    sendSequence++
    readSequence++
    controller?.abort()
    controller = null
    readController?.abort()
    readController = null
  }

  /** 换来源或换页面：旧来源的未决请求不能再写入新状态。 */
  function selectSource(sourceId: string, kind: SourceKind) {
    if (state.value.sourceId === sourceId && state.value.kind === kind) return
    abortInFlight()
    state.value = emptyState(sourceId, kind)
  }

  function setText(text: string) {
    const source = state.value
    if (!source.kind) return
    const validation = inspectImportText(text, source.kind)
    state.value = { ...state.value, text, validation }
  }

  const phase = computed<ImportPhase>(() => {
    const current = state.value
    if (current.busy) return 'submitting'
    if (current.result?.kind === 'unknown') return 'unknown'
    if (current.result?.kind === 'conflict') {
      // 只有明确读取过回执、并且草稿已经改用另一个操作号，才允许重新提交；
      // 否则仍然停在冲突状态，不能用“换号”绕过未核对的请求。
      return conflictResolved.value ? 'ready' : 'conflict'
    }
    if (!current.validation || current.text.trim() === '') return 'empty'
    return current.validation.ok ? 'ready' : 'invalid'
  })

  /** 冲突后已成功读取回执，且草稿换了一个操作号。 */
  const conflictResolved = computed(() => {
    const current = state.value
    if (current.result?.kind !== 'conflict' || !current.receiptsRead) return false
    const submitted = current.submitted
    const request = current.validation?.request
    return (
      submitted !== null &&
      request != null &&
      current.validation?.ok === true &&
      request.operation_id !== submitted.operationId
    )
  })

  const canSubmit = computed(
    () =>
      phase.value === 'ready' &&
      state.value.validation?.ok === true &&
      !state.value.busy &&
      !state.value.reading,
  )

  const canReplay = computed(
    () =>
      state.value.result?.kind === 'unknown' &&
      state.value.receiptsRead &&
      state.value.submitted !== null &&
      !state.value.busy &&
      !state.value.reading,
  )

  /** 只有通过校验的 POST 回执才可能代表成功。 */
  const outcomeIsSuccess = computed(
    () => state.value.result?.kind === 'receipt' && state.value.result.receipt.status === 'success',
  )

  function settle(result: ImportResult) {
    state.value = { ...state.value, busy: false, result, receiptsRead: false }
  }

  async function send(sourceId: string, submitted: SubmittedImport): Promise<ImportActionResult> {
    if (state.value.busy || state.value.reading) {
      return rejected('另一个请求正在进行；等它结束后再试。')
    }
    const sourceKind = state.value.kind
    if (state.value.sourceId !== sourceId || sourceKind === null) {
      return rejected('来源已变化；请重新打开导入。')
    }
    state.value = { ...state.value, busy: true, result: null, receiptsRead: false }
    controller?.abort()
    const current = new AbortController()
    controller = current
    const id = ++sendSequence
    try {
      // 重放时同样从不可变正文重建请求，避免草稿后续编辑改变指纹。
      const raw = await api.importSource(sourceId, JSON.parse(submitted.body) as ImportRequest, {
        signal: current.signal,
      })
      if (id !== sendSequence || state.value.sourceId !== sourceId) return cancelled()

      const validation = validateSourceReceipt(raw, {
        sourceId,
        operationId: submitted.operationId,
        sourceKind,
      })
      if (!validation.ok) {
        // 成功响应不合格或与本次不一致：只能按未知处理，不能当成功，也不能刷新为成功。
        const error = new CatalogApiError('invalid_response', undefined, validation.reason)
        settle({ kind: 'unknown', error, responseInvalid: true })
        return { ok: false, error }
      }
      settle({ kind: 'receipt', receipt: validation.receipt })
      return { ok: true }
    } catch (error) {
      if (id !== sendSequence || state.value.sourceId !== sourceId) return cancelled()
      if (error instanceof CatalogApiError && error.kind === 'cancelled') {
        state.value = { ...state.value, busy: false }
        return { ok: false, error }
      }
      if (error instanceof CatalogApiError && error.kind === 'conflict') {
        settle({ kind: 'conflict', error })
        return { ok: false, error }
      }
      if (isDefinitiveRejection(error)) {
        settle({ kind: 'rejected', error })
        return { ok: false, error }
      }
      // 网络、超时、5xx、无法解析的响应：可能已写入，也可能没有。
      settle({ kind: 'unknown', error })
      return { ok: false, error }
    } finally {
      if (id === sendSequence && state.value.busy) {
        state.value = { ...state.value, busy: false }
      }
    }
  }

  /** 提交当前草稿；只发一次，失败后由调用方按结果类型处理。 */
  async function submit(): Promise<ImportActionResult> {
    const current = state.value
    const request = current.validation?.request
    if (
      !canSubmit.value ||
      current.sourceId === null ||
      !request ||
      current.validation?.ok !== true
    ) {
      return rejected('当前内容还不能提交。')
    }
    const submitted: SubmittedImport = {
      sourceId: current.sourceId,
      operationId: request.operation_id,
      request,
      body: JSON.stringify(request),
    }
    state.value = { ...state.value, submitted }
    return send(current.sourceId, submitted)
  }

  /**
   * 未知或冲突后的恢复动作：先成功读取一次回执。
   * GET 只展示历史记录，绝不改写结果；它没有请求指纹，不能结算当前请求。
   */
  async function readReceipts(): Promise<ImportActionResult> {
    const sourceId = state.value.sourceId
    if (sourceId === null) return rejected('没有可读取的来源。')
    if (state.value.reading) return rejected('已经在读取回执。')
    if (state.value.busy) return rejected('提交进行中；等回执后再读取。')

    readController?.abort()
    const current = new AbortController()
    readController = current
    const id = ++readSequence
    state.value = { ...state.value, reading: true, receiptsError: null }
    try {
      const raw = await api.fetchReceipts(sourceId, { signal: current.signal })
      if (id !== readSequence || state.value.sourceId !== sourceId) return cancelled()

      const validation = validateReceiptsEnvelope(raw, sourceId)
      if (!validation.ok) {
        const error = new CatalogApiError('invalid_response', undefined, validation.reason)
        state.value = { ...state.value, reading: false, receiptsError: error }
        return { ok: false, error }
      }
      state.value = {
        ...state.value,
        reading: false,
        receipts: validation.receipts,
        receiptsError: null,
        receiptsRead: true,
      }
      // 故意不修改 result：历史回执不能证明当前请求体已写入。
      return { ok: true }
    } catch (error) {
      if (id !== readSequence || state.value.sourceId !== sourceId) return cancelled()
      state.value = { ...state.value, reading: false, receiptsError: error }
      return { ok: false, error }
    } finally {
      if (id === readSequence && state.value.reading) {
        state.value = { ...state.value, reading: false }
      }
    }
  }

  /**
   * 结果未知时，在成功读取回执之后允许一次显式重放：
   * 同一来源、同一操作号、同一不可变请求体。绝不自动调用。
   */
  async function replaySameRequest(): Promise<ImportActionResult> {
    const current = state.value
    if (!canReplay.value || !current.submitted || current.sourceId === null) {
      return rejected('先成功读取回执，才能用原操作号重放。')
    }
    return send(current.sourceId, current.submitted)
  }

  /**
   * 只为界面展示生成一个建议操作号；是否使用仍由管理员在草稿里确认。
   * 不在未知结果时使用：未知结果不能靠换号绕过。
   */
  function suggestOperationId(prefix?: string): string {
    return newOperationId(prefix)
  }

  function reset() {
    abortInFlight()
    const { sourceId, kind } = state.value
    state.value = emptyState(sourceId, kind)
  }

  function stop() {
    abortInFlight()
  }

  if (getCurrentScope()) onScopeDispose(stop)

  return {
    state,
    phase,
    canSubmit,
    canReplay,
    conflictResolved,
    outcomeIsSuccess,
    selectSource,
    setText,
    submit,
    readReceipts,
    replaySameRequest,
    suggestOperationId,
    reset,
    stop,
  }
}
