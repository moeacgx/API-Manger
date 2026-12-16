// 运营助手模型连接客户端：只访问同源 /api/v1/ops/agent/model-connection（读取、获取模型、保存）。
// 合同：.tmp/agent-model-connection-20261206/contract.md。
//
// - 请求地址是固定的同源路径；用户输入的 API 地址只作为请求体字段，浏览器从不直接连接它。
// - 身份只来自同源 HttpOnly cookie；不带 Authorization，不读取、不存储令牌。
// - 令牌只进请求体：不记录、不回显、不进入错误或日志；复用已保存令牌时发 api_token:null。
// - 错误只取 HTTP 状态与固定 code 的封闭映射，不读取、不显示服务端原文。
// - 保存以服务端成功回执为准；超时、网络中断或回执不可核对一律按“结果未知”，不自动重试。

import { readErrorCode, sendProtected, TransportError } from './http'
import {
  ModelConnectionApiError,
  isApiToken,
  isModelId,
  normalizeBaseUrl,
  parseModelConnection,
  parseModelList,
  parseSaveReceipt,
  type ModelConnection,
  type ModelConnectionErrorKind,
  type ModelList,
} from './agent-model-connection-contract'

export const MODEL_CONNECTION_URL = '/api/v1/ops/agent/model-connection'
export const MODEL_LIST_URL = `${MODEL_CONNECTION_URL}/models`
export const DEFAULT_CONNECTION_TIMEOUT_MS = 10000
/** 获取模型与保存都要经服务端访问上游，给更长但有界的时间。 */
export const UPSTREAM_TIMEOUT_MS = 20000
const MAX_RESPONSE_CHARS = 65536

export interface ConnectionRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export interface ModelListRequest {
  expectedRevision: number
  baseUrl: string
  /** null 表示复用服务端已保存的令牌（仅同一批准地址、版本匹配时服务端才接受）。 */
  apiToken: string | null
}

export interface SaveRequest extends ModelListRequest {
  defaultModel: string
}

function kindForResponse(status: number, text: string, write: boolean): ModelConnectionErrorKind {
  const code = readErrorCode(text)
  if (status === 401) return 'unauthorized'
  if (status === 403) return code === 'destination_not_allowed' ? 'destination_not_allowed' : 'forbidden'
  if (status === 404) return 'unavailable'
  if (status === 409) return 'version_conflict'
  if (status === 422) {
    return code === 'model_not_available' || code === 'token_required_for_address' ? code : 'invalid_input'
  }
  if (status === 400 || status === 413 || status === 415) return 'invalid_input'
  if (status === 429) return 'rate_limited'
  if (status === 502) return code === 'provider_auth_failed' ? 'provider_auth_failed' : 'provider_unavailable'
  if (status === 503) return 'unavailable'
  // 其余 5xx 对保存可能已经提交：不能当作确定失败，也不能乐观标成功。
  if (status >= 500 && status <= 599) return write ? 'unknown_write' : 'failed'
  return 'failed'
}

async function send(
  url: string,
  method: 'GET' | 'POST' | 'PUT',
  body: unknown,
  options: ConnectionRequestOptions,
  defaultTimeoutMs: number,
) {
  try {
    return await sendProtected(url, {
      method,
      body,
      signal: options.signal,
      timeoutMs: options.timeoutMs ?? defaultTimeoutMs,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError && error.failure === 'cancelled') throw new ModelConnectionApiError('cancelled')
    // 保存请求已发出时，超时或网络中断都不能断言未写入。
    if (method === 'PUT') throw new ModelConnectionApiError('unknown_write')
    throw new ModelConnectionApiError(error instanceof TransportError ? error.failure : 'network')
  }
}

function parseJson(text: string, status: number, write: boolean): unknown {
  const failure: ModelConnectionErrorKind = write ? 'unknown_write' : 'invalid_response'
  if (text.length === 0 || text.length > MAX_RESPONSE_CHARS) throw new ModelConnectionApiError(failure, status)
  try {
    return JSON.parse(text) as unknown
  } catch {
    throw new ModelConnectionApiError(failure, status)
  }
}

function listBody(request: ModelListRequest) {
  const baseUrl = normalizeBaseUrl(request.baseUrl)
  if (!Number.isSafeInteger(request.expectedRevision) || request.expectedRevision < 0 || baseUrl === null) {
    throw new ModelConnectionApiError('invalid_input')
  }
  if (request.apiToken !== null && !isApiToken(request.apiToken)) throw new ModelConnectionApiError('invalid_input')
  return { expected_revision: request.expectedRevision, base_url: baseUrl, api_token: request.apiToken }
}

/** GET：当前默认连接与状态；普通使用者只得到默认模型与是否已配置。 */
export async function fetchModelConnection(options: ConnectionRequestOptions = {}): Promise<ModelConnection> {
  const response = await send(MODEL_CONNECTION_URL, 'GET', undefined, options, DEFAULT_CONNECTION_TIMEOUT_MS)
  if (!response.ok) throw new ModelConnectionApiError(kindForResponse(response.status, response.text, false), response.status)
  if (response.status !== 200) throw new ModelConnectionApiError('invalid_response', response.status)
  return parseModelConnection(parseJson(response.text, response.status, false))
}

/** POST：显式点击「获取模型」才发；不保存任何东西。 */
export async function fetchModels(request: ModelListRequest, options: ConnectionRequestOptions = {}): Promise<ModelList> {
  const body = listBody(request)
  const response = await send(MODEL_LIST_URL, 'POST', body, options, UPSTREAM_TIMEOUT_MS)
  if (!response.ok) throw new ModelConnectionApiError(kindForResponse(response.status, response.text, false), response.status)
  if (response.status !== 200) throw new ModelConnectionApiError('invalid_response', response.status)
  return parseModelList(parseJson(response.text, response.status, false), request.expectedRevision)
}

/** PUT：显式点击「保存」才发；成功以服务端回执为准。 */
export async function saveModelConnection(request: SaveRequest, options: ConnectionRequestOptions = {}): Promise<ModelConnection> {
  const base = listBody(request)
  if (!isModelId(request.defaultModel)) throw new ModelConnectionApiError('invalid_input')
  const body = { ...base, default_model: request.defaultModel }
  const response = await send(MODEL_CONNECTION_URL, 'PUT', body, options, UPSTREAM_TIMEOUT_MS)
  if (!response.ok) throw new ModelConnectionApiError(kindForResponse(response.status, response.text, true), response.status)
  if (response.status !== 200) throw new ModelConnectionApiError('unknown_write', response.status)
  const value = parseJson(response.text, response.status, true)
  try {
    return parseSaveReceipt(value, { expectedRevision: request.expectedRevision, defaultModel: request.defaultModel })
  } catch {
    // 已得到成功状态但回执不可核对：只能重新读取确认。
    throw new ModelConnectionApiError('unknown_write', response.status)
  }
}

/** 供组合式函数注入；测试用同样形状的桩替换。 */
export interface ModelConnectionApi {
  fetchModelConnection: typeof fetchModelConnection
  fetchModels: typeof fetchModels
  saveModelConnection: typeof saveModelConnection
}

export const modelConnectionApi: ModelConnectionApi = { fetchModelConnection, fetchModels, saveModelConnection }

export { ModelConnectionApiError }
