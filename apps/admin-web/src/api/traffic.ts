// 流量历史只读客户端：同源 /api/v1/traffic，契约见 docs/traffic-history-read.md。
//
// 约定：
// - 身份只来自同源 HttpOnly 会话 cookie，由浏览器自动携带；这里不读取、不存储、
//   不回显任何凭据，请求不带 Authorization 头（传输层见 http.ts）。
// - 目标选择只来自 GET /targets 返回的已授权登记；不接受调用方自报实例、分组、
//   模型、proof、状态或时间范围。
// - 游标是服务端生成的 JSON 位置，不是签名令牌；这里逐字保留字段与顺序，
//   URL 编码后原样回传，不扩权也不跨目标。
// - 每页最多 50 条，响应正文最多 512 KiB；空正文、越界字段或未知状态都按
//   invalid_response 处理，不把原文带进界面。
// - 只读：没有 POST、写建议、采集触发或后台轮询。

import { readErrorCode, sendProtected, TransportError, type RawResponse } from './http'

export const TRAFFIC_BASE = '/api/v1/traffic'
export const DEFAULT_TRAFFIC_TIMEOUT_MS = 8000
export const TARGETS_LIMIT = 20
export const HISTORY_LIMIT = 20
export const MAX_TRAFFIC_LIMIT = 50
export const MAX_TRAFFIC_RESPONSE_BYTES = 524_288
export const MAX_TARGET_UTF8_BYTES = 128
export const MAX_HISTORY_CURSOR_BYTES = 1024
export const MAX_TARGET_CURSOR_BYTES = 512

export const TRAFFIC_STATES = [
  'NeverObserved',
  'EndOfPage',
  'Expired',
  'Stale',
  'NoMatchingRow',
  'NoSamples',
  'Observed',
] as const
export type TrafficState = (typeof TRAFFIC_STATES)[number]

export const TRAFFIC_REASONS = [
  'NonAtomicAggregates',
  'NoTargetClosureWatermark',
  'FiltersNotEchoed',
  'UpstreamOriginNotReported',
  'NoSamples',
  'LowVolume',
  'MissingStatus',
  'MissingLatency',
  'MissingUsage',
  'UnknownSource',
  'LegacyBackfill',
  'Partial',
  'DataLoss',
  'CoverageInsufficient',
  'WatermarkLag',
  'PendingFlush',
  'FlushFailure',
  'Stale',
  'UnknownTimestamp',
  'ReportedRateMismatch',
] as const
export type TrafficReason = (typeof TRAFFIC_REASONS)[number]

export type TrafficSuitability = 'AggregateOnly'

export interface TrafficInstance {
  id: string
  label: string
}

export interface TrafficTarget {
  target: string
  instance: TrafficInstance
  group: string
  requested_model: string
}

export interface TrafficTargetCursor {
  after: string
}

export interface TrafficTargetPage {
  items: TrafficTarget[]
  next: TrafficTargetCursor | null
}

export interface TrafficCursor {
  scope: string
  target: string
  end: number
  start: number
  id: number
  ceiling: number
}

export interface TrafficMetrics {
  usage_samples?: number
  cache_request_hit_rate?: number | null
  input_tokens?: number
  output_tokens?: number
  total_tokens?: number
  retries?: number
  attempts: number
  attempt_eligible: number
  successes: number
  failures: number
  cancelled: number
  quality_eligible: number
  quality_successes: number
  upstream_calls: number
  upstream_status_samples: number
  upstream_429: number
  upstream_4xx: number
  upstream_5xx: number
  latency_samples: number
  avg_latency_ms: number | null
  p95_latency_ms: number | null
  ttft_samples: number
  avg_ttft_ms: number | null
  p95_ttft_ms: number | null
  live_events: number
  legacy_events: number
  minimum_samples: number
  sample_sufficient: boolean
}

