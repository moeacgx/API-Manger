// 站点 API 连接的同源客户端（#172）。
//
// 合同：站点编辑弹窗的「API 连接」页签，同源前缀
// /api/v1/catalog/sites/{site_id}/api-connection。
//
// 约定：
// - 只走 GET、POST /test 与 PUT 根路径；Cookie 由浏览器随同源请求携带，
//   客户端不读取、不存储、不回显任何凭据（传输层见 http.ts）。
// - 业务错误统一是 { "error": { "code": "...", "message": "固定短文案" } }；
//   这里只认合同列出的业务码，未知码按状态码回退，从不把服务端原文带进界面。
// - 回执逐字段校验：站点、方式、地址、版本或证明只要对不上，就是
//   invalid_response，调用方不得把它当成保存成功。
// - 请求不合格时在本地拒绝，不发请求；也绝不自动重试或改接入方式。

import { CATALOG_BASE, DEFAULT_CATALOG_TIMEOUT_MS, type CatalogRequestOptions } from '@/api/catalog'
import { readErrorCode, sendProtected, TransportError } from './http'

export type ConnectionMethod = 'account' | 'authorized' | 'key'
export type ConnectionPlatform = 'sub2api' | 'new_api' | 'openai_compatible'
export type ConnectionAvailability = 'available' | 'unconfigured'
export type AccountField = 'username' | 'user_id'

export type SiteConnectionErrorKind =
  | 'invalid_input'
  | 'unauthorized'
  | 'forbidden'
  | 'not_found'
  | 'version_conflict'
  | 'test_required'
  | 'upstream_verification_required'
  | 'credential_rejected'
  | 'connection_unverified'
  | 'connection_unavailable'
  | 'network'
  | 'timeout'
  | 'cancelled'
  | 'invalid_response'
  | 'failed'

export class SiteConnectionApiError extends Error {
  readonly kind: SiteConnectionErrorKind
  readonly status?: number

  constructor(kind: SiteConnectionErrorKind, status?: number) {
    // 消息只保留固定 kind：服务端原文、账号与凭据都不进入错误对象。
    super(kind)
    this.name = 'SiteConnectionApiError'
    this.kind = kind
    this.status = status
  }
}

export interface SiteConnectionMethod {
  kind: ConnectionMethod
  account_field: AccountField | null
}

export interface SiteConnectionRecord {
  api_base_url: string
  method: ConnectionMethod
  verified_at: string
}

/** GET / PUT 成功都是同一个 DTO。version 为 0 表示没有已保存连接。 */
export interface SiteConnection {
  site_id: string
  account_id?: string | null
  version: number
  platform: ConnectionPlatform | null
  availability: ConnectionAvailability
  methods: SiteConnectionMethod[]
  connection: SiteConnectionRecord | null
}

export interface SiteConnectionDraft {
  account_id?: string | null
  expected_version: number
  api_base_url: string
  method: ConnectionMethod
  /** 随 capabilities 指明的账号/用户 ID；无需时为 null。 */
  account: string | null
  /** 本次填入的凭据；绝不复用旧连接凭据。 */
  secret: string
}

export interface SaveSiteConnectionInput extends SiteConnectionDraft {
  /** 短时不透明服务端校验回执；只保存在前端内存里。 */
  proof: string
}

export interface SiteConnectionTestReceipt {
  site_id: string
  account_id?: string | null
  version: number
  api_base_url: string
  method: ConnectionMethod
  proof: string
  expires_at: string
}

export interface SiteConnectionRequestOptions extends CatalogRequestOptions {
  accountId?: string | null
}

const METHODS: readonly ConnectionMethod[] = ['account', 'authorized', 'key']
const ACCOUNT_FIELDS: readonly AccountField[] = ['username', 'user_id']
const PLATFORMS: readonly ConnectionPlatform[] = ['sub2api', 'new_api', 'openai_compatible']
const AVAILABILITIES: readonly ConnectionAvailability[] = ['available', 'unconfigured']

const BUSINESS_CODES = new Set<SiteConnectionErrorKind>([
  'version_conflict',
  'test_required',
  'upstream_verification_required',
  'credential_rejected',
  'connection_unverified',
])

