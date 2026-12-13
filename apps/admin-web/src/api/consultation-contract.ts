// 运营助手咨询的固定 DTO 与严格解析（契约：docs/ops-assistant.md「运营咨询后端」、consultation_http.rs）。
// 只接受固定枚举与结构化字段：未知字段、越界值、与请求目标或版本不符的响应整体拒绝，不显示任何部分内容。

export type ConsultationErrorKind =
  | 'unauthorized' | 'forbidden' | 'context_changed' | 'expired' | 'evidence_insufficient'
  | 'invalid' | 'unavailable' | 'invalid_response' | 'failed' | 'network' | 'timeout' | 'cancelled'

export class ConsultationApiError extends Error {
  readonly kind: ConsultationErrorKind
  readonly status?: number

  constructor(kind: ConsultationErrorKind, status?: number) {
    super(kind)
    this.name = 'ConsultationApiError'
    this.kind = kind
    this.status = status
  }
}

export const MAX_EVIDENCE = 32
export const MAX_EVENTS = 20
export const INTENTS = ['overview', 'quality', 'traffic', 'cost', 'history', 'routing', 'intake', 'cleanup'] as const
export const SOURCES = ['ModelTrial', 'CatalogTrial', 'NewApiMaoTraffic', 'ReconciledCost', 'Estimate', 'ManualRecord', 'Simulation'] as const
export const SUMMARIES = ['Available', 'Unavailable', 'Profitable', 'LossMaking', 'CostReconciled', 'CostEstimated', 'HumanObservation', 'Unknown'] as const
export const FLAGS = ['Missing', 'Unknown', 'TimeUnknown', 'Stale', 'LowCoverage', 'Contradictory', 'DifferentBasis', 'Simulated', 'UnverifiedSource'] as const
export const HISTORY_STATUSES = ['available', 'partial', 'no_matching_events', 'not_authorized', 'unavailable'] as const
export const PROVIDER_FAILURES = ['disabled', 'deadline', 'invalid_output', 'budget_exceeded', 'failed'] as const
export const PREVIEW_REASONS = ['catalog_scope_not_downstream', 'independent_action_permission_unconfigured'] as const
const UNAVAILABLE_SOURCES = ['production_traffic', 'reconciled_finance', 'operation_history']

export type Intent = (typeof INTENTS)[number]
export type EvidenceSource = (typeof SOURCES)[number]
export type EvidenceSummary = (typeof SUMMARIES)[number]
export type EvidenceFlag = (typeof FLAGS)[number]
export type HistoryStatus = (typeof HISTORY_STATUSES)[number]
export type ProviderFailure = (typeof PROVIDER_FAILURES)[number]
export type PreviewReason = (typeof PREVIEW_REASONS)[number]

export interface TargetChoice {
  selector: string
  businessVersion: number
}
export interface TargetsPage {
  targets: TargetChoice[]
  next: string | null
}
export interface EvidenceView {
  id: string
  version: number
  resource: string
  source: EvidenceSource
  summary: EvidenceSummary
  window: { start: number; end: number } | null
  observedAt: number | null
  coverage: number | null
}
export interface HistoryEvent {
  reference: string
  action: 'enqueue' | 'cancel'
  occurredAtUs: number
}
export interface OperationHistoryView {
  status: HistoryStatus
  window: { startUs: number; endUs: number } | null
  events: HistoryEvent[]
}
export interface Consultation {
  selector: string
  businessVersion: number
  evidenceVersion: number
  intent: Intent
  status: 'explained' | 'manual_review'
  explanation: string
  evidence: EvidenceView[]
  flags: EvidenceFlag[]
  previewReason: PreviewReason
  providerFailure: ProviderFailure | null
  /** 模型的有界纯文本补充说明：与权威证据解释并列，不是证据；老回执缺字段时为 null。 */
  modelExplanation: string | null
  history: OperationHistoryView
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/
const ID = /^[A-Za-z0-9_:-]{1,96}$/
const INSTANCE = /^[1-9][0-9]*$/

function bad(): never {
  throw new ConsultationApiError('invalid_response')
}
function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
}
function rec(v: unknown, required: readonly string[], optional: readonly string[] = []): Record<string, unknown> {
  if (!isRecord(v)) return bad()
  const keys = Object.keys(v)
  if (!required.every((k) => keys.includes(k)) || !keys.every((k) => required.includes(k) || optional.includes(k))) return bad()
  return v
}
function int(v: unknown, min = 0): number {
  if (typeof v !== 'number' || !Number.isSafeInteger(v) || v < min) return bad()
  return v
}
function pick<T extends string>(v: unknown, allowed: readonly T[]): T {
  const found = allowed.find((item) => item === v)
  return found === undefined ? bad() : found
}
function id(v: unknown): string {
  return typeof v === 'string' && ID.test(v) ? v : bad()
}
export function isSelector(v: unknown): v is string {
  return typeof v === 'string' && UUID.test(v)
}
function many<T>(v: unknown, max: number, parse: (item: unknown) => T): T[] {
  if (!Array.isArray(v) || v.length > max) return bad()
  return v.map(parse)
}

