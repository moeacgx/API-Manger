// 正式「财务总览」只读客户端：同源 /api/v1/finance。
//
// 契约来源（按优先级）：
// 1. 后端固定提交 21b681526631ff9c3d9d1aab0d3be0cc9f41193f 的
//    apps/api-server/src/finance_http.rs、crates/finance/src/{model,home,quote}.rs
//    与 apps/api-server/tests/finance.rs 的合成 HTTP 用例（同一 SHA 的 PostgreSQL Backend CI）。
// 2. docs/operations-finance.md 的说明文字。
//
// 约定：
// - 身份只来自同源 HttpOnly 会话 cookie；不读取、不存储、不拼接凭据，请求不带 Authorization 头。
// - 401 结束当前会话代际并取消在途请求；403 保留会话，由调用方清除已拒绝的数据；503 可重试。
// - 金额、比例、覆盖率都是服务端十进制字符串：原样保留，不转浮点、不补零、不四舍五入。
// - 未知金额的 total 是 null，不能显示成零；已知小计（known_amount）也不是完整总额。
// - 浏览器只提交登记选择器；不接受实例、来源、币种、时间、证据或可信状态 DTO。
// - 没有任何写操作、轮询或跨目标/跨币种聚合。

import { readErrorMessage, sendProtected, TransportError } from './http'

export const FINANCE_BASE = '/api/v1/finance'
export const DEFAULT_FINANCE_TIMEOUT_MS = 10000

/** 后端 TARGET_PAGE_DEFAULT / TARGET_PAGE_MAX / home::MAX_TARGETS。 */
export const TARGET_PAGE_DEFAULT = 20
export const TARGET_PAGE_MAX = 50
export const MAX_SELECTED_TARGETS = 20

/** 有界响应上限：服务端已限流，这里再次封顶，超出即视为契约不符。 */
export const MAX_TARGET_ITEMS = 50
export const MAX_HOME_ITEMS = 20
export const MAX_REPORT_REQUESTS = 5000
export const MAX_EVIDENCE_ITEMS = 5000
export const MAX_ISSUES = 5000
export const MAX_CONVERSIONS = 5000
export const MAX_ADVICE = 64
export const MAX_SUGGESTIONS = 32
export const MAX_COMPONENTS = 8

export type FinanceProvenance = 'synthetic' | 'observed'
export type FinanceUnit = 'million_tokens' | 'image'
export type FinanceSide = 'downstream' | 'upstream'
export type FinanceComponent = 'input_miss' | 'cache_read' | 'cache_write' | 'output' | 'image'
export type FinanceCoverageStatus =
  | 'complete'
  | 'no_billable_attempts'
  | 'incomplete'
  | 'unknown'
  | 'conflict'
export type FinanceState = 'Complete' | 'Insufficient' | 'Stale' | 'NoRecords'
export type FinanceMultiplierState =
  | 'Complete'
  | 'PartialCoverage'
  | 'InsufficientSamples'
  | 'NoComparableSamples'
export type FinanceAdviceKind = 'LowMargin' | 'CacheCostDeviation' | 'PersistentLoss'
export type FinanceSuggestionKind =
  | 'ReviewLoss'
  | 'ReviewLowMargin'
  | 'ReviewCoverage'
  | 'ReviewOnlineErrors'
  | 'ReviewObservation'
  | 'TrialIsNotOnlineHealth'

export interface FinanceWindow {
  /** 左闭右开的 Unix 秒；服务端只接受精确结算区间。 */
  start: number
  end: number
}

export interface FinanceVersion {
  id: string
  revision: number
}

export interface FinanceEvidence {
  side: FinanceSide
  source: string
  instance_id: string
  binding_generation: number
  record_id: string
}

export interface FinanceMoney {
  amount: string
  currency: string | null
  fx: FinanceVersion | null
}

export interface FinanceExchangeRate {
  version: FinanceVersion
  from: string
  to: string
  rate: string
  source: string
  date: string
  valid: FinanceWindow
}

export interface FinanceScope {
  instance_id: string
  binding_generation: number
  channel_id: string
  group_id: string
  model: string
  purpose: string
  unit: FinanceUnit
  window: FinanceWindow
}