export type TrafficBackfillStatus = 'pending' | 'running' | 'completed' | 'failed' | 'unknown'

export interface TrafficBackfill {
  status: TrafficBackfillStatus
  backfill_start_ts: number
  live_cutover_ts: number
  total_rows: number
  scanned_rows: number
  converted_rows: number
  skipped_rows: number
  metric_bucket_count: number
  failure_event_count: number
  updated_at: number
  completed_at: number
}

export interface TrafficMetadata {
  generated_at: number
  reliable_from_ts: number
  data_start_ts: number
  data_end_ts: number
  last_flushed_at: number
  runtime_pending_batch_count: number
  runtime_flush_failure_count: number
  runtime_last_flush_error_at: number
  bucket_level: string
  bucket_seconds: number
  retention_days: number
  partial: boolean
  detail_available: boolean
  uncovered_channel_types: number[]
  invalid_sample_count: number
  dimension_overflow_count: number
  dropped_metric_event_count: number
  dropped_failure_event_count: number
  dimension_hash_collision_count: number
  backfill: TrafficBackfill | null
}

export interface TrafficObservation {
  id: number
  window: { start: number; end: number }
  generation: number
  source: string
  source_commit: string
  requested_source: string
  received_at: number
  state: TrafficState
  late: boolean
  conflicting: boolean
  complete: false
  suitability: 'AggregateOnly'
  metrics: TrafficMetrics | null
  metadata: TrafficMetadata
  reasons: TrafficReason[]
}

export interface TrafficHistoryPage {
  catalog_link?: { line_id: string; since: number }
  items: TrafficObservation[]
  next: TrafficCursor | null
  state: TrafficState
  complete: false
  suitability: 'AggregateOnly'
}

export type TrafficErrorKind =
  | 'unauthorized'
  | 'forbidden'
  | 'conflict'
  | 'invalid'
  | 'rejected'
  | 'disabled'
  | 'unavailable'
  | 'failed'
  | 'invalid_response'
  | 'network'
  | 'timeout'
  | 'cancelled'

export class TrafficApiError extends Error {
  readonly kind: TrafficErrorKind
  readonly status?: number
  /** 服务端稳定错误码（如 scope_changed、traffic_history_disabled）；没有则为 undefined。 */
  readonly code?: string

  constructor(kind: TrafficErrorKind, status?: number, code?: string) {
    super(kind)
    this.name = 'TrafficApiError'
    this.kind = kind
    this.status = status
    this.code = code
  }
}

export interface TrafficRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export interface TrafficTargetQuery {
  limit?: number
  cursor?: TrafficTargetCursor | null
}

export interface TrafficHistoryQuery {
  catalog?: boolean
  limit?: number
  cursor?: TrafficCursor | null
}

const stateSet = new Set<string>(TRAFFIC_STATES)
const reasonSet = new Set<string>(TRAFFIC_REASONS)
const backfillStatusSet = new Set<string>(['pending', 'running', 'completed', 'failed', 'unknown'])

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function isSafeInt(value: unknown, minimum = 0): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= minimum
}

function isNullableFinite(value: unknown): value is number | null {
  return value === null || (typeof value === 'number' && Number.isFinite(value) && value >= 0)
}

function isBoundedString(value: unknown, maximum: number): value is string {
  return typeof value === 'string' && value.length > 0 && value.length <= maximum
}

function utf8Length(value: string): number {
  return new TextEncoder().encode(value).length
}

function invalidResponse(status?: number): TrafficApiError {
  return new TrafficApiError('invalid_response', status)
}

function requireRecord(value: unknown, status: number): Record<string, unknown> {
  if (!isRecord(value)) throw invalidResponse(status)
  return value
}

function requireSafeInt(value: unknown, status: number, minimum = 0): number {
  if (!isSafeInt(value, minimum)) throw invalidResponse(status)
  return value
}

function requireBoolean(value: unknown, status: number): boolean {
  if (typeof value !== 'boolean') throw invalidResponse(status)
  return value
}

