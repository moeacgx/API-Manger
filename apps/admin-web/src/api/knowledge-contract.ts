// 授权知识条目与版本历史的固定 DTO 与严格解析。
// 契约：docs/knowledge-entry-index.md、knowledge_http.rs、store.rs、knowledge.rs、evidence.rs。
//
// 只接受固定枚举与结构化字段：未知字段、未知枚举、不安全整数、超限数组与异常范围整体拒绝，
// 不显示任何部分内容。列表只给定位键与头版本，不读取来源或详情；历史仅在条目来自本次列表时读取。
// 任一读结果都不构成写许可，条目键与显示内容也不能当作操作参数。

import {
  FLAGS,
  SOURCES,
  SUMMARIES,
  type EvidenceFlag,
  type EvidenceView,
} from './consultation-contract'

export type KnowledgeErrorKind =
  | 'unauthorized'
  | 'forbidden'
  | 'context_changed'
  | 'invalid'
  | 'unavailable'
  | 'invalid_response'
  | 'failed'
  | 'network'
  | 'timeout'
  | 'cancelled'

export class KnowledgeApiError extends Error {
  readonly kind: KnowledgeErrorKind
  readonly status?: number
  /** 服务端固定错误码（如 knowledge_not_configured），仅用于区分“未装配/暂不可用”文案。 */
  readonly code: string | undefined

  constructor(kind: KnowledgeErrorKind, status?: number, code?: string) {
    super(kind)
    this.name = 'KnowledgeApiError'
    this.kind = kind
    this.status = status
    this.code = code
  }
}

/** 列表与历史单页上限（后端 limit 1..=10）。 */
export const ENTRY_PAGE_LIMIT = 10
export const HISTORY_PAGE_LIMIT = 10
export const MAX_EVIDENCE = 32
export const MAX_QUALIFIED_REFS = 32

export const LESSONS = [
  'TrialDoesNotProveProfit',
  'CheckTraffic',
  'ReconcileCost',
  'ReviewQuality',
  'Unknown',
] as const
export const STATUSES = [
  'Hypothesis',
  'ObservedSupport',
  'Reviewed',
  'Invalidated',
  'NeedsCheck',
] as const
export const REASONS = [
  'AgentSuggestion',
  'EvidenceUpdate',
  'UserConfirmation',
  'EvidenceExpired',
  'Rollback',
] as const

export type Lesson = (typeof LESSONS)[number]
export type RevisionStatus = (typeof STATUSES)[number]
export type RevisionReason = (typeof REASONS)[number]

export interface KnowledgeEntryHead {
  entry: string
  head: number
}
export interface KnowledgeEntriesPage {
  items: KnowledgeEntryHead[]
  next: string | null
}
export interface RevisionChangeView {
  lesson: Lesson
  status: RevisionStatus
  reason: RevisionReason
}
export interface EvidenceRefView {
  id: string
  version: number
}
export interface KnowledgeRevisionDetails {
  change: RevisionChangeView
  rollbackOf: number | null
  evidenceVersion: number
  evidence: EvidenceView[]
  flags: EvidenceFlag[]
  qualifiedRefs: EvidenceRefView[]
}
export interface KnowledgeRevisionView {
  number: number
  businessVersion: number
  createdAt: number
  details: KnowledgeRevisionDetails | null
}
export interface KnowledgeHistoryPage {
  head: number
  through: number
  revisions: KnowledgeRevisionView[]
}

const ID = /^[A-Za-z0-9_:-]{1,96}$/
const INSTANCE = /^[1-9][0-9]*$/

function bad(): never {
  throw new KnowledgeApiError('invalid_response')
}
function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
function rec(
  value: unknown,
  required: readonly string[],
  optional: readonly string[] = [],
): Record<string, unknown> {
  if (!isRecord(value)) return bad()
  const keys = Object.keys(value)
  if (!required.every((key) => keys.includes(key))) return bad()
  if (!keys.every((key) => required.includes(key) || optional.includes(key))) return bad()
  return value
}
function int(value: unknown, min = 0): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < min) return bad()
  return value
}
function id(value: unknown): string {
  return typeof value === 'string' && ID.test(value) ? value : bad()
}
function instanceId(value: unknown): string {
  if (typeof value !== 'string' || !INSTANCE.test(value) || !Number.isSafeInteger(Number(value))) return bad()
  return value
}
function pick<T extends string>(value: unknown, allowed: readonly T[]): T {
  const found = allowed.find((item) => item === value)
  return found === undefined ? bad() : found
}
function many<T>(value: unknown, max: number, parse: (item: unknown) => T): T[] {
  if (!Array.isArray(value) || value.length > max) return bad()
  return value.map(parse)
}

/** 知识条目/选择器/游标接受的知识 Id：1–96 字节 ASCII 字母、数字、下划线、短横线或冒号。 */
export function isKnowledgeId(value: unknown): value is string {
  return typeof value === 'string' && ID.test(value)
}

function parseWindow(value: unknown): EvidenceView['window'] {
  if (value === null) return null
  const window = rec(value, ['start', 'end'])
  const start = int(window.start)
  const end = int(window.end)
  if (start > end) return bad()
  return { start, end }
}