export interface FinanceBasis {
  scope: FinanceScope
  upstream_model: string
  currency: string
}

/** 已知小计与完整总额分开：total 为 null 时只表示“未知”，不是零。 */
export interface FinanceTotal {
  known_amount: string
  known_records: number
  expected_records: number
  total: string | null
}

export interface FinanceRequestResult {
  evidence: FinanceEvidence
  scope: FinanceScope
  rule: FinanceVersion
  attempts: number
  expected_attempts: number | null
  coverage: FinanceCoverageStatus
  coverage_ratio: string | null
  actual_known_cost: string
  reconciled_known_cost: string
  revenue: string | null
  actual_cost: string | null
  estimated_cost: string | null
  reconciled_cost: string | null
  reference_cost: string | null
  /** 只保留服务端给出的组件；缺失组件不外推、不补零。 */
  actual_components: Partial<Record<FinanceComponent, string>>
  estimated_components: Partial<Record<FinanceComponent, string>>
  bill_evidence: FinanceEvidence[]
  gross_profit: string | null
  gross_margin: string | null
}

export interface FinanceMultiplier {
  numerator: string
  denominator: string
  included_requests: number
  eligible_requests: number
  minimum_samples: number
  value: string | null
  state: FinanceMultiplierState
  coverage: string | null
  currency: string
  benchmark_version: FinanceVersion
  group_id: string
  model: string
  purpose: string
  unit: FinanceUnit
  provenance: FinanceProvenance
  window: FinanceWindow
  real_coverage: string | null
}

export interface FinanceIssue {
  evidence: FinanceEvidence
  reason: string
}

export interface FinanceConversion {
  evidence: FinanceEvidence
  original: FinanceMoney
  converted: string
  rate: FinanceExchangeRate
}

export interface FinanceAdvice {
  kind: FinanceAdviceKind
  evidence: FinanceEvidence[]
  windows: FinanceWindow[]
}

export interface FinanceReport {
  provenance: FinanceProvenance
  currency: string
  window: FinanceWindow
  request_count: number
  attempt_count: number
  revenue: FinanceTotal
  actual_cost: FinanceTotal
  estimated_cost: FinanceTotal
  reconciled_cost: FinanceTotal
  gross_profit: string | null
  gross_margin: string | null
  multiplier: FinanceMultiplier
  requests: FinanceRequestResult[]
  issues: FinanceIssue[]
  conversions: FinanceConversion[]
  advice: FinanceAdvice[]
}

export interface FinanceSuggestion {
  kind: FinanceSuggestionKind
  reason: string
  evidence: FinanceEvidence[]
  window: FinanceWindow
  requires_human_review: boolean
}

export interface FinanceTrafficObservation {
  basis: FinanceBasis
  evidence: FinanceEvidence
  received_at: number
  window: FinanceWindow
  upstream_calls: number
  upstream_status_samples: number
  upstream_429: number
  failed_attempts: number
  channel_attempts: number
  conflicting: boolean
  stale: boolean
  trial_passed: boolean
}

/** #18 观察投影：永远不是账单，也不证明线上健康。 */
export interface FinanceTrafficView {
  observation: FinanceTrafficObservation
  complete: boolean
  stable_sample: boolean
  suitability: string
}

export interface FinanceDetail {
  target: string
  basis: FinanceBasis
  authorization_revision: number
  provenance: FinanceProvenance
  as_of: number
  updated_at: number
  frozen_at: number
  watermark: number
  scope_complete: boolean
  state: FinanceState
  report: FinanceReport | null
  evidence: FinanceEvidence[]
  traffic: FinanceTrafficView | null
  suggestions: FinanceSuggestion[]
}

export interface FinanceHome {
  as_of: number
  items: FinanceDetail[]
}

export interface FinanceTargetChoice {
  selector: string
  instance_label: string
  group_label: string
  requested_model_label: string
  purpose: string
  billing_unit: string
  currency: string
  comparison_window: FinanceWindow
}

export interface FinanceTargetPage {
  items: FinanceTargetChoice[]
  /** 服务端不透明游标：原样保存、原样回传，只 URL 编码一次。 */
  next_cursor: string | null
}

