// 运营首页只读客户端：同源 GET /api/v1/operations/home。
// 契约：docs/operations-finance.md「运营首页权威只读切片」与 crates/catalog/src/publication.rs。
//
// 约定：
// - 身份只来自同源 HttpOnly 会话 cookie；请求不带 Authorization，不读取、不存储凭据。
// - 范围只有 category_key 与 model_key 两个精确键，来自已授权目录线路的显式选择；
//   不接受别名、排名、实例或币种。本地校验与后端 query_scope 一致，不合规时不发请求。
// - 401 结束当前会话代际；403 保留会话，由调用方清除已拒绝的数据；500/503 是可重试的不可用。
// - 响应逐项校验并绑定到所请求的范围，不符即 invalid_response，不显示任何值。
// - recent_listing available：严格白名单解析，绑定请求范围和顶层 as_of；任何字段不合规时整体
//   丢弃并返回 { state: 'invalid' }，不显示其中的任何条目或金额。旧的 unavailable 和未知形态保持安全。

import { CatalogApiError, fetchLines, type CatalogRequestOptions } from './catalog'
import { sendProtected, TransportError } from './http'

export const OPERATIONS_BASE = '/api/v1/operations'
export const DEFAULT_OPERATIONS_TIMEOUT_MS = 10000
/** 目录线路接口单页上限（后端 1..=100）。 */
export const CHOICE_PAGE_LIMIT = 100
export const MAX_PENDING_ITEMS = 50
export const MAX_SAVED_SCAN = 200
export const MAX_RECENT_ITEMS = 20
export const RECENT_SCOPE_LIMIT = 200
const RECENT_WINDOW_MS = 30 * 24 * 3600 * 1000
const MAX_RESPONSE_CHARS = 262144

export type OperationsErrorKind =
  | 'unauthorized'
  | 'forbidden'
  | 'invalid'
  | 'unavailable'
  | 'failed'
  | 'invalid_response'
  | 'network'
  | 'timeout'
  | 'cancelled'

export class OperationsApiError extends Error {
  readonly kind: OperationsErrorKind
  readonly status?: number

  constructor(kind: OperationsErrorKind, status?: number) {
    super(kind)
    this.name = 'OperationsApiError'
    this.kind = kind
    this.status = status
  }
}

export type OperationsRequestOptions = CatalogRequestOptions

export interface OperationsScope {
  category_key: string
  model_key: string
}

export type PendingState = 'ready_to_review' | 'forbidden' | 'unavailable'

export interface PendingJob {
  job_id: string
  rule_id: string
  rule_version: number
  instance_id: number
  line_id: string
  state: 'ready_to_review'
  provenance: 'simulated_rule_preflight'
}

/** 有界扫描的待复核列表：不是全局待办数量，items.length 不是总数。 */
export interface PendingApprovals {
  state: PendingState
  items: PendingJob[]
  scanned: number
  truncated: boolean
  omitted: number
  reason: string | null
}

export interface ComparablePrice {
  site_id: string
  group_id: string
  line_id: string
  quote_id: string
  effective_multiplier: string
  checked_at: string
}

export interface SavedSiteGroups {
  category_key: string
  model_key: string
  currency: 'CNY'
  billing_unit: 'token_reference'
  as_of: string
  scanned: number
  comparable: number
  excluded: number
  truncated: boolean
  scope_complete: boolean
  minimum_comparable: ComparablePrice | null
}

export type RecentListing =
  | { state: 'unavailable'; reason: string; provenance: string; historic_coverage: string }
  | { state: 'available'; category_key: string; model_key: string; as_of: string; window_start: string; window_end: string; scope_complete: boolean; truncated: boolean; scanned: number; authorized_sources: number; without_window_proof: number; historic_coverage: 'unknown'; items: PublicationItem[] }
  | { state: 'invalid' }
  | { state: 'unsupported' }

export type PublicationClassification = 'first_publication' | 'verified_publication' | 'relist'

export interface PublicationItem {
  site_id: string
  group_id: string
  event_id: string
  source: string
  classification: PublicationClassification
  occurred_at: string
  recorded_at: string
  generation: number
  predecessor: string | null
  evidence_digest: string
  currently_available: boolean
}

export interface OperationsHome {
  as_of: string
  pending_approvals: PendingApprovals
  saved_site_groups: SavedSiteGroups
  recent_listing: RecentListing
}

