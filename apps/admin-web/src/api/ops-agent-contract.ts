// 运营助手工作台的固定 DTO 与严格解析（契约：.tmp/agent-workspace-20261206/contract.md）。
//
// 只接受固定枚举与结构化字段：未知字段、未知枚举、越界值、与请求不符的目标、
// 阶段或版本整体拒绝，不显示任何部分内容。读写返回都不带缓存，失败只按固定码解释。
// 这里不接受聊天文本、目录试测 selector 或任何本地推断作为写入对象。

export type OpsAgentErrorKind =
  | 'unauthorized'
  | 'forbidden'
  | 'expired'
  | 'context_changed'
  | 'invalid_input'
  | 'unavailable'
  | 'invalid_response'
  | 'failed'
  | 'network'
  | 'timeout'
  | 'cancelled'
  /** 写请求可能已到达服务端，但结果无法确认；必须读回历史核对，不能重试或标成功。 */
  | 'unknown_write'

export class OpsAgentApiError extends Error {
  readonly kind: OpsAgentErrorKind
  readonly status?: number
  readonly code?: string

  constructor(kind: OpsAgentErrorKind, status?: number, code?: string) {
    super(kind)
    this.name = 'OpsAgentApiError'
    this.kind = kind
    this.status = status
    this.code = code
  }
}

export const RUN_STATUSES = ['previewed', 'awaiting_approval', 'queued', 'rejected', 'expired'] as const
export const BINDING_STATUSES = [
  'queued',
  'running',
  'retryable',
  'readback',
  'succeeded',
  'review',
  'cancelled',
] as const
export const RUN_EVENT_KINDS = [
  'matched',
  'tags_checked',
  'group_proposed',
  'submitted',
  'approved',
  'rejected',
] as const
export const PREVIEW_TTL_OPTIONS = [15, 30, 60] as const

export type RunStatus = (typeof RUN_STATUSES)[number]
export type BindingStatus = (typeof BINDING_STATUSES)[number]
export type RunEventKind = (typeof RUN_EVENT_KINDS)[number]
export type PreviewTtlMinutes = (typeof PREVIEW_TTL_OPTIONS)[number]
export type RunAction = 'submit' | 'approve' | 'reject'

export const CANDIDATE_LIMIT = 20
export const RUN_LIMIT = 30
export const SETTING_LIMIT = 64
export const MAX_RUN_EVENTS = 32
export const MAX_TAGS = 32

export interface JobRef {
  jobId: string
  ruleId: string
  ruleVersion: number
  planVersion: number
  instanceId: number
  lineId: string
  modelKey: string
  targetInstance: string
  targetGroup: string
  confirmedTags: string[]
  /** 只表示这是已有待确认任务的引用；不是已完成分配或写入。 */
  simulated: true
}

export interface RunEvent {
  kind: RunEventKind
  /** 服务端 RFC 3339 原值；展示层只格式化，不据此推断执行完成。 */
  at: string
}

export interface Run {
  id: string
  revision: number
  status: RunStatus
  createdAt: string
  expiresAt: string
  job: JobRef
  events: RunEvent[]
  /** 本次运行所绑定的原审批版本；未绑定为 null。 */
  approvalVersion: number | null
  /** 只来自该运行所绑定的原审批版本；执行进展不制造历史事件。 */
  bindingStatus: BindingStatus | null
}

export interface CandidatesPage {
  items: JobRef[]
  truncated: boolean
}
export interface RunsPage {
  items: Run[]
  truncated: boolean
}
export interface AgentSetting {
  instanceId: string
  instanceLabel: string
  enabled: boolean
  previewTtlMinutes: PreviewTtlMinutes
  revision: number
  canManage: boolean
}
export interface SettingsPage {
  items: AgentSetting[]
  truncated: boolean
}

const INVALID_ID = /[^A-Za-z0-9_.:/-]/
const INSTANCE = /^[1-9][0-9]{0,18}$/
const RFC3339 = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?(?:Z|[+-]\d{2}:\d{2})$/
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/