export type FinanceErrorKind =
  | 'unauthorized'
  | 'forbidden'
  | 'not_configured'
  | 'invalid'
  | 'unavailable'
  | 'failed'
  | 'network'
  | 'timeout'
  | 'invalid_response'
  | 'cancelled'

export class FinanceApiError extends Error {
  readonly kind: FinanceErrorKind
  readonly status?: number

  constructor(kind: FinanceErrorKind, status?: number, message?: string) {
    super(message ?? kind)
    this.name = 'FinanceApiError'
    this.kind = kind
    this.status = status
  }
}

export interface FinanceRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export interface TargetQuery {
  limit?: number
  /** 上一次响应里的 next_cursor；调用方不得自行构造或改写。 */
  cursor?: string | null
}

// ---- 严格解析：服务端输出 DTO ----

const DECIMAL = /^-?\d+(?:\.\d+)?$/
const CURRENCY = /^[A-Z]{3}$/
const TARGET = /^[A-Za-z0-9\-_.:/]{1,160}$/
const COMPONENTS: ReadonlySet<string> = new Set([
  'input_miss',
  'cache_read',
  'cache_write',
  'output',
  'image',
])
const COVERAGE_STATUSES: ReadonlySet<string> = new Set([
  'complete',
  'no_billable_attempts',
  'incomplete',
  'unknown',
  'conflict',
])
const STATES: ReadonlySet<string> = new Set(['Complete', 'Insufficient', 'Stale', 'NoRecords'])
const MULTIPLIER_STATES: ReadonlySet<string> = new Set([
  'Complete',
  'PartialCoverage',
  'InsufficientSamples',
  'NoComparableSamples',
])
const ADVICE_KINDS: ReadonlySet<string> = new Set([
  'LowMargin',
  'CacheCostDeviation',
  'PersistentLoss',
])
const SUGGESTION_KINDS: ReadonlySet<string> = new Set([
  'ReviewLoss',
  'ReviewLowMargin',
  'ReviewCoverage',
  'ReviewOnlineErrors',
  'ReviewObservation',
  'TrialIsNotOnlineHealth',
])

/** 后端 home.rs 的 TRAFFIC_SOURCE_PREFIX：#18 观察来源独立于账单 namespace。 */
const TRAFFIC_SOURCE_PREFIX = 'traffic-observation:'
/** 只由观察派生的建议；必须能在附属段里核实同一来源与窗口时才显示。 */
const OBSERVATION_SUGGESTION_KINDS: ReadonlySet<string> = new Set([
  'ReviewObservation',
  'ReviewOnlineErrors',
  'TrialIsNotOnlineHealth',
])
/** 后端 TrafficView 恒为该值，不是客户端可选的健康分级。 */
const TRAFFIC_SUITABILITY = 'aggregate_only'

function fail(): never {
  throw new FinanceApiError('invalid_response')
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function obj(value: unknown): Record<string, unknown> {
  if (!isRecord(value)) fail()
  return value
}

function text(value: unknown, max = 256): string {
  if (typeof value !== 'string' || value.length === 0 || value.length > max) fail()
  return value
}

function optionalText(value: unknown, max = 256): string | null {
  if (value === null || value === undefined) return null
  return text(value, max)
}

function decimal(value: unknown): string {
  if (typeof value !== 'string' || value.length > 64 || !DECIMAL.test(value)) fail()
  return value
}

function optionalDecimal(value: unknown): string | null {
  if (value === null || value === undefined) return null
  return decimal(value)
}

function integer(value: unknown, max: number = Number.MAX_SAFE_INTEGER): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0 || value > max) fail()
  return value
}

function optionalInteger(value: unknown, max: number = Number.MAX_SAFE_INTEGER): number | null {
  if (value === null || value === undefined) return null
  return integer(value, max)
}

function boolean(value: unknown): boolean {
  if (typeof value !== 'boolean') fail()
  return value
}

function arrayOf<T>(value: unknown, max: number, parse: (entry: unknown) => T): T[] {
  if (!Array.isArray(value) || value.length > max) fail()
  return value.map(parse)
}