function parseEvidenceItem(value: unknown): EvidenceView {
  const item = rec(value, ['reference', 'source', 'resource', 'scope', 'window', 'observed_at', 'coverage', 'summary'])
  const reference = rec(item.reference, ['id', 'version'])
  // 四段 scope 只是本条目目录命名空间的稳定引用，不是业务操作参数；这里只做结构校验，不绑定选择器。
  const scope = rec(item.scope, ['instance', 'channel', 'group', 'model'])
  instanceId(scope.instance)
  id(scope.channel)
  id(scope.group)
  id(scope.model)
  const window = parseWindow(item.window)
  const observedAt = item.observed_at === null ? null : int(item.observed_at)
  if (window !== null && observedAt !== null && window.end > observedAt) return bad()
  return {
    id: id(reference.id),
    version: int(reference.version, 1),
    resource: id(item.resource),
    source: pick(item.source, SOURCES),
    summary: pick(item.summary, SUMMARIES),
    window,
    observedAt,
    coverage: item.coverage === null ? null : int(item.coverage),
  }
}

function parseAssessment(value: unknown): { evidence: EvidenceView[]; flags: EvidenceFlag[] } {
  const assessment = rec(value, ['evidence', 'flags'])
  const evidence = many(assessment.evidence, MAX_EVIDENCE, parseEvidenceItem)
  const flags = many(assessment.flags, FLAGS.length, (flag) => pick(flag, FLAGS))
  if (new Set(evidence.map((item) => item.id)).size !== evidence.length) return bad()
  if (new Set(flags).size !== flags.length) return bad()
  return { evidence, flags }
}

function parseDetails(value: unknown): KnowledgeRevisionDetails {
  const details = rec(value, ['change', 'rollback_of', 'evidence_version', 'evidence', 'qualified_refs'])
  const change = rec(details.change, ['lesson', 'status', 'reason'])
  const revisionChange: RevisionChangeView = {
    lesson: pick(change.lesson, LESSONS),
    status: pick(change.status, STATUSES),
    reason: pick(change.reason, REASONS),
  }
  const rollbackOf = details.rollback_of === null ? null : int(details.rollback_of, 1)
  const evidenceVersion = int(details.evidence_version, 1)
  const assessment = parseAssessment(details.evidence)
  const qualifiedRefs = many(details.qualified_refs, MAX_QUALIFIED_REFS, (entry) => {
    const ref = rec(entry, ['id', 'version'])
    return { id: id(ref.id), version: int(ref.version, 1) }
  })
  if (new Set(qualifiedRefs.map((ref) => ref.id)).size !== qualifiedRefs.length) return bad()
  return {
    change: revisionChange,
    rollbackOf,
    evidenceVersion,
    evidence: assessment.evidence,
    flags: assessment.flags,
    qualifiedRefs,
  }
}

/**
 * 条目列表：`next` 只能是本页最后一个可见键；有 `next` 时本页必须恰好满页。
 * 键与头版本之外不读取任何字段。
 */
export function parseKnowledgeEntries(value: unknown, limit: number): KnowledgeEntriesPage {
  const page = rec(value, ['items', 'next'])
  const items = many(page.items, limit, (entry) => {
    const item = rec(entry, ['entry', 'head'])
    return { entry: id(item.entry), head: int(item.head, 1) }
  })
  if (new Set(items.map((item) => item.entry)).size !== items.length) return bad()
  const next = page.next === null ? null : id(page.next)
  if (next !== null && (items.length !== limit || items[items.length - 1]?.entry !== next)) return bad()
  return { items, next }
}

/**
 * 历史一页：通过 after/through/limit 绑定请求。首屏 through 由服务端给出并固定为浏览边界；
 * 后续页必须带同一 through，修订号严格递增且落在 (after, through]。
 */
export function parseKnowledgeHistory(
  value: unknown,
  expected: { after: number; through: number | null; limit: number },
): KnowledgeHistoryPage {
  const page = rec(value, ['head', 'through', 'revisions'])
  // 列表只暴露 head>0 的条目，历史头版本至少为 1。
  const head = int(page.head, 1)
  const through = int(page.through, 0)
  if (through > head) return bad()
  if (expected.through !== null && through !== expected.through) return bad()
  const revisions = many(page.revisions, expected.limit, (entry) => {
    const revision = rec(entry, ['number', 'business_version', 'created_at', 'details'])
    const number = int(revision.number, 1)
    const businessVersion = int(revision.business_version, 1)
    const createdAt = int(revision.created_at, 0)
    const details = revision.details === null ? null : parseDetails(revision.details)
    // 回退形成的新修订只能引用更早的源版本。
    if (details !== null && details.rollbackOf !== null && details.rollbackOf >= number) return bad()
    return { number, businessVersion, createdAt, details }
  })
  for (let index = 0; index < revisions.length; index++) {
    const revision = revisions[index]!
    if (revision.number <= expected.after || revision.number > through) return bad()
    if (index > 0 && revision.number <= revisions[index - 1]!.number) return bad()
  }
  return { head, through, revisions }
}