/** 与后端 normalize_base / Draft::validate 共用的 UTF-8 字节合同。 */
export const CONNECTION_ADDRESS_MAX_BYTES = 300
export const CONNECTION_SECRET_MAX_BYTES = 2048
export const CONNECTION_ACCOUNT_MAX_BYTES = 254

const utf8 = new TextEncoder()
const byteLength = (value: string): number => utf8.encode(value).length
// Rust str::trim 使用 Unicode White_Space，与 JavaScript trim 的字符集有差异。
/** Rust `str::trim` 同款 Unicode White_Space 集合；不包含 JS trim 的 U+FEFF。 */
export const trimConnectionWhitespace = (value: string): string =>
  value.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '')

export function isConnectionMethod(value: unknown): value is ConnectionMethod {
  return typeof value === 'string' && (METHODS as readonly string[]).includes(value)
}

function isAccountField(value: unknown): value is AccountField {
  return typeof value === 'string' && (ACCOUNT_FIELDS as readonly string[]).includes(value)
}

function isPlatform(value: unknown): value is ConnectionPlatform {
  return typeof value === 'string' && (PLATFORMS as readonly string[]).includes(value)
}

function isAvailability(value: unknown): value is ConnectionAvailability {
  return typeof value === 'string' && (AVAILABILITIES as readonly string[]).includes(value)
}