function bad(): never {
  throw new OpsAgentApiError('invalid_response')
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
function bool(value: unknown): boolean {
  return typeof value === 'boolean' ? value : bad()
}
function identifier(value: unknown): string {
  return typeof value === 'string' && value.length >= 1 && value.length <= 200 && !INVALID_ID.test(value)
    ? value : bad()
}
function text(value: unknown, max: number): string {
  if (typeof value !== 'string' || value.length === 0 || value.length > max || CONTROL.test(value)) return bad()
  return value
}
function targetName(value: unknown): string {
  if (typeof value !== 'string' || value.trim().length === 0 || CONTROL.test(value)
    || [...value].length > 200 || new TextEncoder().encode(value).length > 256) return bad()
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
function instant(value: unknown): string {
  if (typeof value !== 'string' || !RFC3339.test(value)) return bad()
  if (!Number.isFinite(Date.parse(value))) return bad()
  return value
}
function instanceIdNumber(value: unknown): number {
  return int(value, 1)
}
function settingInstanceId(value: unknown): string {
  if (typeof value === 'number') {
    if (!Number.isSafeInteger(value) || value < 1) return bad()
    return String(value)
  }
  if (typeof value === 'string' && INSTANCE.test(value)) return value
  return bad()
}
function previewTtl(value: unknown): PreviewTtlMinutes {
  const found = PREVIEW_TTL_OPTIONS.find((item) => item === value)
  return found === undefined ? bad() : found
}

/** 任务引用：字段与固定枚举之外不接受任何内容；simulated 必须是 true。 */
export function parseJobRef(value: unknown): JobRef {
  const job = rec(value, [
    'job_id',
    'rule_id',
    'rule_version',
    'plan_version',
    'instance_id',
    'line_id',
    'model_key',
    'target_instance',
    'target_group',
    'confirmed_tags',
    'simulated',
  ])
  if (job.simulated !== true) return bad()
  const confirmedTags = many(job.confirmed_tags, MAX_TAGS, (tag) => text(tag, 64))
  if (new Set(confirmedTags).size !== confirmedTags.length) return bad()
  return {
    jobId: identifier(job.job_id),
    ruleId: identifier(job.rule_id),
    ruleVersion: int(job.rule_version, 1),
    planVersion: int(job.plan_version, 1),
    instanceId: instanceIdNumber(job.instance_id),
    lineId: identifier(job.line_id),
    modelKey: identifier(job.model_key),
    targetInstance: targetName(job.target_instance),
    targetGroup: targetName(job.target_group),
    confirmedTags,
    simulated: true,
  }
}

/** 队列状态必须与阶段一致：只有 queued 运行才可能报告模拟绑定进展。 */
function parseRunStatus(value: unknown, approvalVersion: number | null, bindingStatus: BindingStatus | null): RunStatus {
  const status = pick(value, RUN_STATUSES)
  if (status === 'queued' ? approvalVersion === null : approvalVersion !== null || bindingStatus !== null) return bad()
  return status
}

export function parseRun(value: unknown): Run {
  const run = rec(value, [
    'id',
    'revision',
    'status',
    'created_at',
    'expires_at',
    'job',
    'events',
    'approval_version',
    'binding_status',
  ])
  const createdAt = instant(run.created_at)
  const expiresAt = instant(run.expires_at)
  if (Date.parse(expiresAt) <= Date.parse(createdAt)) return bad()
  const approvalVersion = run.approval_version === null ? null : int(run.approval_version, 1)
  const bindingStatus = run.binding_status === null ? null : pick(run.binding_status, BINDING_STATUSES)
  const status = parseRunStatus(run.status, approvalVersion, bindingStatus)
  const events = many(run.events, MAX_RUN_EVENTS, (entry): RunEvent => {
    const event = rec(entry, ['kind', 'at'])
    const at = instant(event.at)
    if (Date.parse(at) < Date.parse(createdAt)) return bad()
    return { kind: pick(event.kind, RUN_EVENT_KINDS), at }
  })
  return {
    id: identifier(run.id),
    revision: int(run.revision, 1),
    status,
    createdAt,
    expiresAt,
    job: parseJobRef(run.job),
    events,
    approvalVersion,
    bindingStatus,
  }
}

/** 候选列表：最多 20 条，按 job_id 去重；truncated 是服务端事实，不由前端推断。 */
export function parseCandidates(value: unknown): CandidatesPage {
  const page = rec(value, ['items', 'truncated'])
  const items = many(page.items, CANDIDATE_LIMIT, parseJobRef)
  if (new Set(items.map((item) => item.jobId)).size !== items.length) return bad()
  return { items, truncated: bool(page.truncated) }
}

/** 运行历史：最多 30 条，按 (created_at,id) 倒序；只列当前实例可读的安全记录。 */
export function parseRuns(value: unknown): RunsPage {
  const page = rec(value, ['items', 'truncated'])
  const items = many(page.items, RUN_LIMIT, parseRun)
  if (new Set(items.map((item) => item.id)).size !== items.length) return bad()
  for (let index = 1; index < items.length; index++) {
    const previous = items[index - 1]!
    const current = items[index]!
    const previousTime = Date.parse(previous.createdAt)
    const currentTime = Date.parse(current.createdAt)
    if (previousTime < currentTime) return bad()
    if (previousTime === currentTime && previous.id <= current.id) return bad()
  }
  return { items, truncated: bool(page.truncated) }
}

export function parseSetting(value: unknown): AgentSetting {
  const setting = rec(value, [
    'instance_id',
    'instance_label',
    'enabled',
    'preview_ttl_minutes',
    'revision',
    'can_manage',
  ])
  return {
    instanceId: settingInstanceId(setting.instance_id),
    instanceLabel: text(setting.instance_label, 200),
    enabled: bool(setting.enabled),
    previewTtlMinutes: previewTtl(setting.preview_ttl_minutes),
    revision: int(setting.revision, 0),
    canManage: bool(setting.can_manage),
  }
}

export function parseSettings(value: unknown): SettingsPage {
  const page = rec(value, ['items', 'truncated'])
  const items = many(page.items, SETTING_LIMIT, parseSetting)
  if (new Set(items.map((item) => item.instanceId)).size !== items.length) return bad()
  return { items, truncated: bool(page.truncated) }
}

function sameJob(left: JobRef, right: JobRef): boolean {
  return (
    left.jobId === right.jobId &&
    left.ruleId === right.ruleId &&
    left.ruleVersion === right.ruleVersion &&
    left.planVersion === right.planVersion &&
    left.instanceId === right.instanceId &&
    left.lineId === right.lineId &&
    left.modelKey === right.modelKey &&
    left.targetInstance === right.targetInstance &&
    left.targetGroup === right.targetGroup &&
    left.confirmedTags.join('\u0000') === right.confirmedTags.join('\u0000')
  )
}

export interface PreviewExpectation {
  kind: 'preview'
  job: JobRef
}
export interface TransitionExpectation {
  kind: 'transition'
  action: RunAction
  runId: string
  expectedRevision: number
}
export type WriteExpectation = PreviewExpectation | TransitionExpectation

/**
 * 写响应：成功 HTTP 状态之外还要核对目标、阶段和修订版本。
 * - preview：同一 job、阶段 previewed；
 * - submit：同一 run、阶段 awaiting_approval、revision = expected + 1；
 * - approve：同一 run、阶段 queued、rev + 1、已有审批版本；
 * - reject：同一 run、阶段 rejected、rev + 1，不产生原业务审批或绑定版本。
 */
export function parseWriteRun(value: unknown, expected: WriteExpectation): Run {
  const run = parseRun(value)
  if (expected.kind === 'preview') {
    if (run.status !== 'previewed' || !sameJob(run.job, expected.job)) return bad()
    return run
  }
  if (run.id !== expected.runId || run.revision !== expected.expectedRevision + 1) return bad()
  if (expected.action === 'submit' && run.status !== 'awaiting_approval') return bad()
  if (expected.action === 'approve') {
    if (run.status !== 'queued' || run.approvalVersion === null) return bad()
  }
  if (expected.action === 'reject' && run.status !== 'rejected') return bad()
  return run
}

export interface SettingExpectation {
  instanceId: string
  enabled: boolean
  previewTtlMinutes: PreviewTtlMinutes
  expectedRevision: number
}

/** 设置写响应必须回显同一实例、同一值，并且 revision = expected + 1。 */
export function parseWriteSetting(value: unknown, expected: SettingExpectation): AgentSetting {
  const setting = parseSetting(value)
  if (setting.instanceId !== expected.instanceId) return bad()
  if (setting.enabled !== expected.enabled) return bad()
  if (setting.previewTtlMinutes !== expected.previewTtlMinutes) return bad()
  if (setting.revision !== expected.expectedRevision + 1) return bad()
  return setting
}