function requireBoundedString(value: unknown, maximum: number, status: number): string {
  if (!isBoundedString(value, maximum)) throw invalidResponse(status)
  return value
}

function requireState(value: unknown, status: number): TrafficState {
  if (typeof value !== 'string' || !stateSet.has(value)) throw invalidResponse(status)
  return value as TrafficState
}

function requireReason(value: unknown, status: number): TrafficReason {
  if (typeof value !== 'string' || !reasonSet.has(value)) throw invalidResponse(status)
  return value as TrafficReason
}

function requireAggregateOnly(value: unknown, status: number): 'AggregateOnly' {
  if (value !== 'AggregateOnly') throw invalidResponse(status)
  return value
}

function requireCompleteFalse(value: unknown, status: number): false {
  if (value !== false) throw invalidResponse(status)
  return false
}

const METRICS_COUNT_FIELDS = [
  'attempts',
  'attempt_eligible',
  'successes',
  'failures',
  'cancelled',
  'quality_eligible',
  'quality_successes',
  'upstream_calls',
  'upstream_status_samples',
  'upstream_429',
  'upstream_4xx',
  'upstream_5xx',
  'latency_samples',
  'ttft_samples',
  'live_events',
  'legacy_events',
  'minimum_samples',
] as const

function validateMetrics(value: unknown, status: number): TrafficMetrics {
  const record = requireRecord(value, status)
  const metrics = {} as TrafficMetrics
  for (const field of METRICS_COUNT_FIELDS) {
    metrics[field] = requireSafeInt(record[field], status)
  }
  for (const field of ['avg_latency_ms', 'avg_ttft_ms'] as const) {
    const item = record[field]
    if (!isNullableFinite(item)) throw invalidResponse(status)
    metrics[field] = item
  }
  for (const field of ['p95_latency_ms', 'p95_ttft_ms'] as const) {
    const item = record[field]
    if (item !== null && !isSafeInt(item)) throw invalidResponse(status)
    metrics[field] = item
  }
  for (const field of ['input_tokens', 'output_tokens', 'total_tokens', 'usage_samples'] as const) {
    if (record[field] !== undefined) metrics[field] = requireSafeInt(record[field], status)
  }
  const hitRate = record.cache_request_hit_rate
  if (hitRate !== undefined) {
    if (!isNullableFinite(hitRate) || (hitRate !== null && hitRate > 1)) throw invalidResponse(status)
    metrics.cache_request_hit_rate = hitRate
  }
  metrics.sample_sufficient = requireBoolean(record.sample_sufficient, status)
  if (record.retries !== undefined) metrics.retries = requireSafeInt(record.retries, status)
  return metrics
}

const BACKFILL_COUNT_FIELDS = [
  'backfill_start_ts',
  'live_cutover_ts',
  'total_rows',
  'scanned_rows',
  'converted_rows',
  'skipped_rows',
  'metric_bucket_count',
  'failure_event_count',
  'updated_at',
  'completed_at',
] as const

function validateBackfill(value: unknown, status: number): TrafficBackfill {
  const record = requireRecord(value, status)
  const rawStatus = record.status
  if (typeof rawStatus !== 'string' || !backfillStatusSet.has(rawStatus)) {
    throw invalidResponse(status)
  }
  const backfill = { status: rawStatus as TrafficBackfillStatus } as TrafficBackfill
  for (const field of BACKFILL_COUNT_FIELDS) {
    backfill[field] = requireSafeInt(record[field], status)
  }
  return backfill
}

const METADATA_COUNT_FIELDS = [
  'generated_at',
  'reliable_from_ts',
  'data_start_ts',
  'data_end_ts',
  'last_flushed_at',
  'runtime_pending_batch_count',
  'runtime_flush_failure_count',
  'runtime_last_flush_error_at',
  'bucket_seconds',
  'retention_days',
  'invalid_sample_count',
  'dimension_overflow_count',
  'dropped_metric_event_count',
  'dropped_failure_event_count',
  'dimension_hash_collision_count',
] as const