const CATEGORY_KEY = /^[a-z][a-z0-9_]{0,63}$/
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/
const DECIMAL = /^\d{1,28}(\.\d{1,28})?$/

/** 与后端 query_scope 相同：用途是稳定键，模型键 1..=200 字节且不含控制字符。 */
export function isValidScope(category: string, model: string): boolean {
  return (
    CATEGORY_KEY.test(category) &&
    model.length > 0 &&
    new TextEncoder().encode(model).length <= 200 &&
    !CONTROL.test(model)
  )
}

function bad(status?: number): never {
  throw new OperationsApiError('invalid_response', status)
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function rec(value: unknown): Record<string, unknown> {
  if (!isRecord(value)) bad()
  return value
}

function count(value: unknown, max = Number.MAX_SAFE_INTEGER): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0 || value > max) bad()
  return value
}

function flag(value: unknown): boolean {
  if (typeof value !== 'boolean') bad()
  return value
}

function text(value: unknown, max = 300): string {
  if (typeof value !== 'string' || value.length === 0 || value.length > max) bad()
  return value
}

function instant(value: unknown): string {
  const parsed = text(value, 64)
  if (Number.isNaN(Date.parse(parsed))) bad()
  return parsed
}

function fixed<T extends string>(value: unknown, expected: T): T {
  if (value !== expected) bad()
  return expected
}

function parseJob(value: unknown): PendingJob {
  const r = rec(value)
  return {
    job_id: text(r.job_id),
    rule_id: text(r.rule_id),
    rule_version: count(r.rule_version),
    instance_id: count(r.instance_id),
    line_id: text(r.line_id),
    state: fixed(r.state, 'ready_to_review'),
    provenance: fixed(r.provenance, 'simulated_rule_preflight'),
  }
}

const PENDING_STATES: readonly PendingState[] = ['ready_to_review', 'forbidden', 'unavailable']

function parsePending(value: unknown): PendingApprovals {
  const r = rec(value)
  const state = PENDING_STATES.find((candidate) => candidate === r.state)
  if (state === undefined) bad()
  if (!Array.isArray(r.items) || r.items.length > MAX_PENDING_ITEMS) bad()
  const items = r.items.map(parseJob)
  const scanned = count(r.scanned, MAX_PENDING_ITEMS)
  const omitted = count(r.omitted, MAX_PENDING_ITEMS)
  const truncated = flag(r.truncated)
  const reason = r.reason === null ? null : text(r.reason, 128)
  if (new Set(items.map((item) => item.job_id)).size !== items.length) bad()
  if (items.length + omitted > scanned) bad()
  // 无权限或预检越界时没有扫描，也不会有条目。
  if (state !== 'ready_to_review' && (items.length > 0 || scanned > 0 || truncated)) bad()
  return { state, items, scanned, truncated, omitted, reason }
}

function parsePrice(value: unknown): ComparablePrice {
  const r = rec(value)
  const multiplier = text(r.effective_multiplier, 64)
  if (!DECIMAL.test(multiplier)) bad()
  return {
    site_id: text(r.site_id),
    group_id: text(r.group_id),
    line_id: text(r.line_id),
    quote_id: text(r.quote_id),
    effective_multiplier: multiplier,
    checked_at: instant(r.checked_at),
  }
}

function parseSaved(value: unknown, scope: OperationsScope): SavedSiteGroups {
  const r = rec(value)
  fixed(r.source, 'catalog_current_quotes')
  fixed(r.selection, 'groups_under_saved_sites')
  const currency = fixed(r.currency, 'CNY')
  const billingUnit = fixed(r.billing_unit, 'token_reference')
  if (r.category_key !== scope.category_key || r.model_key !== scope.model_key) bad()
  const scanned = count(r.scanned, MAX_SAVED_SCAN)
  const comparable = count(r.comparable, MAX_SAVED_SCAN)
  const excluded = count(r.excluded, MAX_SAVED_SCAN)
  const truncated = flag(r.truncated)
  const complete = flag(r.scope_complete)
  if (comparable + excluded !== scanned || complete === truncated) bad()
  const minimum = r.minimum_comparable === null ? null : parsePrice(r.minimum_comparable)
  // 截断或没有可比报价时不得声称最低价；完整范围内有可比报价就必须给出最低价。
  if (minimum !== null && (!complete || comparable === 0)) bad()
  if (minimum === null && complete && comparable > 0) bad()
  return {
    category_key: scope.category_key,
    model_key: scope.model_key,
    currency,
    billing_unit: billingUnit,
    as_of: instant(r.as_of),
    scanned,
    comparable,
    excluded,
    truncated,
    scope_complete: complete,
    minimum_comparable: minimum,
  }
}

