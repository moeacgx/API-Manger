// 安装设置与凭据元数据客户端。契约基准：43b8a8d 的 docs/installation-setup.md（只读）。
//
// - 同源 cookie、cache no-store、不带 Authorization；传输层沿用 http.ts 的会话代际：
//   401 取消同代际在途请求并通知会话层，403 只作为状态返回。
// - 错误只取响应体里固定的 status 码（白名单），不回显 JSON、候选、密码或服务端文本。
// - 写请求只发一次，不自动重发：网络失败、超时或响应不可解析时结果不确定，调用方应重新读取。
// - 密码与候选只作为本次调用的参数，进入请求体后不留在任何模块级状态。

import { sendProtected, TransportError } from './http'

export const ACCESS_BASE = '/api/v1/access'
export const DEFAULT_ACCESS_TIMEOUT_MS = 8000
// 凭据写入含事务外验证，等待更久；超时仍按“结果不确定”处理。
export const CREDENTIAL_WRITE_TIMEOUT_MS = 20000

export type SetupRole = 'administrator' | 'reader' | 'configurator' | 'approver'
export type SetupPermission = 'read' | 'configure' | 'approve_bind'
export type CredentialPurpose = 'upstream_admin' | 'model_test' | 'downstream_admin'

export const SETUP_ROLES: readonly SetupRole[] = ['administrator', 'reader', 'configurator', 'approver']
export const SETUP_PERMISSIONS: readonly SetupPermission[] = ['read', 'configure', 'approve_bind']
export const CREDENTIAL_PURPOSES: readonly CredentialPurpose[] = [
  'upstream_admin',
  'model_test',
  'downstream_admin',
]

/** 两个上游用途必须指定所属实例的目标；downstream_admin 不带目标。 */
export function purposeNeedsTarget(purpose: CredentialPurpose): boolean {
  return purpose !== 'downstream_admin'
}

export interface SetupUser { id: number; login: string; role: string; enabled: boolean; version: number }
/** stable_key 为 null：旧种子登记但未映射的实例，不能按名称补映射。 */
export interface SetupInstance {
  id: number
  stable_key: string | null
  display_name: string
  enabled: boolean
  version: number
}
export interface SetupTarget { id: number; instance_id: number; enabled: boolean; version: number }
/** target_id 为 null 的是实例级授权；capability 原样保留服务端给出的能力码。 */
export interface SetupGrant { user_id: number; instance_id: number; target_id: number | null; capability: string }
export interface SetupSnapshot {
  users: SetupUser[]
  instances: SetupInstance[]
  targets: SetupTarget[]
  grants: SetupGrant[]
}

export type SetupCommand =
  | { command: 'create_instance'; expected_version: 0; display_name: string }
  | { command: 'update_instance'; expected_version: number; instance_id: number; enabled: boolean }
  | { command: 'create_user'; expected_version: 0; login: string; password: string; role: SetupRole }
  | { command: 'update_user'; expected_version: number; user_id: number; role: SetupRole; enabled: boolean }
  | { command: 'reset_password'; expected_version: number; user_id: number; password: string }
  | {
      command: 'instance_grant'
      expected_version: number
      user_id: number
      instance_id: number
      permission: SetupPermission
      granted: boolean
    }
  | { command: 'create_target'; expected_version: number; instance_id: number }
  | { command: 'update_target'; expected_version: number; target_id: number; enabled: boolean }
  | {
      command: 'credential_grant'
      expected_version: number
      user_id: number
      instance_id: number
      target_id: number | null
      purpose: CredentialPurpose
      granted: boolean
    }

export interface SetupReceipt {
  operation_id: number
  object_kind: string
  object_id: number
  version: number
  stable_key: string | null
  target_id: number | null
}

export interface CredentialScope { instance_id: number; upstream_target_id: number | null }
export interface CredentialReference {
  id: number
  purpose: CredentialPurpose
  scope: CredentialScope
  version: number
}
export type CredentialSlotStatus = 'empty' | 'present' | 'revoked'
export type CredentialWriteStatus = 'validator_unconfigured' | 'enabled'
export interface CredentialMeta {
  status: CredentialSlotStatus
  reference: CredentialReference | null
  write_status: CredentialWriteStatus
}
export interface CredentialQuery { instance_id: number; target_id: number | null; purpose: CredentialPurpose }

export type CredentialCommand =
  | { command: 'create'; scope: CredentialScope; purpose: CredentialPurpose; expected_version: 0; candidate: string }
  | { command: 'rotate'; reference: CredentialReference; expected_version: number; candidate: string }
  | { command: 'revoke'; reference: CredentialReference; expected_version: number }

export interface CredentialReceipt { operation_id: number | null; reference: CredentialReference }

export type AccessErrorKind =
  | 'unauthorized'
  | 'forbidden'
  | 'invalid_request'
  | 'stale_version'
  | 'last_administrator'
  | 'conflict'
  | 'rejected'
  | 'rate_limited'
  | 'unproven'
  | 'unavailable'
  | 'timed_out'
  | 'failed'
  | 'network'
  | 'timeout'
  | 'invalid_response'
  | 'cancelled'

