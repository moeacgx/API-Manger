// 运营助手咨询客户端：同源 GET /api/v1/ops/targets 与 POST /api/v1/ops/consultation。
// 契约：docs/ops-assistant.md「运营咨询后端」、consultation_http.rs。
//
// - 身份只来自同源 HttpOnly cookie；不带 Authorization，不读取、不存储、不拼接凭据。
// - GET 只用服务端返回的游标（本页最后一个可见 selector）；POST 只发 {selector, question, business_version}。
// - 问题 1..256 字符、至多 1024 UTF-8 字节、无控制字符；请求体至多 2048 字节。不合规时不发请求。
// - 错误响应只取 HTTP 状态与固定 code，不读取、不显示服务端原文；响应严格校验并绑定本轮目标与版本。
// - 不记录日志、不持久化问题或答复，没有轮询或自动重试。

import { readErrorCode, sendProtected, TransportError } from './http'
import {
  ConsultationApiError,
  isSelector,
  parseConsultation,
  parseTargets,
  type Consultation,
  type ConsultationErrorKind,
  type TargetsPage,
} from './consultation-contract'

export const OPS_BASE = '/api/v1/ops'
export const DEFAULT_CONSULTATION_TIMEOUT_MS = 10000
export const TARGET_PAGE_LIMIT = 10
export const MAX_QUESTION_CHARS = 256
export const MAX_QUESTION_BYTES = 1024
export const MAX_BODY_BYTES = 2048
const MAX_RESPONSE_CHARS = 131072
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/
const encoder = new TextEncoder()

export interface ConsultationRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export interface TurnRequest {
  selector: string
  question: string
  business_version: number
}

/** 与后端 input() 一致：非空、最多 256 个字符/1024 字节、无控制字符。 */
export function isValidQuestion(question: string): boolean {
  if (question.trim().length === 0 || CONTROL.test(question)) return false
  if ([...question].length > MAX_QUESTION_CHARS) return false
  return encoder.encode(question).length <= MAX_QUESTION_BYTES
}

function kindForResponse(status: number, text: string): ConsultationErrorKind {
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  if (status === 409) {
    // 任何 409 都意味着旧上下文不再可信：未知 code 也按“上下文已变化”处理。
    const code = readErrorCode(text)
    return code === 'expired' || code === 'evidence_insufficient' ? code : 'context_changed'
  }
  if (status === 400 || status === 413 || status === 415 || status === 422) return 'invalid'
  if (status >= 500 && status <= 504) return 'unavailable'
  return 'failed'
}

async function send(
  url: string,
  method: 'GET' | 'POST',
  body: unknown,
  options: ConsultationRequestOptions,
) {
  try {
    return await sendProtected(url, {
      method,
      body,
      signal: options.signal,
      timeoutMs: options.timeoutMs ?? DEFAULT_CONSULTATION_TIMEOUT_MS,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError) throw new ConsultationApiError(error.failure)
    throw new ConsultationApiError('network')
  }
}

function parseJson(text: string, status: number): unknown {
  if (text.length === 0 || text.length > MAX_RESPONSE_CHARS) throw new ConsultationApiError('invalid_response', status)
  try {
    return JSON.parse(text) as unknown
  } catch {
    throw new ConsultationApiError('invalid_response', status)
  }
}

/** GET /api/v1/ops/targets?limit=N[&after=<上一页末项 selector>]：只读，no-store。 */
export async function fetchTargets(
  params: { limit: number; after?: string },
  options: ConsultationRequestOptions = {},
): Promise<TargetsPage> {
  const { limit, after } = params
  if (!Number.isSafeInteger(limit) || limit < 1 || limit > TARGET_PAGE_LIMIT) throw new ConsultationApiError('invalid')
  if (after !== undefined && !isSelector(after)) throw new ConsultationApiError('invalid')
  const query = new URLSearchParams()
  query.set('limit', String(limit))
  if (after !== undefined) query.set('after', after)
  const response = await send(`${OPS_BASE}/targets?${query.toString()}`, 'GET', undefined, options)
  if (!response.ok) throw new ConsultationApiError(kindForResponse(response.status, response.text), response.status)
  return parseTargets(parseJson(response.text, response.status), limit)
}

/** POST /api/v1/ops/consultation：一问一答，服务端不保存问题；响应绑定本轮 selector 与业务版本。 */
export async function consult(
  request: TurnRequest,
  options: ConsultationRequestOptions = {},
): Promise<Consultation> {
  const { selector, question, business_version: businessVersion } = request
  if (!isSelector(selector) || !isValidQuestion(question)) throw new ConsultationApiError('invalid')
  if (!Number.isSafeInteger(businessVersion) || businessVersion < 1) throw new ConsultationApiError('invalid')
  const body = { selector, question, business_version: businessVersion }
  if (encoder.encode(JSON.stringify(body)).length > MAX_BODY_BYTES) throw new ConsultationApiError('invalid')
  const response = await send(`${OPS_BASE}/consultation`, 'POST', body, options)
  if (!response.ok) throw new ConsultationApiError(kindForResponse(response.status, response.text), response.status)
  return parseConsultation(parseJson(response.text, response.status), { selector, businessVersion })
}

/** 供组合式函数注入；测试用同样形状的桩替换。 */
export interface ConsultationApi {
  fetchTargets: typeof fetchTargets
  consult: typeof consult
}

export const consultationApi: ConsultationApi = { fetchTargets, consult }