const DIGEST_RE = /^[0-9a-f]{64}$/
// RFC 3339 structure check only — calendar ranges validated in parseRFC3339.
const RFC3339_SHAPE = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?(Z|([+-])(\d{2}):(\d{2}))$/
const CLASSIFICATIONS: readonly PublicationClassification[] = [
  'first_publication',
  'verified_publication',
  'relist',
]

/** Parse a strict RFC 3339 datetime to [wholeMs, subMs] where subMs is nanoseconds-within-ms (0–999999999).
 *  Returns null if the string is structurally invalid OR has impossible calendar values.
 *  Does NOT normalise: 2026-02-30 and 28:00 both return null.
 *  Servers using chrono serialize up to microseconds; the subMs field preserves that precision. */
function parseRFC3339(s: string): [number, number] | null {
  const m = s.match(RFC3339_SHAPE)
  if (!m) return null
  const yr = +m[1]!, mo = +m[2]!, dy = +m[3]!, hh = +m[4]!, mi = +m[5]!, ss = +m[6]!
  if (mo < 1 || mo > 12 || dy < 1 || hh > 23 || mi > 59 || ss > 59) return null
  const leap = yr % 4 === 0 && (yr % 100 !== 0 || yr % 400 === 0)
  const dim = [0, 31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
  if (dy > dim[mo]!) return null
  let offsetMs = 0
  if (m[8] !== 'Z') {
    const oh = +m[10]!, om = +m[11]!, sign = m[9] === '+' ? 1 : -1
    if (oh > 23 || om > 59) return null
    offsetMs = sign * (oh * 60 + om) * 60000
  }
  const wholeMs = Date.UTC(yr, mo - 1, dy, hh, mi, ss) - offsetMs
  if (Number.isNaN(wholeMs)) return null
  const frac = m[7] ?? ''
  // First 3 digits are milliseconds (already in wholeMs via Date.UTC — they are NOT, Date.UTC takes only H/M/S).
  // We add ms fraction ourselves.
  const ms3 = frac.length > 0 ? parseInt(frac.slice(0, 3).padEnd(3, '0'), 10) : 0
  const subMs = frac.length > 3 ? parseInt(frac.slice(3).padEnd(9, '0').slice(0, 9), 10) : 0
  return [wholeMs + ms3, subMs]
}

/** Compare two [ms, subMs] timestamps. Returns negative / 0 / positive. */
function cmpTs(a: [number, number], b: [number, number]): number {
  return a[0] !== b[0] ? a[0] - b[0] : a[1] - b[1]
}

function parseAvailableRecent(value: Record<string, unknown>, scope: OperationsScope, homeAsOf: string): RecentListing {
  try {
    // Scope binding: category_key, model_key, and as_of must match the home-level values exactly.
    if (value.category_key !== scope.category_key || value.model_key !== scope.model_key) return { state: 'invalid' }
    if (value.as_of !== homeAsOf) return { state: 'invalid' }
    const asOf = homeAsOf
    if (value.provenance !== 'verified_publication_ledger') return { state: 'invalid' }
    if (value.historic_coverage !== 'unknown') return { state: 'invalid' }
    if (value.selection !== 'groups_under_saved_sites') return { state: 'invalid' }
    if (value.reason !== null && value.reason !== undefined) return { state: 'invalid' }
    if (value.limit !== 20) return { state: 'invalid' }
    if (value.scope_limit !== RECENT_SCOPE_LIMIT) return { state: 'invalid' }

    // Window: windowEnd must equal homeAsOf; windowStart must be exactly
    // 30 days before asOf at full nanosecond precision (ms + subMs).
    const asOfTs = parseRFC3339(asOf)
    if (!asOfTs) return { state: 'invalid' }
    const windowEnd = typeof value.window_end === 'string' ? value.window_end : null
    const windowStart = typeof value.window_start === 'string' ? value.window_start : null
    if (!windowEnd || !windowStart) return { state: 'invalid' }
    if (windowEnd !== asOf) return { state: 'invalid' }
    const windowEndTs = parseRFC3339(windowEnd)
    const windowStartTs = parseRFC3339(windowStart)
    if (!windowEndTs || !windowStartTs) return { state: 'invalid' }
    // 30 days in ms; the window preserves asOf's sub-millisecond digits.
    const expectedStartMs = asOfTs[0] - RECENT_WINDOW_MS
    if (windowStartTs[0] !== expectedStartMs || windowStartTs[1] !== asOfTs[1]) return { state: 'invalid' }

    // Coverage counts.
    // Backend `without_window_proof` = no-source groups + source-but-no-window-proof groups.
    // proof_count = scanned - without_window_proof (groups that had a source AND a window proof).
    // available means at least one authorized source exists (sources > 0 implies proof_count >= 0).
    // items.length = min(proof_count, 20); items.length <= proof_count always.
    const scanned = value.scanned
    const authSources = value.authorized_sources
    const withoutProof = value.without_window_proof
    if (
      typeof scanned !== 'number' || !Number.isSafeInteger(scanned) || scanned < 0 || scanned > RECENT_SCOPE_LIMIT ||
      typeof authSources !== 'number' || !Number.isSafeInteger(authSources) || authSources < 0 || authSources > scanned ||
      typeof withoutProof !== 'number' || !Number.isSafeInteger(withoutProof) || withoutProof < 0 || withoutProof > scanned
    ) return { state: 'invalid' }
    // available requires at least one authorized source.
    if (authSources === 0) return { state: 'invalid' }
    // proof_count = scanned - withoutProof; must be non-negative.
    const proofCount = scanned - withoutProof
    if (proofCount < 0) return { state: 'invalid' }
    // authorized_sources is the count of groups with an active authorized source;
    // groups without a source count into without_window_proof but not into authorized_sources.
    // So: proofCount <= authorized_sources (a proof requires a source; can't have more proofs than sources).
    if (proofCount > authSources) return { state: 'invalid' }

    const scopeComplete = value.scope_complete
    const truncated = value.truncated
    if (typeof scopeComplete !== 'boolean' || typeof truncated !== 'boolean') return { state: 'invalid' }

    if (!Array.isArray(value.items)) return { state: 'invalid' }
    if (value.items.length > MAX_RECENT_ITEMS) return { state: 'invalid' }

    // Items: validate each, then check ordering and uniqueness.
    const items: PublicationItem[] = []
    const seenEvents = new Set<string>()
    const seenGroups = new Set<string>()

    for (const raw of value.items) {
      if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) return { state: 'invalid' }
      const r = raw as Record<string, unknown>
      // Strict allowlist: reject any extra key beyond the 11 specified fields.
      const allowed = new Set([
        'site_id','group_id','event_id','source','classification',
        'occurred_at','recorded_at','generation','predecessor','evidence_digest','currently_available',
      ])
      if (!Object.keys(r).every((k) => allowed.has(k))) return { state: 'invalid' }

      const eventId = r.event_id
      const groupId = r.group_id
      const siteId = r.site_id
      const source = r.source
      const cls = r.classification
      const occurredAt = r.occurred_at
      const recordedAt = r.recorded_at
      const generation = r.generation
      const predecessor = r.predecessor
      const evidenceDigest = r.evidence_digest
      const available = r.currently_available

      if (typeof eventId !== 'string' || eventId.length === 0 || eventId.length > 256) return { state: 'invalid' }
      if (typeof groupId !== 'string' || groupId.length === 0 || groupId.length > 256) return { state: 'invalid' }
      if (typeof siteId !== 'string' || siteId.length === 0 || siteId.length > 256) return { state: 'invalid' }
      if (typeof source !== 'string' || source.length === 0 || source.length > 256) return { state: 'invalid' }
      if (!CLASSIFICATIONS.includes(cls as PublicationClassification)) return { state: 'invalid' }
      // occurred_at must be a valid RFC 3339 timestamp with real calendar values,
      // within [window_start, as_of] at full nanosecond precision.
      if (typeof occurredAt !== 'string') return { state: 'invalid' }
      const oTs = parseRFC3339(occurredAt)
      if (!oTs) return { state: 'invalid' }
      if (typeof recordedAt !== 'string') return { state: 'invalid' }
      if (!parseRFC3339(recordedAt)) return { state: 'invalid' }
      if (typeof generation !== 'number' || !Number.isSafeInteger(generation) || generation < 1) return { state: 'invalid' }
      if (predecessor !== null && (typeof predecessor !== 'string' || predecessor.length === 0)) return { state: 'invalid' }
      if (typeof evidenceDigest !== 'string' || !DIGEST_RE.test(evidenceDigest)) return { state: 'invalid' }
      if (typeof available !== 'boolean') return { state: 'invalid' }

      // Classification constraints derived from publication.rs `classification()`.
      if (cls === 'first_publication' && generation !== 1) return { state: 'invalid' }
      if (cls === 'relist' && generation < 2) return { state: 'invalid' }

      // occurred_at range: [window_start, as_of] at full precision.
      if (cmpTs(oTs, windowStartTs) < 0 || cmpTs(oTs, asOfTs) > 0) return { state: 'invalid' }

      if (seenEvents.has(eventId)) return { state: 'invalid' }
      seenEvents.add(eventId)

      // Each group appears at most once (backend returns at most one proof per group).
      const groupKey = `${siteId}\x00${groupId}`
      if (seenGroups.has(groupKey)) return { state: 'invalid' }
      seenGroups.add(groupKey)

      items.push({
        site_id: siteId as string,
        group_id: groupId as string,
        event_id: eventId as string,
        source: source as string,
        classification: cls as PublicationClassification,
        occurred_at: occurredAt as string,
        recorded_at: recordedAt as string,
        generation: generation as number,
        predecessor: predecessor as string | null,
        evidence_digest: evidenceDigest as string,
        currently_available: available as boolean,
      })
    }

    // Items must be sorted by the server's full timestamp precision.
    // Compare using parseRFC3339 [ms, subMs] pairs; event_id breaks ties only at identical timestamps.
    for (let i = 1; i < items.length; i++) {
      const prev = items[i - 1]!
      const curr = items[i]!
      const prevTs = parseRFC3339(prev.occurred_at)!
      const currTs = parseRFC3339(curr.occurred_at)!
      const c = cmpTs(currTs, prevTs) // expect <= 0 (descending)
      if (c > 0) return { state: 'invalid' }
      if (c === 0 && curr.event_id < prev.event_id) return { state: 'invalid' }
    }

    // Server contract (unconditional):
    //   truncated ≡ !scope_complete || proofCount > 20
    //   items.length = min(proofCount, 20)
    //   !scope_complete → scanned == RECENT_SCOPE_LIMIT (scope hit the 201-row cap)
    const expectedTruncated = !scopeComplete || proofCount > MAX_RECENT_ITEMS
    if (truncated !== expectedTruncated) return { state: 'invalid' }
    if (!scopeComplete && scanned !== RECENT_SCOPE_LIMIT) return { state: 'invalid' }
    const expectedItems = Math.min(proofCount, MAX_RECENT_ITEMS)
    if (items.length !== expectedItems) return { state: 'invalid' }

    return {
      state: 'available',
      category_key: scope.category_key,
      model_key: scope.model_key,
      as_of: asOf,
      window_start: windowStart,
      window_end: windowEnd,
      scope_complete: scopeComplete,
      truncated,
      scanned,
      authorized_sources: authSources,
      without_window_proof: withoutProof,
      historic_coverage: 'unknown',
      items,
    }
  } catch {
    return { state: 'invalid' }
  }
}