function validateMetadata(value: unknown, status: number): TrafficMetadata {
  const record = requireRecord(value, status)
  const metadata = {} as TrafficMetadata
  for (const field of METADATA_COUNT_FIELDS) {
    metadata[field] = requireSafeInt(record[field], status)
  }
  const bucketLevel = record.bucket_level
  if (typeof bucketLevel !== 'string' || !/^[a-z0-9_]{1,32}$/.test(bucketLevel)) {
    throw invalidResponse(status)
  }
  metadata.bucket_level = bucketLevel
  metadata.partial = requireBoolean(record.partial, status)
  metadata.detail_available = requireBoolean(record.detail_available, status)
  const uncovered = record.uncovered_channel_types
  if (!Array.isArray(uncovered) || uncovered.length > 64) throw invalidResponse(status)
  metadata.uncovered_channel_types = uncovered.map((item) => requireSafeInt(item, status))
  const backfill = record.backfill
  metadata.backfill = backfill === null ? null : validateBackfill(backfill, status)
  return metadata
}

function validateObservation(value: unknown, status: number): TrafficObservation {
  const record = requireRecord(value, status)
  const window = requireRecord(record.window, status)
  const start = requireSafeInt(window.start, status)
  const end = requireSafeInt(window.end, status)
  if (start >= end) throw invalidResponse(status)

  const reasons = record.reasons
  if (!Array.isArray(reasons) || reasons.length > 64) throw invalidResponse(status)
  const metrics = record.metrics
  if (metrics !== null && !isRecord(metrics)) throw invalidResponse(status)

  return {
    id: requireSafeInt(record.id, status),
    window: { start, end },
    generation: requireSafeInt(record.generation, status),
    source: requireBoundedString(record.source, 128, status),
    source_commit: requireBoundedString(record.source_commit, 64, status),
    requested_source: requireBoundedString(record.requested_source, 128, status),
    received_at: requireSafeInt(record.received_at, status),
    state: requireState(record.state, status),
    late: requireBoolean(record.late, status),
    conflicting: requireBoolean(record.conflicting, status),
    complete: requireCompleteFalse(record.complete, status),
    suitability: requireAggregateOnly(record.suitability, status),
    metrics: metrics === null ? null : validateMetrics(metrics, status),
    metadata: validateMetadata(record.metadata, status),
    reasons: reasons.map((reason) => requireReason(reason, status)),
  }
}

function validateTarget(value: unknown, status: number): TrafficTarget {
  const record = requireRecord(value, status)
  const target = requireBoundedString(record.target, MAX_TARGET_UTF8_BYTES, status)
  if (utf8Length(target) > MAX_TARGET_UTF8_BYTES) throw invalidResponse(status)
  const instance = requireRecord(record.instance, status)
  const instanceId = instance.id
  if (typeof instanceId !== 'string' || !/^\d{1,19}$/.test(instanceId)) {
    throw invalidResponse(status)
  }
  return {
    target,
    instance: {
      id: instanceId,
      label: requireBoundedString(instance.label, 256, status),
    },
    group: requireBoundedString(record.group, 64, status),
    requested_model: requireBoundedString(record.requested_model, 128, status),
  }
}

const CURSOR_KEYS = ['scope', 'target', 'end', 'start', 'id', 'ceiling'] as const