/** 目标页：next 只能是本页最后一个可见项；有 next 时本页必须恰好满页。 */
export function parseTargets(value: unknown, limit: number): TargetsPage {
  const r = rec(value, ['targets', 'next'])
  const targets = many(r.targets, limit, (item) => {
    const t = rec(item, ['selector', 'business_version', 'scope', 'label'])
    if (t.scope !== 'catalog_trial' || t.label !== '目录试测登记') return bad()
    if (!isSelector(t.selector)) return bad()
    return { selector: t.selector, businessVersion: int(t.business_version, 1) }
  })
  if (new Set(targets.map((t) => t.selector)).size !== targets.length) return bad()
  const next = r.next === null ? null : isSelector(r.next) ? r.next : bad()
  if (next !== null && (targets.length !== limit || targets[targets.length - 1]?.selector !== next)) return bad()
  return { targets, next }
}

function parseEvidence(item: unknown, key: string): EvidenceView {
  const r = rec(item, ['reference', 'source', 'resource', 'scope', 'window', 'observed_at', 'coverage', 'summary'])
  const ref = rec(r.reference, ['id', 'version'])
  const scope = rec(r.scope, ['instance', 'channel', 'group', 'model'])
  // 四段键只是本目标的目录命名空间稳定引用，不是业务操作参数；与所选目标不符即拒绝。
  if (typeof scope.instance !== 'string' || !INSTANCE.test(scope.instance)) return bad()
  if (scope.channel !== `catalog-trial:${key}` || scope.group !== `catalog-group:${key}` || scope.model !== `catalog-model:${key}`) return bad()
  let span: EvidenceView['window'] = null
  if (r.window !== null) {
    const w = rec(r.window, ['start', 'end'])
    span = { start: int(w.start), end: int(w.end) }
    if (span.start > span.end) return bad()
  }
  const observedAt = r.observed_at === null ? null : int(r.observed_at)
  if (span !== null && observedAt !== null && span.end > observedAt) return bad()
  return {
    id: id(ref.id),
    version: int(ref.version, 1),
    resource: id(r.resource),
    source: pick(r.source, SOURCES),
    summary: pick(r.summary, SUMMARIES),
    window: span,
    observedAt,
    coverage: r.coverage === null ? null : int(r.coverage),
  }
}