function parseRecent(value: unknown, scope: OperationsScope, homeAsOf: string): RecentListing {
  if (
    isRecord(value) &&
    value.state === 'unavailable' &&
    typeof value.reason === 'string' &&
    typeof value.provenance === 'string' &&
    typeof value.historic_coverage === 'string'
  ) {
    // 旧形态：无当前来源。即使带了条目也不显示，保持不可用语义。
    return {
      state: 'unavailable',
      reason: value.reason.slice(0, 128),
      provenance: value.provenance.slice(0, 128),
      historic_coverage: value.historic_coverage.slice(0, 64),
    }
  }
  if (isRecord(value) && value.state === 'available') {
    return parseAvailableRecent(value, scope, homeAsOf)
  }
  return { state: 'unsupported' }
}

function parseJson(body: string, status: number): unknown {
  if (body.length === 0 || body.length > MAX_RESPONSE_CHARS) bad(status)
  try {
    return JSON.parse(body) as unknown
  } catch {
    return bad(status)
  }
}

function parseHome(body: string, scope: OperationsScope, status: number): OperationsHome {
  const r = rec(parseJson(body, status))
  fixed(r.schema_version, 'operations.home.v1')
  const asOf = instant(r.as_of)
  const saved = parseSaved(r.saved_site_groups, scope)
  // 所有报价使用顶层同一个 as_of；不一致说明不是同一次读取。
  if (saved.as_of !== asOf) bad(status)
  return {
    as_of: asOf,
    pending_approvals: parsePending(r.pending_approvals),
    saved_site_groups: saved,
    recent_listing: parseRecent(r.recent_listing, scope, asOf),
  }
}