export class AccessApiError extends Error {
  readonly kind: AccessErrorKind
  readonly status?: number
  readonly operationId: number | null

  constructor(kind: AccessErrorKind, status?: number, operationId: number | null = null) {
    super(kind)
    this.name = 'AccessApiError'
    this.kind = kind
    this.status = status
    this.operationId = operationId
  }
}

/** 写请求失败后服务端结果不确定：必须重新读取状态，不能当作未执行。 */
export function isOutcomeUncertain(error: unknown): boolean {
  if (!(error instanceof AccessApiError)) return true
  return ['network', 'timeout', 'timed_out', 'unavailable', 'failed', 'invalid_response'].includes(error.kind)
}

export interface AccessRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

const isInt = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v) && v >= 0
const isRec = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v)

function parseJson(text: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    return null
  }
}

function kindFor(status: number, code: string | null): AccessErrorKind {
  if (status === 400) return 'invalid_request'
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  if (status === 409) {
    return code === 'last_administrator' ? 'last_administrator' : code === 'stale_version' ? 'stale_version' : 'conflict'
  }
  if (status === 422) return 'rejected'
  if (status === 429) return 'rate_limited'
  if (status === 503) return code === 'unproven' ? 'unproven' : 'unavailable'
  if (status === 504) return 'timed_out'
  return 'failed'
}

/** 只取固定的 status 码与操作号；其余正文一律丢弃。 */
function readFailure(text: string): { code: string | null; operationId: number | null } {
  const data = parseJson(text)
  if (!isRec(data)) return { code: null, operationId: null }
  const code = typeof data.status === 'string' && /^[a-z_]{1,32}$/.test(data.status) ? data.status : null
  return { code, operationId: isInt(data.operation_id) ? data.operation_id : null }
}