function parseHistory(value: unknown): OperationHistoryView {
  const r = rec(value, ['scope', 'downstream_status', 'status', 'events'], ['window'])
  if (r.scope !== 'catalog_trial' || r.downstream_status !== 'unavailable') return bad()
  const status = pick(r.status, HISTORY_STATUSES)
  let span: OperationHistoryView['window'] = null
  if (r.window !== null && r.window !== undefined) {
    const w = rec(r.window, ['start_us', 'end_us'])
    span = { startUs: int(w.start_us), endUs: int(w.end_us) }
    if (span.startUs >= span.endUs) return bad()
  }
  const events = many(r.events, MAX_EVENTS, (item): HistoryEvent => {
    const e = rec(item, ['reference', 'action', 'occurred_at_us'])
    const reference = id(e.reference)
    if (!reference.startsWith('quality-operation:')) return bad()
    return { reference, action: pick(e.action, ['enqueue', 'cancel'] as const), occurredAtUs: int(e.occurred_at_us) }
  })
  const unreadable = status === 'not_authorized' || status === 'unavailable'
  // 未获准/不可用没有窗口也没有事件；其余状态必须带窗口。无匹配时不得有事件，available 至少有一条。
  if (unreadable ? span !== null || events.length > 0 : span === null) return bad()
  if (status === 'no_matching_events' && events.length > 0) return bad()
  if (status === 'available' && events.length === 0) return bad()
  if (new Set(events.map((e) => e.reference)).size !== events.length) return bad()
  if (span !== null) {
    const { startUs, endUs } = span
    const ok = events.every((e, i) => e.occurredAtUs >= startUs && e.occurredAtUs <= endUs && (i === 0 || e.occurredAtUs >= events[i - 1]!.occurredAtUs))
    if (!ok) return bad()
  }
  return { status, window: span, events }
}

export const MAX_MODEL_EXPLANATION_CHARS = 1200

/** 模型补充说明：可选、至多 1200 个字符的纯文本（允许换行与制表）；空白按缺失处理，其他控制字符整体拒绝。 */
function parseModelExplanation(v: unknown): string | null {
  if (v === undefined || v === null) return null
  if (typeof v !== 'string') return bad()
  const chars = [...v]
  if (chars.length > MAX_MODEL_EXPLANATION_CHARS) return bad()
  if (chars.some((ch) => /\p{Cc}/u.test(ch) && ch !== '\n' && ch !== '\t')) return bad()
  return v.trim().length === 0 ? null : v
}

/** 咨询响应：绑定本轮 selector 与业务版本；preview 在当前合同恒为 null，非空即视为契约不符。 */
export function parseConsultation(value: unknown, expected: { selector: string; businessVersion: number }): Consultation {
  const r = rec(value, [
    'selector', 'business_version', 'evidence_version', 'intent', 'status', 'explanation',
    'assessment', 'unavailable_sources', 'preview', 'preview_reason', 'provider_failure', 'operation_history',
  ], ['model_explanation'])
  if (r.selector !== expected.selector || r.business_version !== expected.businessVersion) return bad()
  if (r.preview !== null) return bad()
  if (!Array.isArray(r.unavailable_sources) || r.unavailable_sources.join('|') !== UNAVAILABLE_SOURCES.join('|')) return bad()
  const a = rec(r.assessment, ['evidence', 'flags'])
  const evidence = many(a.evidence, MAX_EVIDENCE, (item) => parseEvidence(item, expected.selector))
  const flags = many(a.flags, FLAGS.length, (flag) => pick(flag, FLAGS))
  if (new Set(evidence.map((e) => e.id)).size !== evidence.length || new Set(flags).size !== flags.length) return bad()
  if (typeof r.explanation !== 'string' || r.explanation.length === 0 || r.explanation.length > 300) return bad()
  return {
    selector: expected.selector,
    businessVersion: expected.businessVersion,
    evidenceVersion: int(r.evidence_version, 1),
    intent: pick(r.intent, INTENTS),
    status: pick(r.status, ['explained', 'manual_review'] as const),
    explanation: r.explanation,
    evidence,
    flags,
    previewReason: pick(r.preview_reason, PREVIEW_REASONS),
    providerFailure: r.provider_failure === null ? null : pick(r.provider_failure, PROVIDER_FAILURES),
    history: parseHistory(r.operation_history),
    modelExplanation: parseModelExplanation(r.model_explanation),
  }
}