function validateCursor(
  value: unknown,
  status: number,
  expectedTarget: string | undefined,
  kind: 'invalid' | 'invalid_response',
): TrafficCursor {
  const fail = () => new TrafficApiError(kind, status)
  if (!isRecord(value)) throw fail()
  const keys = Object.keys(value)
  if (keys.length !== CURSOR_KEYS.length || !CURSOR_KEYS.every((key) => key in value)) throw fail()
  if (typeof value.scope !== 'string' || value.scope.length === 0 || value.scope.length > 256) {
    throw fail()
  }
  if (
    typeof value.target !== 'string' ||
    value.target.length === 0 ||
    utf8Length(value.target) > MAX_TARGET_UTF8_BYTES
  ) {
    throw fail()
  }
  if (expectedTarget !== undefined && value.target !== expectedTarget) throw fail()
  const start = value.start
  const end = value.end
  const id = value.id
  const ceiling = value.ceiling
  if (!isSafeInt(start) || !isSafeInt(end) || !isSafeInt(id) || !isSafeInt(ceiling)) {
    throw fail()
  }
  if (start >= end || ceiling < id) throw fail()
  const serialized = JSON.stringify(value)
  if (utf8Length(serialized) > MAX_HISTORY_CURSOR_BYTES) throw fail()
  return value as unknown as TrafficCursor
}

function validateTargetCursor(
  value: unknown,
  status: number,
  kind: 'invalid' | 'invalid_response',
): TrafficTargetCursor {
  const fail = () => new TrafficApiError(kind, status)
  if (!isRecord(value)) throw fail()
  const keys = Object.keys(value)
  if (keys.length !== 1 || keys[0] !== 'after') throw fail()
  if (
    typeof value.after !== 'string' ||
    value.after.length === 0 ||
    value.after.length > MAX_TARGET_CURSOR_BYTES ||
    utf8Length(value.after) > MAX_TARGET_CURSOR_BYTES
  ) {
    throw fail()
  }
  return { after: value.after }
}

function validateTargetsPage(value: unknown, status: number): TrafficTargetPage {
  const record = requireRecord(value, status)
  const rawItems = record.items
  if (!Array.isArray(rawItems) || rawItems.length > MAX_TRAFFIC_LIMIT) throw invalidResponse(status)
  const items = rawItems.map((item) => validateTarget(item, status))
  const seen = new Set<string>()
  for (const item of items) {
    if (seen.has(item.target)) throw invalidResponse(status)
    seen.add(item.target)
  }
  const next =
    record.next === null
      ? null
      : validateTargetCursor(record.next, status, 'invalid_response')
  return { items, next }
}

function validateHistoryPage(
  value: unknown,
  status: number,
  expectedTarget: string,
): TrafficHistoryPage {
  const record = requireRecord(value, status)
  const rawItems = record.items
  if (!Array.isArray(rawItems) || rawItems.length > MAX_TRAFFIC_LIMIT) throw invalidResponse(status)
  const link = record.catalog_link == null ? null : requireRecord(record.catalog_link, status)
  return {
    ...(link && { catalog_link: {
      line_id: requireBoundedString(link.line_id, 200, status),
      since: requireSafeInt(link.since, status),
    } }),
    items: rawItems.map((item) => validateObservation(item, status)),
    next:
      record.next === null
        ? null
        : validateCursor(record.next, status, expectedTarget, 'invalid_response'),
    state: requireState(record.state, status),
    complete: requireCompleteFalse(record.complete, status),
    suitability: requireAggregateOnly(record.suitability, status),
  }
}

function normalizeLimit(value: number | undefined, fallback: number): number {
  const limit = value ?? fallback
  if (!Number.isSafeInteger(limit) || limit < 1 || limit > MAX_TRAFFIC_LIMIT) {
    throw new TrafficApiError('invalid')
  }
  return limit
}

function assertTarget(target: string): void {
  if (
    typeof target !== 'string' ||
    target.length === 0 ||
    utf8Length(target) > MAX_TARGET_UTF8_BYTES
  ) {
    throw new TrafficApiError('invalid')
  }
}

function serializeTargetCursor(cursor: TrafficTargetCursor): string {
  return JSON.stringify(validateTargetCursor(cursor, 0, 'invalid'))
}