function oneOf(value: unknown, allowed: ReadonlySet<string>): string {
  if (typeof value !== 'string' || !allowed.has(value)) fail()
  return value
}

function currency(value: unknown): string {
  if (typeof value !== 'string' || !CURRENCY.test(value)) fail()
  return value
}

function optionalCurrency(value: unknown): string | null {
  if (value === null || value === undefined) return null
  return currency(value)
}

function unit(value: unknown): FinanceUnit {
  if (value !== 'million_tokens' && value !== 'image') fail()
  return value
}

function provenance(value: unknown): FinanceProvenance {
  if (value !== 'synthetic' && value !== 'observed') fail()
  return value
}

function side(value: unknown): FinanceSide {
  if (value !== 'downstream' && value !== 'upstream') fail()
  return value
}

function targetSelector(value: unknown): string {
  const selector = text(value, 160)
  if (!TARGET.test(selector) || selector.includes('://')) fail()
  return selector
}

function window(value: unknown): FinanceWindow {
  const row = obj(value)
  const start = integer(row.start)
  const end = integer(row.end)
  if (start >= end) fail()
  return { start, end }
}

function version(value: unknown): FinanceVersion {
  const row = obj(value)
  return { id: text(row.id, 256), revision: integer(row.revision) }
}

function evidence(value: unknown): FinanceEvidence {
  const row = obj(value)
  return {
    side: side(row.side),
    source: text(row.source, 256),
    instance_id: text(row.instance_id, 256),
    binding_generation: integer(row.binding_generation),
    record_id: text(row.record_id, 256),
  }
}

function scope(value: unknown): FinanceScope {
  const row = obj(value)
  return {
    instance_id: text(row.instance_id, 256),
    binding_generation: integer(row.binding_generation),
    channel_id: text(row.channel_id, 256),
    group_id: text(row.group_id, 256),
    model: text(row.model, 256),
    purpose: text(row.purpose, 256),
    unit: unit(row.unit),
    window: window(row.window),
  }
}

function basis(value: unknown): FinanceBasis {
  const row = obj(value)
  return {
    scope: scope(row.scope),
    upstream_model: text(row.upstream_model, 256),
    currency: currency(row.currency),
  }
}

function money(value: unknown): FinanceMoney {
  const row = obj(value)
  return {
    amount: decimal(row.amount),
    currency: optionalCurrency(row.currency),
    fx: row.fx === null || row.fx === undefined ? null : version(row.fx),
  }
}

function exchangeRate(value: unknown): FinanceExchangeRate {
  const row = obj(value)
  return {
    version: version(row.version),
    from: currency(row.from),
    to: currency(row.to),
    rate: decimal(row.rate),
    source: text(row.source, 256),
    date: text(row.date, 64),
    valid: window(row.valid),
  }
}

function total(value: unknown): FinanceTotal {
  const row = obj(value)
  return {
    known_amount: decimal(row.known_amount),
    known_records: integer(row.known_records),
    expected_records: integer(row.expected_records),
    total: optionalDecimal(row.total),
  }
}

function components(value: unknown): Partial<Record<FinanceComponent, string>> {
  const row = obj(value)
  const entries = Object.entries(row)
  if (entries.length > MAX_COMPONENTS) fail()
  const result: Partial<Record<FinanceComponent, string>> = {}
  for (const [key, amount] of entries) {
    if (!COMPONENTS.has(key)) fail()
    result[key as FinanceComponent] = decimal(amount)
  }
  return result
}

function coverage(value: unknown): FinanceCoverageStatus {
  return oneOf(value, COVERAGE_STATUSES) as FinanceCoverageStatus
}

function requestResult(value: unknown): FinanceRequestResult {
  const row = obj(value)
  return {
    evidence: evidence(row.evidence),
    scope: scope(row.scope),
    rule: version(row.rule),
    attempts: integer(row.attempts),
    expected_attempts: optionalInteger(row.expected_attempts),
    coverage: coverage(row.coverage),
    coverage_ratio: optionalDecimal(row.coverage_ratio),
    actual_known_cost: decimal(row.actual_known_cost),
    reconciled_known_cost: decimal(row.reconciled_known_cost),
    revenue: optionalDecimal(row.revenue),
    actual_cost: optionalDecimal(row.actual_cost),
    estimated_cost: optionalDecimal(row.estimated_cost),
    reconciled_cost: optionalDecimal(row.reconciled_cost),
    reference_cost: optionalDecimal(row.reference_cost),
    actual_components: components(row.actual_components),
    estimated_components: components(row.estimated_components),
    bill_evidence: arrayOf(row.bill_evidence, MAX_EVIDENCE_ITEMS, evidence),
    gross_profit: optionalDecimal(row.gross_profit),
    gross_margin: optionalDecimal(row.gross_margin),
  }
}

