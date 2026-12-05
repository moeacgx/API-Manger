// 运营助手工作台客户端：同源 Cookie 下的候选、预览、审批、运行历史与 Agent 设置。
// 契约：.tmp/agent-workspace-20261206/contract.md。
//
// - 身份只来自同源 HttpOnly cookie；不需要也不接受 Bearer，不读取或存储凭据。
// - 写请求只发固定字段，不自动重试；超时/网络/2xx 解码不符按“结果未知”处理，必须读回历史核对。
// - 成功状态严格：预览 201，transition/设置写 200，列表 200；响应绑定目标、阶段与修订版本。
// - 错误只取 HTTP 状态与固定 code，不读取、不显示服务端原文。

import { readErrorCode, sendProtected, TransportError } from './http'
import {
  OpsAgentApiError,
  parseCandidates,
  parseRun,
  parseRuns,
  parseSetting,
  parseSettings,
  parseWriteRun,
  parseWriteSetting,
  type AgentSetting,
  type CandidatesPage,
  type JobRef,
  type OpsAgentErrorKind,
  type PreviewTtlMinutes,
  type Run,
  type RunAction,
  type RunsPage,
  type SettingsPage,
  type WriteExpectation,
} from './ops-agent-contract'

export const OPS_AGENT_BASE = '/api/v1/ops/agent'
export const DEFAULT_AGENT_TIMEOUT_MS = 10000
const MAX_RESPONSE_CHARS = 262144

export interface AgentRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export interface SettingRequest {
  enabled: boolean
  previewTtlMinutes: PreviewTtlMinutes
  expectedRevision: number
}

function isWrite(method: string): boolean {
  return method === 'POST' || method === 'PUT'
}

function kindForResponse(status: number, text: string, write: boolean): OpsAgentErrorKind {
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  if (status === 409) return readErrorCode(text) === 'expired' ? 'expired' : 'context_changed'
  if (status === 422) return 'invalid_input'
  if (status === 503) return 'unavailable'
  // 5xx 对写请求可能已经提交：不能当作确定失败，也不能乐观标成功。
  if (status >= 500 && status <= 599) return write ? 'unknown_write' : 'failed'
  return 'failed'
}