function serializeHistoryCursor(cursor: TrafficCursor, target: string): string {
  return JSON.stringify(validateCursor(cursor, 0, target, 'invalid'))
}

function statusKind(status: number, code: string | undefined): TrafficErrorKind {
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  if (status === 409) return 'conflict'
  // 后端 422 invalid_query 是“续页位置不可用”的拒绝，不是本地校验失败。
  if (status === 422) return 'rejected'
  if (status === 503) {
    return code === 'traffic_history_disabled' ? 'disabled' : 'unavailable'
  }
  return 'failed'
}

async function get(url: string, options: TrafficRequestOptions): Promise<RawResponse> {
  try {
    return await sendProtected(url, {
      method: 'GET',
      signal: options.signal,
      timeoutMs: options.timeoutMs ?? DEFAULT_TRAFFIC_TIMEOUT_MS,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError) throw new TrafficApiError(error.failure)
    throw new TrafficApiError('network')
  }
}

function ensureOk(response: RawResponse): void {
  if (response.ok) return
  // 403 不读取服务端正文；其余只取稳定错误码，不把消息带进界面。
  const code = response.status === 403 ? undefined : readErrorCode(response.text)
  throw new TrafficApiError(statusKind(response.status, code), response.status, code)
}

function parseBody(response: RawResponse): unknown {
  if (!response.text || utf8Length(response.text) > MAX_TRAFFIC_RESPONSE_BYTES) {
    throw invalidResponse(response.status)
  }
  try {
    return JSON.parse(response.text) as unknown
  } catch {
    throw invalidResponse(response.status)
  }
}

export async function fetchTrafficTargets(
  query: TrafficTargetQuery = {},
  options: TrafficRequestOptions = {},
): Promise<TrafficTargetPage> {
  const limit = normalizeLimit(query.limit, TARGETS_LIMIT)
  const params = new URLSearchParams()
  params.set('limit', String(limit))
  if (query.cursor) params.set('cursor', serializeTargetCursor(query.cursor))
  const url = `${TRAFFIC_BASE}/targets?${params.toString()}`

  const response = await get(url, options)
  ensureOk(response)
  return validateTargetsPage(parseBody(response), response.status)
}

export async function fetchCatalogTargets(groups: string[], model: string | undefined, signal: AbortSignal) {
  const query = new URLSearchParams({ groups: JSON.stringify(groups) })
  if (model) query.set('model', model)
  const response = await get(`${TRAFFIC_BASE}/catalog-targets?${query}`, { signal })
  ensureOk(response)
  const items = parseBody(response)
  if (!Array.isArray(items)) throw invalidResponse(response.status)
  return items.map(item => requireBoundedString(item, MAX_TARGET_UTF8_BYTES, response.status))
}

export async function fetchTrafficHistory(
  target: string,
  query: TrafficHistoryQuery = {},
  options: TrafficRequestOptions = {},
): Promise<TrafficHistoryPage> {
  assertTarget(target)
  const limit = normalizeLimit(query.limit, HISTORY_LIMIT)
  const params = new URLSearchParams()
  params.set('limit', String(limit))
  if (query.cursor) params.set('cursor', serializeHistoryCursor(query.cursor, target))
  const path = query.catalog ? 'catalog-history' : 'history'
  const url = `${TRAFFIC_BASE}/targets/${encodeURIComponent(target)}/${path}?${params.toString()}`

  const response = await get(url, options)
  ensureOk(response)
  return validateHistoryPage(parseBody(response), response.status, target)
}

/** 供组合式函数注入的只读接口集合；测试用同样形状的桩替换。 */
export interface TrafficApi {
  fetchTargets: typeof fetchTrafficTargets
  fetchHistory: typeof fetchTrafficHistory
}

export const trafficApi: TrafficApi = {
  fetchTargets: fetchTrafficTargets,
  fetchHistory: fetchTrafficHistory,
}