function multiplier(value: unknown): FinanceMultiplier {
  const row = obj(value)
  return {
    numerator: decimal(row.numerator),
    denominator: decimal(row.denominator),
    included_requests: integer(row.included_requests),
    eligible_requests: integer(row.eligible_requests),
    minimum_samples: integer(row.minimum_samples),
    value: optionalDecimal(row.value),
    state: oneOf(row.state, MULTIPLIER_STATES) as FinanceMultiplierState,
    coverage: optionalDecimal(row.coverage),
    currency: currency(row.currency),
    benchmark_version: version(row.benchmark_version),
    group_id: text(row.group_id, 256),
    model: text(row.model, 256),
    purpose: text(row.purpose, 256),
    unit: unit(row.unit),
    provenance: provenance(row.provenance),
    window: window(row.window),
    real_coverage: optionalDecimal(row.real_coverage),
  }
}

function issue(value: unknown): FinanceIssue {
  const row = obj(value)
  return { evidence: evidence(row.evidence), reason: text(row.reason, 128) }
}

function conversion(value: unknown): FinanceConversion {
  const row = obj(value)
  return {
    evidence: evidence(row.evidence),
    original: money(row.original),
    converted: decimal(row.converted),
    rate: exchangeRate(row.rate),
  }
}

function advice(value: unknown): FinanceAdvice {
  const row = obj(value)
  return {
    kind: oneOf(row.kind, ADVICE_KINDS) as FinanceAdviceKind,
    evidence: arrayOf(row.evidence, MAX_EVIDENCE_ITEMS, evidence),
    windows: arrayOf(row.windows, MAX_SUGGESTIONS, window),
  }
}

function report(value: unknown): FinanceReport {
  const row = obj(value)
  return {
    provenance: provenance(row.provenance),
    currency: currency(row.currency),
    window: window(row.window),
    request_count: integer(row.request_count),
    attempt_count: integer(row.attempt_count),
    revenue: total(row.revenue),
    actual_cost: total(row.actual_cost),
    estimated_cost: total(row.estimated_cost),
    reconciled_cost: total(row.reconciled_cost),
    gross_profit: optionalDecimal(row.gross_profit),
    gross_margin: optionalDecimal(row.gross_margin),
    multiplier: multiplier(row.multiplier),
    requests: arrayOf(row.requests, MAX_REPORT_REQUESTS, requestResult),
    issues: arrayOf(row.issues, MAX_ISSUES, issue),
    conversions: arrayOf(row.conversions, MAX_CONVERSIONS, conversion),
    advice: arrayOf(row.advice, MAX_ADVICE, advice),
  }
}

function suggestion(value: unknown): FinanceSuggestion {
  const row = obj(value)
  return {
    kind: oneOf(row.kind, SUGGESTION_KINDS) as FinanceSuggestionKind,
    reason: text(row.reason, 128),
    evidence: arrayOf(row.evidence, MAX_EVIDENCE_ITEMS, evidence),
    window: window(row.window),
    requires_human_review: boolean(row.requires_human_review),
  }
}

function trafficObservation(value: unknown): FinanceTrafficObservation {
  const row = obj(value)
  return {
    basis: basis(row.basis),
    evidence: evidence(row.evidence),
    received_at: integer(row.received_at),
    window: window(row.window),
    upstream_calls: integer(row.upstream_calls),
    upstream_status_samples: integer(row.upstream_status_samples),
    upstream_429: integer(row.upstream_429),
    failed_attempts: integer(row.failed_attempts),
    channel_attempts: integer(row.channel_attempts),
    conflicting: boolean(row.conflicting),
    stale: boolean(row.stale),
    trial_passed: boolean(row.trial_passed),
  }
}

