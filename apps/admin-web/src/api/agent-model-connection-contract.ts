// 运营助手模型连接的固定 DTO 与严格解析（合同：.tmp/agent-model-connection-20261206/contract.md）。
// 只接受固定字段：未知字段、越界值、前后矛盾的回执整体拒绝；错误只按封闭枚举解释，不保留响应原文。
// API 令牌只出现在发往同源服务端的请求体里，不出现在任何返回值、错误或日志中。

export type ModelConnectionErrorKind =
  | 'unauthorized'
  | 'forbidden'
  | 'destination_not_allowed'
  | 'invalid_input'
  | 'model_not_available'
  | 'token_required_for_address'
  | 'version_conflict'
  | 'provider_auth_failed'
  | 'provider_unavailable'
  | 'unavailable'
  | 'rate_limited'
  | 'invalid_response'
  | 'failed'
  | 'network'
  | 'timeout'
  | 'cancelled'
  /** 保存请求可能已到达服务端但结果无法确认：必须重新读取，不能重试或标成功。 */
  | 'unknown_write'

export class ModelConnectionApiError extends Error {
  readonly kind: ModelConnectionErrorKind
  readonly status?: number

  constructor(kind: ModelConnectionErrorKind, status?: number) {
    super(kind)
    this.name = 'ModelConnectionApiError'
    this.kind = kind
    this.status = status
  }
}

export const MAX_BASE_URL_CHARS = 2048
export const MAX_TOKEN_CHARS = 4096
export const MAX_MODELS = 500
export const MAX_MODEL_ID_CHARS = 200

const CONTROL = /\p{Cc}/u
const SPACE = /\s/

/** 服务端回执的脱敏视图：只有布尔状态，没有令牌或其片段。 */
export interface ModelConnection {
  revision: number
  configured: boolean
  canManage: boolean
  baseUrl: string | null
  tokenConfigured: boolean
  defaultModel: string | null
}

export interface ModelList {
  revision: number
  models: string[]
}

function bad(): never {
  throw new ModelConnectionApiError('invalid_response')
}
function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
function exact(value: unknown, keys: readonly string[]): Record<string, unknown> {
  if (!isRecord(value)) return bad()
  const found = Object.keys(value)
  if (found.length !== keys.length || !keys.every((key) => found.includes(key))) return bad()
  return value
}
function revisionOf(value: unknown): number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : bad()
}
function flag(value: unknown): boolean {
  return typeof value === 'boolean' ? value : bad()
}

/** 模型 ID：非空、有界、首尾无空白、无控制字符。 */
export function isModelId(value: unknown): value is string {
  return (
    typeof value === 'string' &&
    value.length > 0 &&
    value.length <= MAX_MODEL_ID_CHARS &&
    value.trim() === value &&
    !CONTROL.test(value)
  )
}

/** 令牌：非空、有界、不含空白或控制字符。只做形状检查，真假由服务端裁决。 */
export function isApiToken(value: unknown): value is string {
  return (
    typeof value === 'string' &&
    value.length > 0 &&
    value.length <= MAX_TOKEN_CHARS &&
    !SPACE.test(value) &&
    !CONTROL.test(value)
  )
}

/**
 * 把输入规整成 https 基址（不含查询、片段、URL 内身份，去掉末尾斜杠）；不合规返回 null。
 * 只用于前端的“是否同一地址”判断与基本格式检查，服务端仍独立规范化并裁决目标是否获准。
 */
export function normalizeBaseUrl(input: string): string | null {
  const value = input.trim()
  if (value.length === 0 || value.length > MAX_BASE_URL_CHARS) return null
  if (SPACE.test(value) || CONTROL.test(value) || value.includes('?') || value.includes('#')) return null
  let url: URL
  try {
    url = new URL(value)
  } catch {
    return null
  }
  if (url.protocol !== 'https:' || url.hostname === '' || url.username !== '' || url.password !== '') return null
  return `${url.origin}${url.pathname.replace(/\/+$/, '')}`
}

export function sameBaseUrl(a: string | null, b: string | null): boolean {
  if (a === null || b === null) return false
  const left = normalizeBaseUrl(a)
  return left !== null && left === normalizeBaseUrl(b)
}

/** GET 回执与 PUT 回执共用：字段、布尔与默认模型必须前后一致。 */
export function parseModelConnection(value: unknown): ModelConnection {
  const r = exact(value, ['revision', 'configured', 'can_manage', 'base_url', 'token_configured', 'default_model'])
  const configured = flag(r.configured)
  const canManage = flag(r.can_manage)
  const tokenConfigured = flag(r.token_configured)
  const baseUrl =
    r.base_url === null
      ? null
      : typeof r.base_url === 'string' && r.base_url.length > 0 && r.base_url.length <= MAX_BASE_URL_CHARS && !CONTROL.test(r.base_url)
        ? r.base_url
        : bad()
  const defaultModel = r.default_model === null ? null : isModelId(r.default_model) ? r.default_model : bad()
  if (!configured && (tokenConfigured || defaultModel !== null)) return bad()
  if (configured && (!tokenConfigured || defaultModel === null)) return bad()
  // API 地址只向获准管理者提供。
  if (!canManage && baseUrl !== null) return bad()
  return { revision: revisionOf(r.revision), configured, canManage, baseUrl, tokenConfigured, defaultModel }
}

/** 模型列表：绑定请求时的版本；有界、无重复。 */
export function parseModelList(value: unknown, expectedRevision: number): ModelList {
  const r = exact(value, ['revision', 'models'])
  if (revisionOf(r.revision) !== expectedRevision) return bad()
  if (!Array.isArray(r.models) || r.models.length > MAX_MODELS) return bad()
  const models = r.models.map((model: unknown) => (isModelId(model) ? model : bad()))
  if (new Set(models).size !== models.length) return bad()
  return { revision: expectedRevision, models }
}

/** 保存回执：必须是已配置、版本前进、默认模型与请求一致的完整脱敏回执。 */
export function parseSaveReceipt(value: unknown, expected: { expectedRevision: number; defaultModel: string }): ModelConnection {
  const receipt = parseModelConnection(value)
  if (!receipt.configured || !receipt.canManage || !receipt.tokenConfigured) return bad()
  if (receipt.defaultModel !== expected.defaultModel || receipt.revision <= expected.expectedRevision) return bad()
  return receipt
}