function kindForStatus(status: number): OperationsErrorKind {
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  if (status === 400 || status === 422) return 'invalid'
  if (status >= 500 && status <= 504) return 'unavailable'
  return 'failed'
}

/** GET /api/v1/operations/home?category_key=&model_key=（只读，no-store）。 */
export async function fetchOperationsHome(
  scope: OperationsScope,
  options: OperationsRequestOptions = {},
): Promise<OperationsHome> {
  if (!isValidScope(scope.category_key, scope.model_key)) throw new OperationsApiError('invalid')
  const params = new URLSearchParams()
  params.set('category_key', scope.category_key)
  params.set('model_key', scope.model_key)
  let response
  try {
    response = await sendProtected(`${OPERATIONS_BASE}/home?${params.toString()}`, {
      method: 'GET',
      signal: options.signal,
      timeoutMs: options.timeoutMs ?? DEFAULT_OPERATIONS_TIMEOUT_MS,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError) throw new OperationsApiError(error.failure)
    throw new OperationsApiError('network')
  }
  // 错误响应不读取正文：状态码已足够区分，也不把服务端原文带进界面。
  if (!response.ok) throw new OperationsApiError(kindForStatus(response.status), response.status)
  return parseHome(response.text, scope, response.status)
}

/** 可选范围：只来自已授权目录线路里出现过的精确 (用途, 模型) 键，不推断别名或排名。 */
export type ScopeChoice = OperationsScope

export interface ScopeChoicePage {
  choices: ScopeChoice[]
  page: number
  hasMore: boolean
}

function toChoiceError(error: unknown): OperationsApiError {
  if (error instanceof OperationsApiError) return error
  if (error instanceof CatalogApiError) {
    switch (error.kind) {
      case 'unauthorized':
      case 'forbidden':
      case 'timeout':
      case 'network':
      case 'cancelled':
      case 'invalid_response':
        return new OperationsApiError(error.kind, error.status)
      case 'invalid':
        return new OperationsApiError('invalid', error.status)
      default:
        return new OperationsApiError(
          error.status !== undefined && error.status >= 500 ? 'unavailable' : 'failed',
          error.status,
        )
    }
  }
  return new OperationsApiError('network')
}

/** 读取一页目录线路并提取不重复的 (用途, 模型) 键；未分类的分组没有用途，不能作为精确范围。 */
export async function fetchScopeChoices(
  page: number,
  options: OperationsRequestOptions = {},
): Promise<ScopeChoicePage> {
  if (!Number.isSafeInteger(page) || page < 1) throw new OperationsApiError('invalid')
  let result
  try {
    result = await fetchLines({ sort: 'name', page, limit: CHOICE_PAGE_LIMIT }, options)
  } catch (error) {
    throw toChoiceError(error)
  }
  const body: unknown = result
  if (!isRecord(body) || !Array.isArray(body.items) || body.items.length > CHOICE_PAGE_LIMIT) bad()
  const total = count(body.total)
  const limit = count(body.limit)
  if (count(body.page) !== page || limit < 1 || limit > CHOICE_PAGE_LIMIT) bad()
  const seen = new Set<string>()
  const choices: ScopeChoice[] = []
  for (const item of body.items) {
    if (!isRecord(item)) bad()
    const category = item.category_key
    const model = item.model_key
    if (typeof category !== 'string' || typeof model !== 'string' || !isValidScope(category, model)) continue
    const key = JSON.stringify([category, model])
    if (seen.has(key)) continue
    seen.add(key)
    choices.push({ category_key: category, model_key: model })
  }
  return { choices, page, hasMore: page * limit < total }
}

/** 供组合式函数注入的接口集合；测试用同样形状的桩替换。 */
export interface OperationsApi {
  fetchHome: typeof fetchOperationsHome
  fetchChoices: typeof fetchScopeChoices
}

export const operationsApi: OperationsApi = {
  fetchHome: fetchOperationsHome,
  fetchChoices: fetchScopeChoices,
}