function trafficView(value: unknown): FinanceTrafficView {
  const row = obj(value)
  return {
    observation: trafficObservation(row.observation),
    complete: boolean(row.complete),
    stable_sample: boolean(row.stable_sample),
    suitability: text(row.suitability, 64),
  }
}

function sameWindow(a: FinanceWindow, b: FinanceWindow): boolean {
  return a.start === b.start && a.end === b.end
}

function sameScope(a: FinanceScope, b: FinanceScope): boolean {
  return (
    a.instance_id === b.instance_id &&
    a.binding_generation === b.binding_generation &&
    a.channel_id === b.channel_id &&
    a.group_id === b.group_id &&
    a.model === b.model &&
    a.purpose === b.purpose &&
    a.unit === b.unit &&
    sameWindow(a.window, b.window)
  )
}

function sameBasis(a: FinanceBasis, b: FinanceBasis): boolean {
  return sameScope(a.scope, b.scope) && a.upstream_model === b.upstream_model && a.currency === b.currency
}

function identifier(value: string): boolean {
  return TARGET.test(value) && !value.includes('://')
}

/**
 * 附属段只接收与当前详情同一个 Basis（完整 Scope/窗口、上游模型、币种与计费单位）
 * 以及同一窗口的观察；来源必须是独立的下游 `traffic-observation:` namespace。
 * 任何不符都置空整个观察，绝不影响已通过校验的财务金额与来源。
 */
function bindTraffic(
  value: unknown,
  detailBasis: FinanceBasis,
  asOf: number,
  financeSources: ReadonlySet<string>,
): FinanceTrafficView | null {
  if (value === null || value === undefined) return null
  let view: FinanceTrafficView
  try {
    view = trafficView(value)
  } catch {
    // 可选段的形状错误只丢弃该段；财务明细本身仍然有效。
    return null
  }
  if (view.complete !== false || view.stable_sample !== false || view.suitability !== TRAFFIC_SUITABILITY) {
    return null
  }
  const observation = view.observation
  const evidence = observation.evidence
  if (!sameBasis(observation.basis, detailBasis) || !sameWindow(observation.window, detailBasis.scope.window)) {
    return null
  }
  if (
    evidence.side !== 'downstream' ||
    !evidence.source.startsWith(TRAFFIC_SOURCE_PREFIX) ||
    !identifier(evidence.source.slice(TRAFFIC_SOURCE_PREFIX.length)) ||
    financeSources.has(evidence.source) ||
    evidence.instance_id !== detailBasis.scope.instance_id ||
    evidence.binding_generation !== detailBasis.scope.binding_generation ||
    !identifier(evidence.record_id)
  ) {
    return null
  }
  if (
    observation.received_at > asOf ||
    observation.upstream_status_samples > observation.upstream_calls ||
    observation.upstream_429 > observation.upstream_status_samples ||
    observation.failed_attempts > observation.channel_attempts ||
    observation.trial_passed
  ) {
    return null
  }
  return view
}

/** 观察专用建议必须引用附属段中同一来源与窗口，否则不显示该结论。 */
function suggestionIsBound(
  suggestion: FinanceSuggestion,
  observation: FinanceTrafficObservation | null,
): boolean {
  if (!OBSERVATION_SUGGESTION_KINDS.has(suggestion.kind)) return true
  if (observation === null) return false
  if (!sameWindow(suggestion.window, observation.window)) return false
  if (suggestion.evidence.length === 0) return false
  return suggestion.evidence.every(
    (entry) =>
      entry.side === observation.evidence.side &&
      entry.source === observation.evidence.source &&
      entry.instance_id === observation.evidence.instance_id &&
      entry.binding_generation === observation.evidence.binding_generation,
  )
}

