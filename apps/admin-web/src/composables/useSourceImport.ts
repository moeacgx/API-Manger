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
  receiptMatchesOperation,
  type ImportValidation,
} from '@/lib/discovery-import'

// 结构化导入状态机。规则与 POST .../imports 契约一致：
// - 只发送本地检查通过、且来源类型匹配的请求；服务端仍是权威。
// - 200 只代表收到回执；只有回执 status=success 且来源/操作号与本次一致才算导入成功。
// - 结果未知（网络、超时、5xx、无法解析的成功响应）时保留来源、操作号和不可变请求；
//   先读回执，之后只允许用同一操作号与同一请求体显式重放，绝不自动重发。
// - 409 表示同一来源与操作号已有不同内容；必须显式读取回执后再修改操作号提交，
//   不会静默换号，也不会覆盖原回执。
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
  | { kind: 'unknown'; error: unknown }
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
  /** 未知或冲突后是否已完成一次回执读取。 */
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

/** 明确拒绝：4xx 中扣除 408/409；服务端在这些情况下没有写回执。 */
function isDefinitiveRejection(error: unknown): boolean {
  if (!(error instanceof CatalogApiError)) return false
  if (error.kind === 'unauthorized' || error.kind === 'forbidden' || error.kind === 'not_found') {
    return true
  }
  if (error.kind === 'invalid') return true
  if (error.kind === 'conflict') return true
  if (typeof error.status === 'number') {
    return error.status >= 400 && error.status < 500 && error.status !== 408
  }
  return false
}

function isUnknownOutcome(error: unknown): boolean {
  if (!(error instanceof CatalogApiError)) return true
  if (error.kind === 'network' || error.kind === 'timeout' || error.kind === 'invalid_response') {
    return true
  }
  if (error.kind === 'cancelled') return false
  if (typeof error.status === 'number') return error.status >= 500 || error.status === 408
  return error.kind === 'failed'
}

export function useSourceImport(options: UseSourceImportOptions = {}) {
  const api: SourceImportApi = options.api ?? { importSource, fetchReceipts }
  const newOperationId =
    options.newOperationId ?? ((prefix?: string) => newImportOperationId(prefix))

  const state = shallowRef<ImportState>(emptyState())
  let sequence = 0
  let controller: AbortController | null = null
  let readController: AbortController | null = null

  function abortInFlight() {
    sequence++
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
      // 只有明确读过回执、并且草稿已经改用另一个操作号，才允许重新提交；
      // 否则仍然停在冲突状态，不能用“换号”绕过未核对的请求。
      return conflictResolved.value ? 'ready' : 'conflict'
    }
    if (!current.validation || current.text.trim() === '') return 'empty'
    return current.validation.ok ? 'ready' : 'invalid'
  })

  /** 冲突后已明确读取回执，且草稿换了一个操作号。 */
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

  const canSubmit = computed(() => phase.value === 'ready' && state.value.validation?.ok === true)

  const canReplay = computed(
    () =>
      state.value.result?.kind === 'unknown' &&
      state.value.receiptsRead &&
      state.value.submitted !== null &&
      !state.value.busy,
  )

  /** 只有服务端回执同时匹配本次来源和操作号，才算本次提交的结果。 */
  const exactReceipt = computed<SourceReceipt | null>(() => {
    const submitted = state.value.submitted
    if (!submitted) return null
    const candidates = [state.value.receipts?.latest, state.value.receipts?.last_success]
    return (
      candidates.find(
        (receipt) =>
          receipt !== null &&
          receipt !== undefined &&
          receiptMatchesOperation(receipt, submitted.sourceId, submitted.operationId),
      ) ?? null
    )
  })

  const outcomeIsSuccess = computed(
    () => state.value.result?.kind === 'receipt' && state.value.result.receipt.status === 'success',
  )

  function settle(result: ImportResult) {
    state.value = { ...state.value, busy: false, result, receiptsRead: false }
  }

  async function send(sourceId: string, submitted: SubmittedImport): Promise<ImportActionResult> {
    state.value = { ...state.value, busy: true, result: null, receiptsRead: false }
    controller?.abort()
    const current = new AbortController()
    controller = current
    const id = ++sequence
    try {
      // 重放时同样从不可变正文重建请求，避免草稿后续编辑改变指纹。
      const response = await api.importSource(sourceId, JSON.parse(submitted.body) as ImportRequest, {
        signal: current.signal,
      })
      if (id !== sequence || state.value.sourceId !== sourceId) {
        return { ok: false, error: new CatalogApiError('cancelled') }
      }
      settle({ kind: 'receipt', receipt: response })
      return { ok: true }
    } catch (error) {
      if (id !== sequence || state.value.sourceId !== sourceId) {
        return { ok: false, error: new CatalogApiError('cancelled') }
      }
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
      if (isUnknownOutcome(error)) {
        settle({ kind: 'unknown', error })
        return { ok: false, error }
      }
      settle({ kind: 'rejected', error })
      return { ok: false, error }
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
      return { ok: false, error: new CatalogApiError('invalid', undefined, '当前内容还不能提交。') }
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
   * 结果未知或冲突后，唯一先做的恢复动作：读回执。
   * 回执里出现完全匹配的来源/操作号时才把结果改判；不匹配不能证明没有写入。
   */
  async function readReceipts(): Promise<ImportActionResult> {
    const sourceId = state.value.sourceId
    if (sourceId === null || state.value.reading) {
      return { ok: false, error: new CatalogApiError('invalid', undefined, '没有可读取的来源。') }
    }
    readController?.abort()
    const current = new AbortController()
    readController = current
    const id = ++sequence
    state.value = { ...state.value, reading: true, receiptsError: null }
    try {
      const receipts = await api.fetchReceipts(sourceId, { signal: current.signal })
      if (id !== sequence || state.value.sourceId !== sourceId) {
        return { ok: false, error: new CatalogApiError('cancelled') }
      }
      const submitted = state.value.submitted
      const match = submitted
        ? [receipts.latest, receipts.last_success].find(
            (receipt) =>
              receipt !== null &&
              receiptMatchesOperation(receipt, submitted.sourceId, submitted.operationId),
          )
        : undefined
      state.value = {
        ...state.value,
        reading: false,
        receipts,
        receiptsError: null,
        receiptsRead: true,
        // 完全匹配的回执是本次结果的确证：成功写入或明确未写。
        result: match ? { kind: 'receipt', receipt: match } : state.value.result,
      }
      return { ok: true }
    } catch (error) {
      if (id !== sequence || state.value.sourceId !== sourceId) {
        return { ok: false, error: new CatalogApiError('cancelled') }
      }
      state.value = { ...state.value, reading: false, receiptsError: error }
      return { ok: false, error }
    }
  }

  /**
   * 结果未知时，在读回执之后允许一次显式重放：同一来源、同一操作号、同一不可变请求体。
   * 绝不自动调用；草稿之后的编辑不会改变重放内容。
   */
  async function replaySameRequest(): Promise<ImportActionResult> {
    const current = state.value
    if (!canReplay.value || !current.submitted || current.sourceId === null) {
      return {
        ok: false,
        error: new CatalogApiError('invalid', undefined, '先读取回执，才能用原操作号重放。'),
      }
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
    exactReceipt,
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