async function send(
  method: 'GET' | 'POST',
  path: string,
  body: unknown,
  options: AccessRequestOptions,
  defaultTimeout = DEFAULT_ACCESS_TIMEOUT_MS,
): Promise<{ status: number; text: string }> {
  let response: Awaited<ReturnType<typeof sendProtected>>
  try {
    response = await sendProtected(`${ACCESS_BASE}${path}`, {
      method,
      body,
      signal: options.signal,
      timeoutMs: options.timeoutMs ?? defaultTimeout,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError) throw new AccessApiError(error.failure)
    throw new AccessApiError('network')
  }
  if (!response.ok) {
    const { code, operationId } = readFailure(response.text)
    throw new AccessApiError(kindFor(response.status, code), response.status, operationId)
  }
  return { status: response.status, text: response.text }
}

function list<T>(value: unknown, read: (item: unknown) => T | null): T[] | null {
  if (!Array.isArray(value)) return null
  const out: T[] = []
  for (const item of value) {
    const parsed = read(item)
    if (parsed === null) return null
    out.push(parsed)
  }
  return out
}

function readUser(v: unknown): SetupUser | null {
  if (!isRec(v)) return null
  const { id, login, role, enabled, version } = v
  if (!isInt(id) || typeof login !== 'string' || !login || typeof role !== 'string') return null
  if (typeof enabled !== 'boolean' || !isInt(version)) return null
  return { id, login, role, enabled, version }
}

function readInstance(v: unknown): SetupInstance | null {
  if (!isRec(v)) return null
  const { id, stable_key, display_name, enabled, version } = v
  if (!isInt(id) || typeof display_name !== 'string' || typeof enabled !== 'boolean' || !isInt(version)) return null
  if (stable_key !== null && stable_key !== undefined && typeof stable_key !== 'string') return null
  return { id, stable_key: typeof stable_key === 'string' ? stable_key : null, display_name, enabled, version }
}

function readTarget(v: unknown): SetupTarget | null {
  if (!isRec(v)) return null
  const { id, instance_id, enabled, version } = v
  if (!isInt(id) || !isInt(instance_id) || typeof enabled !== 'boolean' || !isInt(version)) return null
  return { id, instance_id, enabled, version }
}

function readGrant(v: unknown): SetupGrant | null {
  if (!isRec(v)) return null
  const { user_id, instance_id, target_id, capability } = v
  if (!isInt(user_id) || !isInt(instance_id) || typeof capability !== 'string') return null
  if (target_id !== null && target_id !== undefined && !isInt(target_id)) return null
  return { user_id, instance_id, target_id: isInt(target_id) ? target_id : null, capability }
}

function invalid(status: number): AccessApiError {
  return new AccessApiError('invalid_response', status)
}

/** GET /access/setup：仅当前安装管理员可读。 */
export async function fetchSetup(options: AccessRequestOptions = {}): Promise<SetupSnapshot> {
  const { status, text } = await send('GET', '/setup', undefined, options)
  const data = parseJson(text)
  if (!isRec(data)) throw invalid(status)
  const users = list(data.users, readUser)
  const instances = list(data.instances, readInstance)
  const targets = list(data.targets, readTarget)
  const grants = list(data.grants, readGrant)
  if (!users || !instances || !targets || !grants) throw invalid(status)
  return { users, instances, targets, grants }
}

/** POST /access/setup/commands：请求体只含命令类型声明的字段；回执只取白名单字段。 */
export async function runSetupCommand(
  command: SetupCommand,
  options: AccessRequestOptions = {},
): Promise<SetupReceipt> {
  const { status, text } = await send('POST', '/setup/commands', command, options)
  const data = parseJson(text)
  if (!isRec(data) || data.status !== 'succeeded') throw invalid(status)
  const { operation_id, object_kind, object_id, version, stable_key, target_id } = data
  if (!isInt(operation_id) || typeof object_kind !== 'string' || !/^[a-z_]{1,32}$/.test(object_kind)) {
    throw invalid(status)
  }
  if (!isInt(object_id) || !isInt(version)) throw invalid(status)
  if (stable_key !== null && stable_key !== undefined && typeof stable_key !== 'string') throw invalid(status)
  if (target_id !== null && target_id !== undefined && !isInt(target_id)) throw invalid(status)
  return {
    operation_id,
    object_kind,
    object_id,
    version,
    stable_key: typeof stable_key === 'string' ? stable_key : null,
    target_id: isInt(target_id) ? target_id : null,
  }
}

function readReference(v: unknown): CredentialReference | null {
  if (!isRec(v) || !isRec(v.scope)) return null
  const { id, purpose, version } = v
  const { instance_id, upstream_target_id } = v.scope
  if (!isInt(id) || !isInt(version) || !isInt(instance_id)) return null
  if (!CREDENTIAL_PURPOSES.includes(purpose as CredentialPurpose)) return null
  if (upstream_target_id !== null && upstream_target_id !== undefined && !isInt(upstream_target_id)) return null
  return {
    id,
    purpose: purpose as CredentialPurpose,
    scope: { instance_id, upstream_target_id: isInt(upstream_target_id) ? upstream_target_id : null },
    version,
  }
}

/** GET /access/credentials：只返回元数据，不存在取回候选的接口。 */
export async function fetchCredential(
  query: CredentialQuery,
  options: AccessRequestOptions = {},
): Promise<CredentialMeta> {
  const params = new URLSearchParams({ instance_id: String(query.instance_id) })
  if (query.target_id !== null) params.set('target_id', String(query.target_id))
  params.set('purpose', query.purpose)
  const { status, text } = await send('GET', `/credentials?${params.toString()}`, undefined, options)
  const data = parseJson(text)
  if (!isRec(data)) throw invalid(status)
  const slot = data.status
  const writeStatus = data.write_status
  if (slot !== 'empty' && slot !== 'present' && slot !== 'revoked') throw invalid(status)
  if (writeStatus !== 'validator_unconfigured' && writeStatus !== 'enabled') throw invalid(status)
  const reference = data.reference === null || data.reference === undefined ? null : readReference(data.reference)
  if (data.reference !== null && data.reference !== undefined && reference === null) throw invalid(status)
  return { status: slot, reference, write_status: writeStatus }
}

function credentialBody(command: CredentialCommand): Record<string, unknown> {
  if (command.command === 'create') {
    const scope: Record<string, number> = { instance_id: command.scope.instance_id }
    if (command.scope.upstream_target_id !== null) scope.upstream_target_id = command.scope.upstream_target_id
    return {
      command: 'create',
      scope,
      purpose: command.purpose,
      expected_version: command.expected_version,
      candidate: command.candidate,
    }
  }
  if (command.command === 'rotate') {
    return {
      command: 'rotate',
      reference: command.reference,
      expected_version: command.expected_version,
      candidate: command.candidate,
    }
  }
  return { command: 'revoke', reference: command.reference, expected_version: command.expected_version }
}

/** POST /access/credentials：候选只存在于本次请求体里；成功只取白名单的操作号与新引用。 */
export async function writeCredential(
  command: CredentialCommand,
  options: AccessRequestOptions = {},
): Promise<CredentialReceipt> {
  const { status, text } = await send(
    'POST',
    '/credentials',
    credentialBody(command),
    options,
    CREDENTIAL_WRITE_TIMEOUT_MS,
  )
  const data = parseJson(text)
  if (!isRec(data) || data.status !== 'succeeded') throw invalid(status)
  const reference = readReference(data.reference)
  if (!reference) throw invalid(status)
  return { operation_id: isInt(data.operation_id) ? data.operation_id : null, reference }
}

/** 供组合式函数注入的设置接口集合；测试用同样形状的桩替换。 */
export interface AccessApi {
  fetchSetup: typeof fetchSetup
  runSetupCommand: typeof runSetupCommand
  fetchCredential: typeof fetchCredential
  writeCredential: typeof writeCredential
}

export const accessApi: AccessApi = { fetchSetup, runSetupCommand, fetchCredential, writeCredential }
