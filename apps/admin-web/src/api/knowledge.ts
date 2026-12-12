// 授权知识条目与版本历史的只读客户端：同源 GET，不带 Authorization/Cookie 头。
// 契约：docs/knowledge-entry-index.md、knowledge_http.rs。
//
// - selector 来自当前已选可信目标；条目只能来自本次列表实际返回的键。
// - 路由段与游标各编码一次；列表与历史都不预取，也不发起任何写入。
// - 401 交给会话层；403 由调用方清除已撤范围；422/409 需刷新或重选；503 与暂时失败仅可人工重试。
// - 响应严格校验并绑定请求的 limit/after/through；不符即 invalid_response，不显示任何部分内容。

import { readErrorCode, sendProtected, TransportError } from './http'
import {
  ENTRY_PAGE_LIMIT,
  KnowledgeApiError,
  isKnowledgeId,
  parseKnowledgeEntries,
  parseKnowledgeHistory,
  type KnowledgeEntriesPage,
  type KnowledgeErrorKind,
  type KnowledgeHistoryPage,
} from './knowledge-contract'

export const KNOWLEDGE_BASE = '/api/v1/ops/knowledge'
export const DEFAULT_KNOWLEDGE_TIMEOUT_MS = 10000
const MAX_RESPONSE_CHARS = 262144

export interface KnowledgeRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export interface EntryRequest {
  selector: string
  limit: number
  after?: string
}
export interface HistoryRequest {
  selector: string
  entry: string
  limit: number
  after: number
  through?: number
}

function kindForResponse(status: number): KnowledgeErrorKind {
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  if (status === 409) return 'context_changed'
  if (status === 405 || status === 422) return 'invalid'
  if (status >= 500 && status <= 504) return 'unavailable'
  return 'failed'
}

async function send(url: string, options: KnowledgeRequestOptions) {
  try {
    return await sendProtected(url, {
      method: 'GET',
      signal: options.signal,
      timeoutMs: options.timeoutMs ?? DEFAULT_KNOWLEDGE_TIMEOUT_MS,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError) throw new KnowledgeApiError(error.failure)
    throw new KnowledgeApiError('network')
  }
}

function parseJson(text: string, status: number): unknown {
  if (text.length === 0 || text.length > MAX_RESPONSE_CHARS) throw new KnowledgeApiError('invalid_response', status)
  try {
    return JSON.parse(text) as unknown
  } catch {
    throw new KnowledgeApiError('invalid_response', status)
  }
}

function requireLimit(limit: number): void {
  if (!Number.isSafeInteger(limit) || limit < 1 || limit > ENTRY_PAGE_LIMIT) throw new KnowledgeApiError('invalid')
}

/** GET /api/v1/ops/knowledge/{selector}/entries?limit=N[&after=key]：只读，no-store。 */
export async function fetchKnowledgeEntries(
  params: EntryRequest,
  options: KnowledgeRequestOptions = {},
): Promise<KnowledgeEntriesPage> {
  const { selector, limit, after } = params
  if (!isKnowledgeId(selector)) throw new KnowledgeApiError('invalid')
  requireLimit(limit)
  if (after !== undefined && !isKnowledgeId(after)) throw new KnowledgeApiError('invalid')
  const query = new URLSearchParams()
  query.set('limit', String(limit))
  if (after !== undefined) query.set('after', after)
  const url = `${KNOWLEDGE_BASE}/${encodeURIComponent(selector)}/entries?${query.toString()}`
  const response = await send(url, options)
  if (!response.ok) throw new KnowledgeApiError(kindForResponse(response.status), response.status, readErrorCode(response.text))
  return parseKnowledgeEntries(parseJson(response.text, response.status), limit)
}

/** GET /api/v1/ops/knowledge/{selector}/{entry}/history?limit=N[&after=N][&through=N]：只读。 */
export async function fetchKnowledgeHistory(
  params: HistoryRequest,
  options: KnowledgeRequestOptions = {},
): Promise<KnowledgeHistoryPage> {
  const { selector, entry, limit, after, through } = params
  if (!isKnowledgeId(selector) || !isKnowledgeId(entry)) throw new KnowledgeApiError('invalid')
  requireLimit(limit)
  if (!Number.isSafeInteger(after) || after < 0) throw new KnowledgeApiError('invalid')
  if (through !== undefined && (!Number.isSafeInteger(through) || through < 0)) throw new KnowledgeApiError('invalid')
  // 后续页必须携带首屏固定 through，避免游标跨快照漂移。
  if (after > 0 && through === undefined) throw new KnowledgeApiError('invalid')
  const query = new URLSearchParams()
  query.set('limit', String(limit))
  if (after > 0) query.set('after', String(after))
  if (through !== undefined) query.set('through', String(through))
  const url = `${KNOWLEDGE_BASE}/${encodeURIComponent(selector)}/${encodeURIComponent(entry)}/history?${query.toString()}`
  const response = await send(url, options)
  if (!response.ok) throw new KnowledgeApiError(kindForResponse(response.status), response.status, readErrorCode(response.text))
  return parseKnowledgeHistory(parseJson(response.text, response.status), { after, through: through ?? null, limit })
}

/** 供组合式函数注入；测试用同样形状的桩替换。 */
export interface KnowledgeApi {
  fetchEntries: typeof fetchKnowledgeEntries
  fetchHistory: typeof fetchKnowledgeHistory
}

export const knowledgeApi: KnowledgeApi = { fetchEntries: fetchKnowledgeEntries, fetchHistory: fetchKnowledgeHistory }
