import type { FetchOperation, FetchState, SourceReceipt } from '@/api/sources'
import {
  isRfc3339DateTime,
  isUsableImportOperationId,
  validateSourceReceipt,
} from './discovery-import'

// 固定路径刷新与回查的同一份解码：
// - 外层必须是本次不可变来源与操作号的对象，状态、失败码、版本、时间都有界。
// - 只有 succeeded 且带有同身份成功回执才宣布成功；缺少回执、回执串键或类型不符
//   一律拒绝。
// - 后端先读操作行、再独立读回执，操作从 unknown 变成成功时可能先看到同键成功
//   回执。这里接受这种保守形状，但外层仍是 unknown，绝不升级状态或解锁再次提交。
// - blocked_unknown 实际有结束时间，仍属结果未知。
// - 不修改通用 catalogRequest；调用方把失败统一映射为脱敏 invalid_response。

export const FETCH_STATES: readonly FetchState[] = [
  'reserved',
  'unknown',
  'succeeded',
  'failed',
  'disabled',
  'missing_permission',
  'rate_limited',
  'blocked_unknown',
]

/** 与 useSources 一致：这些状态仍属结果未知，只能查询同一操作。 */
export const UNKNOWN_FETCH_STATES: readonly FetchState[] = [
  'reserved',
  'unknown',
  'blocked_unknown',
]

export const MAX_FAILURE_CODE_BYTES = 32
const FAILURE_CODE = /^[a-z][a-z0-9_]*$/

export interface FetchExpectation {
  sourceId: string
  operationId: string
}

export type FetchDecode =
  | { ok: true; operation: FetchOperation }
  | { ok: false; reason: string }

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function boundedFailureCode(value: unknown): string | null | undefined {
  if (value === null) return null
  if (
    typeof value !== 'string' ||
    byteLength(value) > MAX_FAILURE_CODE_BYTES ||
    !FAILURE_CODE.test(value)
  ) {
    return undefined
  }
  return value
}

function byteLength(value: string): number {
  return new TextEncoder().encode(value).length
}

export function decodeFetchOperation(raw: unknown, expected: FetchExpectation): FetchDecode {
  if (!isUsableImportOperationId(expected.sourceId)) {
    return { ok: false, reason: '来源标识无效。' }
  }
  if (!isUsableImportOperationId(expected.operationId)) {
    return { ok: false, reason: '刷新操作号无效。' }
  }
  if (!isPlainObject(raw)) return { ok: false, reason: '刷新结果不是对象。' }
  if (raw.source_id !== expected.sourceId) {
    return { ok: false, reason: '刷新结果来源与本次来源不一致。' }
  }
  if (raw.operation_id !== expected.operationId) {
    return { ok: false, reason: '刷新结果操作号与本次操作不一致。' }
  }
  if (typeof raw.state !== 'string' || !FETCH_STATES.includes(raw.state as FetchState)) {
    return { ok: false, reason: '刷新结果状态无法识别。' }
  }
  const state = raw.state as FetchState
  const code = boundedFailureCode(raw.failure_code)
  if (code === undefined) return { ok: false, reason: '刷新结果失败码不合法。' }
  const pending = state === 'reserved' || state === 'unknown'
  if (state === 'succeeded' || pending) {
    if (code !== null) return { ok: false, reason: '刷新结果失败码与状态不一致。' }
  } else if (code === null) {
    return { ok: false, reason: '刷新结果缺少失败码。' }
  }
  if (typeof raw.version !== 'number' || !Number.isSafeInteger(raw.version) || raw.version <= 0) {
    return { ok: false, reason: '刷新结果版本不是正安全整数。' }
  }
  if (!isRfc3339DateTime(raw.started_at)) {
    return { ok: false, reason: '刷新结果开始时间不合法。' }
  }
  if (raw.finished_at !== null && !isRfc3339DateTime(raw.finished_at)) {
    return { ok: false, reason: '刷新结果结束时间不合法。' }
  }
  if (pending && raw.finished_at !== null) {
    return { ok: false, reason: '未结束的刷新不应有结束时间。' }
  }
  if (!pending && raw.finished_at === null) {
    return { ok: false, reason: '已结束的刷新缺少结束时间。' }
  }

  let receipt: SourceReceipt | null = null
  if (raw.receipt !== null && raw.receipt !== undefined) {
    const decoded = validateSourceReceipt(raw.receipt, {
      sourceId: expected.sourceId,
      operationId: expected.operationId,
      sourceKind: 'original_new_api',
      acquisition: 'server_fetch',
    })
    if (!decoded.ok) return { ok: false, reason: decoded.reason }
    receipt = decoded.receipt
    if (receipt.status === 'success' && state !== 'succeeded' && state !== 'unknown') {
      return { ok: false, reason: '刷新结果的成功回执与状态不一致。' }
    }
    if (state !== 'succeeded' && state !== 'failed' && state !== 'unknown') {
      return { ok: false, reason: '该刷新状态不应携带回执。' }
    }
  }
  if (state === 'succeeded' && receipt?.status !== 'success') {
    return { ok: false, reason: '成功的刷新缺少同身份成功回执。' }
  }
  if (receipt?.status === 'success' && state === 'unknown') {
    // 读竞争下的保守形状：回执提前可见，但外层仍是 unknown；
    // 保留该回执供展示，绝不据此升级状态或允许新的 POST。
    return {
      ok: true,
      operation: {
        source_id: expected.sourceId,
        operation_id: expected.operationId,
        state: 'unknown',
        failure_code: null,
        receipt,
        version: raw.version,
        started_at: raw.started_at,
        finished_at: null,
      },
    }
  }
  return {
    ok: true,
    operation: {
      source_id: expected.sourceId,
      operation_id: expected.operationId,
      state,
      failure_code: code,
      receipt,
      version: raw.version,
      started_at: raw.started_at,
      finished_at: raw.finished_at,
    },
  }
}