async function send(
  url: string,
  method: 'GET' | 'POST' | 'PUT',
  body: unknown,
  options: AgentRequestOptions,
) {
  try {
    return await sendProtected(url, {
      method,
      body,
      signal: options.signal,
      timeoutMs: options.timeoutMs ?? DEFAULT_AGENT_TIMEOUT_MS,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError) {
      if (error.failure === 'cancelled') throw new OpsAgentApiError('cancelled')
      // 写请求已经发出时，超时或网络中断都不能断言未写入。
      if (isWrite(method)) throw new OpsAgentApiError('unknown_write')
      throw new OpsAgentApiError(error.failure)
    }
    throw new OpsAgentApiError(isWrite(method) ? 'unknown_write' : 'network')
  }
}

function parseJson(text: string, status: number, write: boolean): unknown {
  if (text.length === 0 || text.length > MAX_RESPONSE_CHARS) {
    throw new OpsAgentApiError(write ? 'unknown_write' : 'invalid_response', status)
  }
  try {
    return JSON.parse(text) as unknown
  } catch {
    throw new OpsAgentApiError(write ? 'unknown_write' : 'invalid_response', status)
  }
}

function decodeWrite<T>(parse: () => T, status: number): T {
  try {
    return parse()
  } catch {
    // 写请求已得到成功状态但响应不可核对：只能读回历史确认。
    throw new OpsAgentApiError('unknown_write', status)
  }
}

/** GET /api/v1/ops/agent/candidates：最多 20 条已有审批资格的任务引用。 */
export async function fetchCandidates(options: AgentRequestOptions = {}): Promise<CandidatesPage> {
  const response = await send(`${OPS_AGENT_BASE}/candidates`, 'GET', undefined, options)
  if (!response.ok) {
    throw new OpsAgentApiError(kindForResponse(response.status, response.text, false), response.status)
  }
  if (response.status !== 200) throw new OpsAgentApiError('invalid_response', response.status)
  return parseCandidates(parseJson(response.text, response.status, false))
}

/** POST /api/v1/ops/agent/previews：严格 {job_id}，201 返回 previewed 运行。 */
export async function createPreview(
  job: JobRef,
  options: AgentRequestOptions = {},
): Promise<Run> {
  const response = await send(`${OPS_AGENT_BASE}/previews`, 'POST', { job_id: job.jobId }, options)
  if (!response.ok) {
    throw new OpsAgentApiError(kindForResponse(response.status, response.text, true), response.status)
  }
  if (response.status !== 201) throw new OpsAgentApiError('unknown_write', response.status)
  const value = parseJson(response.text, response.status, true)
  return decodeWrite(() => parseWriteRun(value, { kind: 'preview', job }), response.status)
}

/** POST /api/v1/ops/agent/runs/{id}/transition：严格 {action,expected_revision}。 */
export async function transitionRun(
  request: { run: Run; action: RunAction },
  options: AgentRequestOptions = {},
): Promise<Run> {
  const { run, action } = request
  const body = { action, expected_revision: run.revision }
  const url = `${OPS_AGENT_BASE}/runs/${encodeURIComponent(run.id)}/transition`
  const response = await send(url, 'POST', body, options)
  if (!response.ok) {
    throw new OpsAgentApiError(kindForResponse(response.status, response.text, true), response.status)
  }
  if (response.status !== 200) throw new OpsAgentApiError('unknown_write', response.status)
  const value = parseJson(response.text, response.status, true)
  const expected: WriteExpectation = {
    kind: 'transition',
    action,
    runId: run.id,
    expectedRevision: run.revision,
  }
  return decodeWrite(() => parseWriteRun(value, expected), response.status)
}

/** GET /api/v1/ops/agent/runs：只读，按 (created_at,id) 倒序，最多 30 条。 */
export async function fetchRuns(options: AgentRequestOptions = {}): Promise<RunsPage> {
  const response = await send(`${OPS_AGENT_BASE}/runs`, 'GET', undefined, options)
  if (!response.ok) {
    throw new OpsAgentApiError(kindForResponse(response.status, response.text, false), response.status)
  }
  if (response.status !== 200) throw new OpsAgentApiError('invalid_response', response.status)
  return parseRuns(parseJson(response.text, response.status, false))
}

/** GET /api/v1/ops/agent/settings：只读实例设置。 */
export async function fetchSettings(options: AgentRequestOptions = {}): Promise<SettingsPage> {
  const response = await send(`${OPS_AGENT_BASE}/settings`, 'GET', undefined, options)
  if (!response.ok) {
    throw new OpsAgentApiError(kindForResponse(response.status, response.text, false), response.status)
  }
  if (response.status !== 200) throw new OpsAgentApiError('invalid_response', response.status)
  return parseSettings(parseJson(response.text, response.status, false))
}

/** PUT /api/v1/ops/agent/settings/{instance_id}：严格版本；成功以回执为准。 */
export async function updateSetting(
  request: { instanceId: string; setting: SettingRequest },
  options: AgentRequestOptions = {},
): Promise<AgentSetting> {
  const { instanceId, setting } = request
  const body = {
    enabled: setting.enabled,
    preview_ttl_minutes: setting.previewTtlMinutes,
    expected_revision: setting.expectedRevision,
  }
  const url = `${OPS_AGENT_BASE}/settings/${encodeURIComponent(instanceId)}`
  const response = await send(url, 'PUT', body, options)
  if (!response.ok) {
    throw new OpsAgentApiError(kindForResponse(response.status, response.text, true), response.status)
  }
  if (response.status !== 200) throw new OpsAgentApiError('unknown_write', response.status)
  const value = parseJson(response.text, response.status, true)
  return decodeWrite(
    () =>
      parseWriteSetting(value, {
        instanceId,
        enabled: setting.enabled,
        previewTtlMinutes: setting.previewTtlMinutes,
        expectedRevision: setting.expectedRevision,
      }),
    response.status,
  )
}

/** 供组合式函数注入；测试用同样形状的桩替换。 */
export interface OpsAgentApi {
  fetchCandidates: typeof fetchCandidates
  createPreview: typeof createPreview
  transitionRun: typeof transitionRun
  fetchRuns: typeof fetchRuns
  fetchSettings: typeof fetchSettings
  updateSetting: typeof updateSetting
}

export const opsAgentApi: OpsAgentApi = {
  fetchCandidates,
  createPreview,
  transitionRun,
  fetchRuns,
  fetchSettings,
  updateSetting,
}

export { OpsAgentApiError, parseRun }