export function parseDetail(value: unknown): FinanceDetail {
  const row = obj(value)
  const state = oneOf(row.state, STATES) as FinanceState
  const detailBasis = basis(row.basis)
  const asOf = integer(row.as_of)
  const evidenceList = arrayOf(row.evidence, MAX_EVIDENCE_ITEMS, evidence)
  const financeSources = new Set(evidenceList.map((entry) => entry.source))
  const traffic = bindTraffic(row.traffic, detailBasis, asOf, financeSources)
  const observation = traffic?.observation ?? null
  return {
    target: targetSelector(row.target),
    basis: detailBasis,
    authorization_revision: integer(row.authorization_revision),
    provenance: provenance(row.provenance),
    as_of: asOf,
    updated_at: integer(row.updated_at),
    frozen_at: integer(row.frozen_at),
    watermark: integer(row.watermark),
    scope_complete: boolean(row.scope_complete),
    state,
    report: row.report === null || row.report === undefined ? null : report(row.report),
    evidence: evidenceList,
    traffic,
    suggestions: arrayOf(row.suggestions, MAX_SUGGESTIONS, suggestion).filter((entry) =>
      suggestionIsBound(entry, observation),
    ),
  }
}

export function parseHome(value: unknown): FinanceHome {
  const row = obj(value)
  const items = arrayOf(row.items, MAX_HOME_ITEMS, parseDetail)
  if (items.length === 0) fail()
  // 首页响应本身不允许出现重复目标：同一稳定键只能出现一次。
  const seen = new Set<string>()
  for (const item of items) {
    if (seen.has(item.target)) fail()
    seen.add(item.target)
  }
  return { as_of: integer(row.as_of), items }
}

/**
 * 单详情/首页响应必须精确对应当次请求的目标集合：数量一致、每项都在请求里、且不重复。
 * 服务端可以按选择器排序，因此顺序不参与比较；缺失、重复、额外或错配一律 invalid_response。
 */
function assertExactTargets(requested: readonly string[], received: readonly string[]): void {
  if (received.length !== requested.length) fail()
  const expected = new Set(requested)
  const seen = new Set<string>()
  for (const target of received) {
    if (!expected.has(target) || seen.has(target)) fail()
    seen.add(target)
  }
}

function targetChoice(value: unknown): FinanceTargetChoice {
  const row = obj(value)
  const billingUnit = row.billing_unit
  if (billingUnit !== 'million_tokens' && billingUnit !== 'image') fail()
  return {
    selector: targetSelector(row.selector),
    instance_label: text(row.instance_label, 256),
    group_label: text(row.group_label, 256),
    requested_model_label: text(row.requested_model_label, 256),
    purpose: text(row.purpose, 256),
    billing_unit: billingUnit,
    currency: currency(row.currency),
    comparison_window: window(row.comparison_window),
  }
}

export function parseTargetPage(value: unknown): FinanceTargetPage {
  const row = obj(value)
  const items = arrayOf(row.items, MAX_TARGET_ITEMS, targetChoice)
  const seen = new Set<string>()
  for (const item of items) {
    if (seen.has(item.selector)) fail()
    seen.add(item.selector)
  }
  if (!('next_cursor' in row)) fail()
  const next = row.next_cursor
  if (next !== null && (typeof next !== 'string' || next.length === 0 || next.length > 600)) fail()
  return { items, next_cursor: next }
}

// ---- 传输 ----

function kindForStatus(status: number): FinanceErrorKind {
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  if (status === 422) return 'invalid'
  if (status === 503) return 'not_configured'
  return 'failed'
}