function isVersion(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/**
 * 与后端 normalize_base 对齐：只接受 HTTPS 公网域名、443 与受限路径。
 * DNS 公网地址与站点许可仍由后端检查；保留原始地址供回执等价性校验。
 */
export function normalizeConnectionAddress(
  raw: string,
): { ok: true; value: string } | { ok: false; message: string } {
  const value = raw
  if (!value) return { ok: false, message: '请填写 API 地址。' }
  if (byteLength(value) > CONNECTION_ADDRESS_MAX_BYTES) {
    return { ok: false, message: 'API 地址不能超过 300 个 UTF-8 字节。' }
  }
  let url: URL
  try {
    url = new URL(value)
  } catch {
    return {
      ok: false,
      message: 'API 地址必须是完整的 HTTPS 地址，例如 https://api.example.com。',
    }
  }
  if (url.protocol !== 'https:') {
    return { ok: false, message: 'API 地址必须以 https:// 开头。' }
  }
  const authorityAndPath = value.split('://')[1]
  const slash = authorityAndPath?.indexOf('/') ?? -1
  const authority = slash < 0 ? authorityAndPath : authorityAndPath?.slice(0, slash)
  const path = slash < 0 ? '' : authorityAndPath?.slice(slash + 1) ?? ''
  if (!authority || authority.includes('@')) {
    return { ok: false, message: 'API 地址不能包含用户名或密码。' }
  }
  if (/[?#]/.test(value)) {
    return { ok: false, message: 'API 地址不能包含查询参数或片段。' }
  }
  if (/[\u0000-\u0020\u007f\\%]/.test(value)) {
    return { ok: false, message: 'API 地址不能包含空白、控制字符、反斜杠或百分号。' }
  }
  const segments = path.endsWith('/') ? path.slice(0, -1) : path
  if (path.endsWith('//') || path.startsWith('/') || (segments !== '' && segments.split('/').some(
    (segment) => segment === '.' || segment === '..' || !/^[A-Za-z0-9._~-]+$/.test(segment),
  ))) {
    return { ok: false, message: 'API 地址路径只能包含字母、数字、-._~，不能包含空段或相对路径。' }
  }
  const host = url.hostname
  if (url.port || host.length > 253 || !host.includes('.') || /^\d+(?:\.\d+)*$/.test(host) ||
    host.split('.').some((label) => label.length > 63 || !/^[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?$/.test(label)) ||
    /\.(?:localhost|local|internal|invalid|test|example|onion)$/.test(host)) {
    return { ok: false, message: 'API 地址必须使用公网域名和 HTTPS 默认端口 443。' }
  }
  if (segments) url.pathname = `/${segments}`
  if (byteLength(url.href) > CONNECTION_ADDRESS_MAX_BYTES) {
    return { ok: false, message: 'API 地址归一化后不能超过 300 个 UTF-8 字节。' }
  }
  return { ok: true, value }
}

/** 仅允许后端支持的主机大小写、443 默认端口和单个尾斜杠规范化。 */
function connectionAddressesEquivalent(left: string, right: string): boolean {
  const normalized = (raw: string): string | null => {
    if (!normalizeConnectionAddress(raw).ok) return null
    const url = new URL(raw)
    const path = url.pathname === '/' ? '/' : url.pathname.replace(/\/$/, '')
    return `${url.origin}${path}`
  }
  const address = normalized(left)
  return address !== null && address === normalized(right)
}

/** 客户端请求与界面门禁使用同一份账号、凭据校验。 */
export function connectionCredentialProblem(
  method: ConnectionMethod, account: string | null, secret: string,
): string | null {
  if (byteLength(secret) > CONNECTION_SECRET_MAX_BYTES || /\p{Cc}/u.test(secret)) {
    return '凭据不能超过 2048 个 UTF-8 字节，且不能包含控制字符。'
  }
  if (trimConnectionWhitespace(secret) === '') return '凭据不能为空。'
  if (method === 'account' && (account === null || trimConnectionWhitespace(account) === '' ||
    byteLength(account) > CONNECTION_ACCOUNT_MAX_BYTES || /\p{Cc}/u.test(account) || trimConnectionWhitespace(account) !== account)) {
    return '账号不能超过 254 个 UTF-8 字节，且不能包含控制字符或首尾空白。'
  }
  if (method === 'authorized' && (account === null || !/^[1-9][0-9]{0,18}$/.test(account) ||
    BigInt(account) > 9223372036854775807n)) {
    return '用户 ID 必须是正 i64 范围内的标准十进制整数，不能带前导零或符号。'
  }
  if (method === 'key' && (account !== null || !/^[\x21-\x7e]+$/.test(secret))) {
    return 'API Key 必须只包含 ASCII 可见字符，且不能附带账号。'
  }
  return null
}

export function siteConnectionPath(siteId: string): string {
  return `${CATALOG_BASE}/sites/${encodeURIComponent(siteId)}/api-connection`
}

function scopedConnectionPath(siteId: string, accountId?: string | null): string {
  const path = siteConnectionPath(siteId)
  return accountId ? `${path}?account_id=${encodeURIComponent(accountId)}` : path
}

export function siteConnectionTestPath(siteId: string): string {
  return `${siteConnectionPath(siteId)}/test`
}

function invalidResponse(status?: number): SiteConnectionApiError {
  return new SiteConnectionApiError('invalid_response', status)
}

function kindForResponse(status: number, code: string | undefined): SiteConnectionErrorKind {
  if (code !== undefined && BUSINESS_CODES.has(code as SiteConnectionErrorKind)) {
    return code as SiteConnectionErrorKind
  }
  switch (status) {
    case 400:
      return 'invalid_input'
    case 401:
      return 'unauthorized'
    case 403:
      return 'forbidden'
    case 404:
      return 'not_found'
    case 409:
      // 409 在合同里只会是版本冲突或需要重测；缺码时按冲突处理。
      return 'version_conflict'
    case 503:
      return 'connection_unavailable'
    default:
      return 'failed'
  }
}

interface RawReply {
  status: number
  ok: boolean
  text: string
}

async function requestRaw(
  path: string,
  options: CatalogRequestOptions & {
    method?: 'GET' | 'POST' | 'PUT'
    body?: unknown
  },
): Promise<RawReply> {
  let response
  try {
    response = await sendProtected(path, {
      method: options.method,
      body: options.body,
      signal: options.signal,
      timeoutMs: options.timeoutMs ?? DEFAULT_CATALOG_TIMEOUT_MS,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError) throw new SiteConnectionApiError(error.failure)
    throw new SiteConnectionApiError('network')
  }

  if (!response.ok) {
    // 只读合同业务码；服务端 message 与其它字段一律不进入界面。
    throw new SiteConnectionApiError(
      kindForResponse(response.status, readErrorCode(response.text)),
      response.status,
    )
  }
  return { status: response.status, ok: response.ok, text: response.text }
}

function parseJson(reply: RawReply): unknown {
  if (reply.status !== 200 || reply.text === '') throw invalidResponse(reply.status)
  try {
    return JSON.parse(reply.text)
  } catch {
    throw invalidResponse(reply.status)
  }
}

function assertSiteId(siteId: string): void {
  if (typeof siteId !== 'string' || siteId === '') {
    throw new SiteConnectionApiError('invalid_input')
  }
}

/** 严格解码 GET / PUT 回执；任何一项不符都按 invalid_response。 */
export function parseSiteConnection(raw: unknown, siteId: string): SiteConnection {
  if (!isRecord(raw) || raw.site_id !== siteId) throw invalidResponse(200)
  if (raw.account_id != null && (typeof raw.account_id !== 'string' || raw.account_id === '')) throw invalidResponse(200)
  if (!isVersion(raw.version)) throw invalidResponse(200)
  if (raw.platform !== null && !isPlatform(raw.platform)) throw invalidResponse(200)
  if (!isAvailability(raw.availability)) throw invalidResponse(200)
  if (!Array.isArray(raw.methods)) throw invalidResponse(200)

  const seen = new Set<string>()
  const methods: SiteConnectionMethod[] = []
  for (const entry of raw.methods) {
    if (!isRecord(entry) || !isConnectionMethod(entry.kind)) throw invalidResponse(200)
    const field = entry.account_field
    if (field !== null && !isAccountField(field)) throw invalidResponse(200)
    // 同一方式只展示一次，避免界面出现重复选项。
    if (seen.has(entry.kind)) continue
    seen.add(entry.kind)
    methods.push({ kind: entry.kind, account_field: field })
  }

  let connection: SiteConnectionRecord | null = null
  if (raw.connection !== null) {
    if (!isRecord(raw.connection)) throw invalidResponse(200)
    const { api_base_url: address, method, verified_at: verifiedAt } = raw.connection
    if (typeof address !== 'string' || address === '') throw invalidResponse(200)
    if (!isConnectionMethod(method)) throw invalidResponse(200)
    if (typeof verifiedAt !== 'string' || verifiedAt === '') throw invalidResponse(200)
    connection = { api_base_url: address, method, verified_at: verifiedAt }
  }

  return {
    site_id: siteId,
    account_id: (raw.account_id ?? null) as string | null,
    version: raw.version,
    platform: raw.platform,
    availability: raw.availability,
    methods,
    connection,
  }
}

/** 草稿在离开浏览器之前先做形状校验；不合格就不发请求。 */
export function buildConnectionDraft(input: SiteConnectionDraft): SiteConnectionDraft {
  if (!isVersion(input.expected_version) || input.expected_version === Number.MAX_SAFE_INTEGER) {
    throw new SiteConnectionApiError('invalid_input')
  }
  if (!isConnectionMethod(input.method)) throw new SiteConnectionApiError('invalid_input')
  const address = normalizeConnectionAddress(input.api_base_url ?? '')
  if (!address.ok) throw new SiteConnectionApiError('invalid_input')
  if (input.account !== null && typeof input.account !== 'string') {
    throw new SiteConnectionApiError('invalid_input')
  }
  if (input.account_id != null && (typeof input.account_id !== 'string' || input.account_id === '' || input.account_id.length > 200)) {
    throw new SiteConnectionApiError('invalid_input')
  }
  if (typeof input.secret !== 'string' || connectionCredentialProblem(input.method, input.account, input.secret)) {
    throw new SiteConnectionApiError('invalid_input')
  }
  return {
    account_id: input.account_id ?? null,
    expected_version: input.expected_version,
    api_base_url: address.value,
    method: input.method,
    account: input.account,
    secret: input.secret,
  }
}

/** 测试回执必须仍属于这次站点、方式、旧版本，并且地址已规范化。 */
export function parseTestReceipt(
  raw: unknown,
  expected: { siteId: string; draft: SiteConnectionDraft },
): SiteConnectionTestReceipt {
  if (!isRecord(raw) || raw.site_id !== expected.siteId) throw invalidResponse(200)
  if ((raw.account_id ?? null) !== (expected.draft.account_id ?? null)) throw invalidResponse(200)
  if (raw.version !== expected.draft.expected_version) throw invalidResponse(200)
  if (raw.method !== expected.draft.method) throw invalidResponse(200)
  if (typeof raw.proof !== 'string' || raw.proof === '') throw invalidResponse(200)
  if (typeof raw.expires_at !== 'string' || raw.expires_at === '') throw invalidResponse(200)
  if (!Number.isFinite(Date.parse(raw.expires_at))) throw invalidResponse(200)

  const address = normalizeConnectionAddress(typeof raw.api_base_url === 'string' ? raw.api_base_url : '')
  if (!address.ok || !connectionAddressesEquivalent(address.value, expected.draft.api_base_url)) {
    throw invalidResponse(200)
  }

  return {
    site_id: expected.siteId,
    account_id: (raw.account_id ?? null) as string | null,
    version: raw.version,
    api_base_url: address.value,
    method: expected.draft.method,
    proof: raw.proof,
    expires_at: raw.expires_at,
  }
}

/**
 * 保存成功严格比较：站点、方式、地址、旧版本加一，以及回执里的已保存配置
 * 必须正是这次测试的那一条。任何一项不符都不能宣称保存成功。
 */
export function parseSavedConnection(
  raw: unknown,
  expected: { siteId: string; submitted: SiteConnectionDraft },
): SiteConnection {
  const parsed = parseSiteConnection(raw, expected.siteId)
  if (parsed.account_id !== (expected.submitted.account_id ?? null)) throw invalidResponse(200)
  if (parsed.version !== expected.submitted.expected_version + 1) throw invalidResponse(200)
  if (!parsed.connection) throw invalidResponse(200)
  if (parsed.connection.api_base_url !== expected.submitted.api_base_url) {
    throw invalidResponse(200)
  }
  if (parsed.connection.method !== expected.submitted.method) throw invalidResponse(200)
  return parsed
}

// 三个入口都是 async：本地校验的拒绝与传输失败一样以 rejected promise 返回，
// 调用方永远不需要同时处理同步抛出与异步失败。
export async function fetchSiteConnection(
  siteId: string,
  options: SiteConnectionRequestOptions = {},
): Promise<SiteConnection> {
  assertSiteId(siteId)
  const reply = await requestRaw(scopedConnectionPath(siteId, options.accountId), { method: 'GET', ...options })
  const parsed = parseSiteConnection(parseJson(reply), siteId)
  if (parsed.account_id !== (options.accountId ?? null)) throw invalidResponse(200)
  return parsed
}

export async function testSiteConnection(
  siteId: string,
  draft: SiteConnectionDraft,
  options: SiteConnectionRequestOptions = {},
): Promise<SiteConnectionTestReceipt> {
  assertSiteId(siteId)
  const body = buildConnectionDraft(draft)
  if ((options.accountId ?? null) !== (body.account_id ?? null)) throw new SiteConnectionApiError('invalid_input')
  const testPath = siteConnectionTestPath(siteId)
  const reply = await requestRaw(options.accountId ? `${testPath}?account_id=${encodeURIComponent(options.accountId)}` : testPath, {
    method: 'POST',
    body,
    ...options,
  })
  return parseTestReceipt(parseJson(reply), { siteId, draft: body })
}

export async function saveSiteConnection(
  siteId: string,
  input: SaveSiteConnectionInput,
  options: SiteConnectionRequestOptions = {},
): Promise<SiteConnection> {
  assertSiteId(siteId)
  const body = buildConnectionDraft(input)
  if ((options.accountId ?? null) !== (body.account_id ?? null)) throw new SiteConnectionApiError('invalid_input')
  if (typeof input.proof !== 'string' || input.proof === '') {
    throw new SiteConnectionApiError('invalid_input')
  }
  const submitted: SaveSiteConnectionInput = { ...body, proof: input.proof }
  const reply = await requestRaw(scopedConnectionPath(siteId, submitted.account_id), {
    method: 'PUT',
    body: submitted,
    ...options,
  })
  return parseSavedConnection(parseJson(reply), { siteId, submitted: body })
}

/** 供组合式函数注入；测试用同形状的桩替换。 */
export interface SiteConnectionApi {
  fetchConnection: typeof fetchSiteConnection
  testConnection: typeof testSiteConnection
  saveConnection: typeof saveSiteConnection
}

export const siteConnectionApi: SiteConnectionApi = {
  fetchConnection: fetchSiteConnection,
  testConnection: testSiteConnection,
  saveConnection: saveSiteConnection,
}