async function request(path: string, options: FinanceRequestOptions): Promise<unknown> {
  let response
  try {
    response = await sendProtected(`${FINANCE_BASE}${path}`, {
      timeoutMs: options.timeoutMs ?? DEFAULT_FINANCE_TIMEOUT_MS,
      signal: options.signal,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError) throw new FinanceApiError(error.failure)
    throw new FinanceApiError('network')
  }

  if (!response.ok) {
    // 403 不回显服务端正文；其余只取契约里的安全 message。
    const message = response.status === 403 ? undefined : readErrorMessage(response.text)
    throw new FinanceApiError(kindForStatus(response.status), response.status, message)
  }
  try {
    return JSON.parse(response.text)
  } catch {
    throw new FinanceApiError('invalid_response', response.status)
  }
}

function encodeTarget(target: string): string {
  if (!TARGET.test(target) || target.includes('://')) {
    throw new FinanceApiError('invalid', undefined, '目标选择器不合规')
  }
  return encodeURIComponent(target)
}

/**
 * GET /api/v1/finance/targets?limit=&cursor=
 * cursor 是服务端不透明位置：原样传入，由 URLSearchParams 只编码一次。
 */
export function fetchTargets(
  query: TargetQuery = {},
  options: FinanceRequestOptions = {},
): Promise<FinanceTargetPage> {
  const search = new URLSearchParams()
  if (query.limit !== undefined) {
    const limit = query.limit
    if (!Number.isInteger(limit) || limit < 1 || limit > TARGET_PAGE_MAX) {
      throw new FinanceApiError('invalid', undefined, '目标分页大小超出范围')
    }
    search.set('limit', String(limit))
  }
  if (query.cursor !== null && query.cursor !== undefined) {
    if (query.cursor.length === 0 || query.cursor.length > 600) {
      throw new FinanceApiError('invalid', undefined, '目标游标不合规')
    }
    // 只在这里编码一次；不接受调用方预编码的游标。
    search.set('cursor', query.cursor)
  }
  const suffix = search.toString() ? `?${search.toString()}` : ''
  return request(`/targets${suffix}`, options).then(parseTargetPage)
}

/**
 * GET /api/v1/finance/home?target=<selector>&target=...
 * 只接受 1–20 个唯一且合规的登记选择器；不做去重猜测、不补未返回的目标。
 */
export function fetchHome(
  targets: readonly string[],
  options: FinanceRequestOptions = {},
): Promise<FinanceHome> {
  if (targets.length === 0 || targets.length > MAX_SELECTED_TARGETS) {
    throw new FinanceApiError('invalid', undefined, '首页目标数量超出范围')
  }
  const unique = new Set(targets)
  if (unique.size !== targets.length) {
    throw new FinanceApiError('invalid', undefined, '首页目标重复')
  }
  const search = new URLSearchParams()
  for (const target of targets) search.append('target', encodeSearchTarget(target))
  return request(`/home?${search.toString()}`, options)
    .then(parseHome)
    .then((home) => {
      assertExactTargets(
        [...targets],
        home.items.map((item) => item.target),
      )
      return home
    })
}

function encodeSearchTarget(target: string): string {
  if (!TARGET.test(target) || target.includes('://')) {
    throw new FinanceApiError('invalid', undefined, '目标选择器不合规')
  }
  return target
}

/** GET /api/v1/finance/targets/{target}：单个登记目标的详情。 */
export function fetchDetail(
  target: string,
  options: FinanceRequestOptions = {},
): Promise<FinanceDetail> {
  return request(`/targets/${encodeTarget(target)}`, options)
    .then(parseDetail)
    .then((detail) => {
      // 单详情必须回显请求的那个选择器；否则视为错配，不返回任何值。
      if (detail.target !== target) fail()
      return detail
    })
}

/** 供组合式函数注入的接口集合；测试用同样形状的桩替换。 */
export interface FinanceApi {
  fetchTargets: typeof fetchTargets
  fetchHome: typeof fetchHome
  fetchDetail: typeof fetchDetail
}

export const financeApi: FinanceApi = { fetchTargets, fetchHome, fetchDetail }

// ---- 与文档的已知差异（以 21b6815 的 DTO 为准） ----
//
// 1. 组合根默认关闭财务读取（API_MANGER_FINANCE_READ_ENABLED 未设），返回 503；
//    503 同时覆盖 Disabled 与 Unavailable，界面统一显示“未开启或暂不可用”，不猜测原因。
// 2. 真实 HTTP 适配器固定 scope_complete=false（账本水位不是原生封窗证明），
//    因此首页/详情通常为 Insufficient，完整 total、毛利与倍率保持 null。
// 3. 目标选择器 GET 不返回金额、规则、来源、覆盖、成本、毛利或线上健康；
//    待办、最近上新、常用分组与最低报价没有权威端点，界面不伪造。
// 4. 选择器游标 v2:<anchor>:<skipped> 可能在不含任何已展示目标的页上仍返回续查位置
//    （跳过隐藏候选），所以“空页 + next_cursor”仍然可分页；界面只按服务端游标续查。
