// 渠道入库客户端：同源 /api/v1/intake，字段与错误码以后端分支
// docs/intake-api.md（Issue #3 实现）为准，共享契约见
// .tmp/m1-kickoff-2026-12-02/issue-03-contract.md。
//
// 约定：
// - 身份来自同源 HttpOnly 会话 cookie，由浏览器自动携带；读取同样需要会话。
//   客户端不读取、不存储、不回显任何凭据，请求不带 Authorization 头（传输层见 http.ts）。
// - 401 会结束当前会话代际并取消在途请求；403 保留会话，由调用方显示权限不足。
// - 不提供任何 mock 回退：请求失败就按错误返回，由界面显示真实状态。
// - 请求与响应使用 snake_case；倍率是精确十进制字符串，这里只透传，不补 0。
// - 写入规则必须带 expected_version：版本不一致返回 409，不覆盖服务端内容。
// - 预览与入队由后端重新计算资格；界面展示的原因码来自服务端，不自行推断。

import { readErrorMessage, sendProtected, TransportError } from './http'

export const INTAKE_BASE = '/api/v1/intake'
export const DEFAULT_INTAKE_TIMEOUT_MS = 8000

export type MatchMode = 'any' | 'all'

export type JobStatus =
  | 'queued'
  | 'running'
  | 'passed_pending_confirmation'
  | 'failed'
  | 'blocked'
  | 'not_applicable'

/** 任务来源：规则入队或目录手动选模；两者执行同一套目录资格校验。 */
export type JobSource = 'rule' | 'manual'

export type TestCheck = 'availability' | 'text_authenticity' | 'image'

/**
 * 测试方案：key 与 version 不可变，同版本改内容后端返回 409。
 * rounds 为 1–20；checks 为不重复的本期测项。
 */
export interface TestPlan {
  key: string
  version: number
  executor: string
  rounds: number
  checks: TestCheck[]
}

/** 目标：稳定身份字符串，仅用于分类和冲突检查，不在本期写入下游。 */
export interface RuleTarget {
  instance_id: string
  group_id: string | null
}

export interface IntakeRule {
  id: string
  version: number
  /** 逻辑删除的规则仍可能在历史任务里被引用。 */
  deleted?: boolean
  name: string
  enabled: boolean
  tag_keys: string[]
  match_mode: MatchMode
  /** 允许“有证据的 Agent 建议标签”先试测；从不授权同步。 */
  allow_suggested_tags: boolean
  min_multiplier?: string | null
  max_multiplier: string | null
  plan: TestPlan
  target: RuleTarget
}

/** 新建规则必须停用：传 enabled=true 后端返回 422。 */
export interface CreateRuleInput {
  name: string
  tag_keys: string[]
  match_mode: MatchMode
  allow_suggested_tags: boolean
  min_multiplier?: string | null
  max_multiplier: string | null
  plan: TestPlan
  target: RuleTarget
  enabled?: false
}

/** PUT 接收 { expected_version, rule: {完整规则字段} }。 */
export interface UpdateRuleInput {
  expected_version: number
  rule: Omit<IntakeRule, 'id' | 'version' | 'deleted'>
}

/** 候选线路身份；后端还会带站点/分组名称、上架与授权状态、版本与标签。 */
export interface Candidate {
  listed?: boolean
  group_listed?: boolean
  quote_id?: string | null
  quote?: {
    nominal_multiplier: string | null
    already_effective: boolean
    paid_cny: string | null
    credited_usd: string | null
    currency: string | null
    billing_unit: string | null
    valid_until: string | null
  }
  confirmed_tags?: string[]
  line_id: string
  site_id: string
  group_id: string
  model_key: string
  model_name?: string
  site_name?: string
  group_name?: string
  /** 后续的站点/分组/线路版本、报价 ID、标签等增量字段原样保留。 */
  [key: string]: unknown
}

export interface PreviewItem {
  vendor?: string | null
  account_id?: string | null
  upstream_key?: string | null
  targets?: RuleTarget[]
  hidden_conflict?: boolean
  candidate: Candidate
  matched: boolean
  eligible: boolean
  /** 稳定原因码，例如 site_uncollected、multiplier_exceeded。 */
  reasons: string[]
  /** 目标冲突时给出冲突规则 ID。 */
  conflicts: string[]
  effective_multiplier: string | null
  suggested_only: boolean
}

/**
 * 预览无副作用：不写库、不创建任务。
 * total/page/limit 是当前页事实；匹配与阻止计数覆盖完整目录，不是当前页。
 */
export interface RulePreview {
  rule_id: string
  rule_version: number
  total: number
  page: number
  limit: number
  /** 标签命中的去重分组数。 */
  matched_groups: number
  eligible_models: number
  /** 全部不可入队模型数，包括标签不匹配。 */
  blocked_models: number
  simulated: boolean
  items: PreviewItem[]
}

export interface ExcludedLine {
  line_id: string
  reasons: string[]
  conflicts: string[]
}

export type ExecutionStatus = 'queued' | 'running' | 'completed' | 'blocked'

/**
 * 规则执行：入队只创建执行，逐线路结论异步写入。
 * completed 只表示已遍历创建时的目录范围，不代表模型通过。
 */
export interface Execution {
  id: string
  rule_id: string
  rule_version: number
  status: ExecutionStatus
  total: number
  processed: number
  created: number
  reused: number
  excluded: number
  reasons: string[]
  attempts: number
  created_at: string | null
  updated_at: string | null
}

export type ExecutionOutcome = 'created' | 'reused' | 'excluded'

/** 逐线路结论：excluded 的 job_id 为 null；reused 仍要查 Job 才知道试测状态。 */
export interface ExecutionItem {
  line_id: string
  outcome: ExecutionOutcome
  job_id: string | null
  created: boolean
  reasons: string[]
  conflicts: string[]
}

/** 入队返回 202：execution 是本次执行，replayed 表示复用同键的历史执行。 */
export interface EnqueueResult {
  execution: Execution
  replayed: boolean
}

/** 手动入队保持同步响应：每条线路独立事务，重试会幂等重用已提交任务。 */
export interface ManualEnqueueResult {
  items: { job: IntakeJob; created: boolean }[]
  excluded: ExcludedLine[]
}

export interface CreateManualJobsInput {
  line_ids: string[]
  max_multiplier: string
  plan: TestPlan
}

/** 每条证据是“每测项每轮”一条；单测项通过不代表整体提前通过。 */
export interface JobEvidence {
  round: number
  check: TestCheck
  status: JobStatus
  reason: string | null
  simulated: boolean
  executor: string
  plan_version: number
  recorded_at: string | null
}

export interface IntakeJob {
  id: string
  source: JobSource
  rule_id: string | null
  rule_version: number | null
  rule_snapshot: Record<string, unknown> | null
  candidate: Candidate
  max_multiplier: string
  effective_multiplier: string | null
  plan: TestPlan
  created_at: string | null
  status: JobStatus
  completed_rounds: number
  reasons: string[]
  conflicts: string[]
  simulated: boolean
  /** 后端给出的中文模拟提示；界面原样展示，不改写成真实测试。 */
  label: string | null
  evidence: JobEvidence[]
}

export type ApprovalDecision = 'approve' | 'reject'

/** POST 审批只接受这两个字段；写入参数全部由服务端从当前事实重建。 */
export interface ApprovalCommand {
  expected_version: number
  decision: ApprovalDecision
}

/** 最近一次模拟绑定任务；可能属于更早的审批版本，只作历史回读。 */
export interface ApprovalTask {
  approval_version: number
  status: string
  attempts: number
  reason: string | null
  simulated: boolean
}

/** 审计 details 的显示白名单；其他字段不进入界面。 */
export interface ApprovalAuditDetails {
  actor_id: number | null
  rule_version: number | null
  plan_version: number | null
  model: string | null
  simulated: boolean
}

export interface ApprovalAuditEntry {
  approval_version: number
  instance_id: number
  event: string
  details: ApprovalAuditDetails
}

/** 下游审计里的稳定引用；不包含服务器原始 details。 */
export interface ApprovalBindingAuditEntry {
  binding_id: string
  operation_id: string | null
  state: string
  instance: string | null
  group: string | null
  model: string | null
  approval_version: number
  rule_version: number
  plan_version: number
  simulated: boolean
}

/**
 * GET /jobs/{id}/approval 的严格视图。
 * 只保留白名单字段；job_id 必须与请求一致，版本必须是非负安全整数。
 */
export interface ApprovalView {
  job_id: string
  version: number
  decision: ApprovalDecision | null
  simulated: boolean
  task: ApprovalTask | null
  audit: ApprovalAuditEntry[]
  binding_audit: ApprovalBindingAuditEntry[]
}

export interface JobQuery {
  rule_id?: string
  site_id?: string
  status?: JobStatus | 'all'
  source?: JobSource | 'all'
  page?: number
  limit?: number
}

export interface PageResult<T> {
  items: T[]
  total: number
  page: number
  limit: number
}

/** 目录手动入口用的资格结果：与规则试测使用同一个后端业务入口。 */
export interface LineEligibility {
  eligible: boolean
  reasons: string[]
  effective_multiplier: string | null
}

export type IntakeErrorKind =
  | 'unauthorized'
  | 'forbidden'
  | 'not_found'
  | 'conflict'
  | 'invalid'
  | 'invalid_query'
  | 'failed'
  | 'network'
  | 'timeout'
  | 'invalid_response'
  | 'cancelled'

export class IntakeApiError extends Error {
  readonly kind: IntakeErrorKind
  readonly status?: number

  constructor(kind: IntakeErrorKind, status?: number, message?: string) {
    super(message ?? kind)
    this.name = 'IntakeApiError'
    this.kind = kind
    this.status = status
  }
}

interface RequestOptions {
  method?: 'GET' | 'POST' | 'PUT' | 'DELETE'
  body?: unknown
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

function buildQuery(params: Record<string, string | number | undefined | null>): string {
  const search = new URLSearchParams()
  for (const [key, value] of Object.entries(params)) {
    if (value === undefined || value === null || value === '') continue
    search.set(key, String(value))
  }
  const text = search.toString()
  return text ? `?${text}` : ''
}

function kindForStatus(status: number): IntakeErrorKind {
  if (status === 400) return 'invalid_query'
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  if (status === 404) return 'not_found'
  if (status === 409) return 'conflict'
  if (status === 422) return 'invalid'
  return 'failed'
}

const APPROVAL_LIST_LIMIT = 100
const APPROVAL_TEXT_LIMIT = 256

function approvalRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null
}

function isSafeNonNegativeInteger(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
}

function approvalText(value: unknown, max = APPROVAL_TEXT_LIMIT): string | null {
  if (typeof value !== 'string' || value.length === 0 || value.length > max) return null
  // 拒绝控制字符：审计字段来自历史数据，不能把控制序列带进界面。
  for (const char of value) {
    const code = char.codePointAt(0) ?? 0
    if (code < 0x20 || code === 0x7f) return null
  }
  return value
}

function approvalCode(value: unknown, max = 64): string | null {
  const text = approvalText(value, max)
  return text !== null && /^[a-z][a-z0-9_]{0,63}$/.test(text) ? text : null
}

function approvalOptionalText(
  value: unknown,
  max = APPROVAL_TEXT_LIMIT,
): string | null | undefined {
  if (value === null || value === undefined) return null
  if (value === '') return null
  const text = approvalText(value, max)
  return text === null ? undefined : text
}

function parseApprovalTask(raw: unknown, status?: number): ApprovalTask | null {
  if (raw === null || raw === undefined) return null
  const record = approvalRecord(raw)
  if (!record) throw new IntakeApiError('invalid_response', status)
  const approvalVersion = record.approval_version
  const attempts = record.attempts
  const statusText = approvalCode(record.status)
  const reason = approvalOptionalText(record.reason)
  if (
    !isSafeNonNegativeInteger(approvalVersion) ||
    !isSafeNonNegativeInteger(attempts) ||
    statusText === null ||
    reason === undefined ||
    typeof record.simulated !== 'boolean'
  ) {
    throw new IntakeApiError('invalid_response', status)
  }
  return {
    approval_version: approvalVersion,
    status: statusText,
    attempts,
    reason,
    simulated: record.simulated,
  }
}

function parseApprovalAuditDetails(raw: unknown, status?: number): ApprovalAuditDetails {
  const record = approvalRecord(raw)
  if (!record) throw new IntakeApiError('invalid_response', status)
  const actor = record.actor_id
  const ruleVersion = record.rule_version
  const planVersion = record.plan_version
  const model = approvalOptionalText(record.model, 200)
  if (
    (actor !== undefined && !isSafeNonNegativeInteger(actor)) ||
    (ruleVersion !== undefined && ruleVersion !== null && !isSafeNonNegativeInteger(ruleVersion)) ||
    (planVersion !== undefined && planVersion !== null && !isSafeNonNegativeInteger(planVersion)) ||
    model === undefined ||
    (record.simulated !== undefined && typeof record.simulated !== 'boolean')
  ) {
    throw new IntakeApiError('invalid_response', status)
  }
  return {
    actor_id: isSafeNonNegativeInteger(actor) ? actor : null,
    rule_version: isSafeNonNegativeInteger(ruleVersion) ? ruleVersion : null,
    plan_version: isSafeNonNegativeInteger(planVersion) ? planVersion : null,
    model,
    simulated: record.simulated === true,
  }
}

function parseApprovalAuditEntry(raw: unknown, status?: number): ApprovalAuditEntry {
  const record = approvalRecord(raw)
  if (!record) throw new IntakeApiError('invalid_response', status)
  const approvalVersion = record.approval_version
  const instanceId = record.instance_id
  const event = approvalCode(record.event)
  if (
    !isSafeNonNegativeInteger(approvalVersion) ||
    !isSafeNonNegativeInteger(instanceId) ||
    event === null
  ) {
    throw new IntakeApiError('invalid_response', status)
  }
  return {
    approval_version: approvalVersion,
    instance_id: instanceId,
    event,
    details: parseApprovalAuditDetails(record.details, status),
  }
}

function parseApprovalBindingAuditEntry(
  raw: unknown,
  status?: number,
): ApprovalBindingAuditEntry {
  const record = approvalRecord(raw)
  if (!record) throw new IntakeApiError('invalid_response', status)
  const bindingId = approvalText(record.binding_id, 128)
  const operationId = approvalOptionalText(record.operation_id, 128)
  const state = approvalCode(record.state)
  const instance = approvalOptionalText(record.instance, 128)
  const group = approvalOptionalText(record.group, 128)
  const model = approvalOptionalText(record.model, 200)
  const approvalVersion = record.approval_version
  const ruleVersion = record.rule_version
  const planVersion = record.plan_version
  if (
    bindingId === null ||
    operationId === undefined ||
    state === null ||
    instance === undefined ||
    group === undefined ||
    model === undefined ||
    !isSafeNonNegativeInteger(approvalVersion) ||
    !isSafeNonNegativeInteger(ruleVersion) ||
    !isSafeNonNegativeInteger(planVersion) ||
    typeof record.simulated !== 'boolean'
  ) {
    throw new IntakeApiError('invalid_response', status)
  }
  return {
    binding_id: bindingId,
    operation_id: operationId,
    state,
    instance,
    group,
    model,
    approval_version: approvalVersion,
    rule_version: ruleVersion,
    plan_version: planVersion,
    simulated: record.simulated,
  }
}

function parseApprovalList<T>(
  raw: unknown,
  parseItem: (item: unknown, status?: number) => T,
  status?: number,
): T[] {
  if (!Array.isArray(raw)) throw new IntakeApiError('invalid_response', status)
  if (raw.length > APPROVAL_LIST_LIMIT) throw new IntakeApiError('invalid_response', status)
  return raw.map((item) => parseItem(item, status))
}

/**
 * 严格解析审批视图：job_id 必须与请求一致；版本是非负安全整数；
 * decision 只接受 approve/reject/null；task 与审计数组有上限并逐项校验。
 * 任一字段不符合约定都按 invalid_response 处理，界面不使用半可信数据。
 */
export function parseApprovalView(raw: unknown, jobId: string, status?: number): ApprovalView {
  const record = approvalRecord(raw)
  if (!record || record.job_id !== jobId) {
    throw new IntakeApiError('invalid_response', status)
  }
  const version = record.version
  if (!isSafeNonNegativeInteger(version)) {
    throw new IntakeApiError('invalid_response', status)
  }
  const rawDecision = record.decision
  let decision: ApprovalDecision | null
  if (rawDecision === null) {
    decision = null
  } else if (rawDecision === 'approve' || rawDecision === 'reject') {
    decision = rawDecision
  } else {
    // 服务端总是序列化 decision（Option<String>）；键缺失、undefined 或未知值都不可信。
    throw new IntakeApiError('invalid_response', status)
  }
  // 版本与决定必须一致：版本 0 只对应显式 null，非 0 版本必须有明确决定。
  if ((version === 0 && decision !== null) || (version > 0 && decision === null)) {
    throw new IntakeApiError('invalid_response', status)
  }
  if (typeof record.simulated !== 'boolean') {
    throw new IntakeApiError('invalid_response', status)
  }
  return {
    job_id: jobId,
    version,
    decision,
    simulated: record.simulated,
    task: parseApprovalTask(record.task, status),
    audit: parseApprovalList(record.audit, parseApprovalAuditEntry, status),
    binding_audit: parseApprovalList(record.binding_audit, parseApprovalBindingAuditEntry, status),
  }
}

/** 发请求并校验状态；成功返回响应正文原文，由调用方解析。 */
async function send(url: string, options: RequestOptions): Promise<{ status: number; text: string }> {
  let response
  try {
    response = await sendProtected(url, {
      method: options.method,
      body: options.body,
      signal: options.signal,
      timeoutMs: options.timeoutMs ?? DEFAULT_INTAKE_TIMEOUT_MS,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError) throw new IntakeApiError(error.failure)
    throw new IntakeApiError('network')
  }
  if (!response.ok) {
    // 403 只给固定文案，不回显服务端正文。
    const message = response.status === 403 ? undefined : readErrorMessage(response.text)
    throw new IntakeApiError(kindForStatus(response.status), response.status, message)
  }
  return { status: response.status, text: response.text }
}

async function request<T>(path: string, options: RequestOptions): Promise<T> {
  const { status, text } = await send(`${INTAKE_BASE}${path}`, options)
  if (status === 204) return undefined as T
  try {
    return JSON.parse(text) as T
  } catch {
    throw new IntakeApiError('invalid_response', status)
  }
}

export interface IntakeRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export interface DispatchCheck {
  job: string; account: string; group: string; upstream: string; model: string; line: string
  target: RuleTarget; price: string; state: 'invalid' | 'conflict' | 'unverified' | 'proposed'
  reasons: string[]; rounds: number[] | null; decision: 'approve' | 'reject'; owner: 'unknown'; dispatchable: false
}
export function preflight(page: number, job?: string) {
  return request<{items: DispatchCheck[]; total: number; trusted_readback: false}>(
    `/preflight${buildQuery({page,job})}`, {})
}

export interface IntakeTrial {
  review_version: number; can_decide: boolean; rule_id: string; rule_version: number; line_id: string
  quote_id: string; price: string; vendor: string; tags: string[]
  decision: 'approve' | 'reject' | null; decision_reason: string | null; decided_at: string | null; reviewer: number | null
  target: RuleTarget; version: number; rounds: number[] | null; reviewed_at: string | null
  job_id: string; model: string; account: string; group: string; plan: string
  state: string; reason: string; seconds: number; start: string | null; end: string | null
}
export function trials(page = 1, stage = '') {
  return request<{ items: IntakeTrial[]; total: number }>(`/trials?page=${page}&stage=${encodeURIComponent(stage)}`.replace(/&stage=$/, ''), {})
}
export function batchTrials(account_id: string, group_id: string, items: Parameters<typeof startTrial>[0][]) {
  return request<{items: Awaited<ReturnType<typeof startTrial>>[]}>('/trials/batch', {
    method: 'POST', body: { account_id, group_id, items }, timeoutMs: 60000,
  })
}
export function decideTrial(item: IntakeTrial, decision: 'approve' | 'reject', reason: string) {
  return request<{job_id:string;replayed:boolean}>(`/trials/${encodeURIComponent(item.job_id)}/decision`, {
    method: 'POST', body: { expected_version: item.review_version, decision, reason },
  })
}
export function stopTrial(id: string) {
  return request<unknown>(`/trials/${encodeURIComponent(id)}/stop`, { method: 'POST' })
}
export function startTrial(body: { rule_id: string; rule_version: number; line_id: string; quote_id: string;
  plan_key: string; plan_version: number; observation_seconds: number }) {
  return request<{ job_id?: string; blocked?: string | string[]; reused?: boolean }>('/trials', { method: 'POST', body })
}

export function fetchRules(
  options: IntakeRequestOptions = {},
): Promise<{ items: IntakeRule[] }> {
  return request<{ items: IntakeRule[] }>('/rules', { ...options })
}

export function fetchRule(
  id: string,
  options: IntakeRequestOptions = {},
): Promise<IntakeRule> {
  return request<IntakeRule>(`/rules/${encodeURIComponent(id)}`, { ...options })
}

/** 新建返回 201；必须停用，传 enabled=true 会得到 422。 */
export function createRule(
  input: CreateRuleInput,
  options: IntakeRequestOptions = {},
): Promise<IntakeRule> {
  return request<IntakeRule>('/rules', {
    method: 'POST',
    body: { ...input, enabled: false },
    ...options,
  })
}

export function updateRule(
  id: string,
  input: UpdateRuleInput,
  options: IntakeRequestOptions = {},
): Promise<IntakeRule> {
  return request<IntakeRule>(`/rules/${encodeURIComponent(id)}`, {
    method: 'PUT',
    body: input,
    ...options,
  })
}

/** 逻辑删除；版本不一致返回 409，不覆盖当前规则。 */
export function deleteRule(
  id: string,
  expectedVersion: number,
  options: IntakeRequestOptions = {},
): Promise<void> {
  const suffix = buildQuery({ expected_version: expectedVersion })
  return request<void>(`/rules/${encodeURIComponent(id)}${suffix}`, {
    method: 'DELETE',
    ...options,
  })
}

/**
 * 只读预览；后端保证不产生任何写入。
 * page 默认 1，limit 默认 25、最大 100（超出 422）；未知 query 是 400。
 */
export function previewRule(
  id: string,
  query: { page?: number; limit?: number } = {},
  options: IntakeRequestOptions = {},
): Promise<RulePreview> {
  const suffix = buildQuery({
    page: query.page ?? 1,
    limit: Math.min(query.limit ?? 25, 100),
  })
  return request<RulePreview>(`/rules/${encodeURIComponent(id)}/preview${suffix}`, {
    method: 'POST',
    ...options,
  })
}

/**
 * 按当前规则版本入队；后端重新计算资格，不接受客户端预览结论。
 * request_key 让网络重试复用同一次执行：同键同规则/版本返回原执行并 replayed=true，
 * 同键不同规则或版本返回 409。管理员明确要求重新复核时必须换新键。
 */
export function enqueueRule(
  id: string,
  expectedVersion: number,
  requestKey: string | null,
  options: IntakeRequestOptions = {},
): Promise<EnqueueResult> {
  const body: Record<string, unknown> = { expected_version: expectedVersion }
  if (requestKey) body.request_key = requestKey
  return request<EnqueueResult>(`/rules/${encodeURIComponent(id)}/enqueue`, {
    method: 'POST',
    body,
    ...options,
  })
}

export function fetchExecution(
  id: string,
  options: IntakeRequestOptions = {},
): Promise<Execution> {
  return request<Execution>(`/executions/${encodeURIComponent(id)}`, { ...options })
}

export function fetchExecutionItems(
  id: string,
  query: { page?: number; limit?: number },
  options: IntakeRequestOptions = {},
): Promise<PageResult<ExecutionItem>> {
  const suffix = buildQuery({
    page: query.page ?? 1,
    limit: Math.min(query.limit ?? 25, 100),
  })
  return request<PageResult<ExecutionItem>>(
    `/executions/${encodeURIComponent(id)}/items${suffix}`,
    { ...options },
  )
}

export function createManualJobs(
  input: CreateManualJobsInput,
  options: IntakeRequestOptions = {},
): Promise<ManualEnqueueResult> {
  return request<ManualEnqueueResult>('/jobs/manual', {
    method: 'POST',
    body: input,
    ...options,
  })
}

export function fetchJobs(
  query: JobQuery,
  options: IntakeRequestOptions = {},
): Promise<PageResult<IntakeJob>> {
  const suffix = buildQuery({
    rule_id: query.rule_id,
    site_id: query.site_id,
    status: query.status === 'all' ? undefined : query.status,
    source: query.source === 'all' ? undefined : query.source,
    page: query.page ?? 1,
    limit: query.limit ?? 25,
  })
  return request<PageResult<IntakeJob>>(`/jobs${suffix}`, { ...options })
}

export function fetchJob(
  id: string,
  options: IntakeRequestOptions = {},
): Promise<IntakeJob> {
  return request<IntakeJob>(`/jobs/${encodeURIComponent(id)}`, { ...options })
}

/**
 * 审批记录只读查询。必须由管理员显式请求；界面不得在展开或刷新时预取。
 * 响应按严格 DTO 解析，job_id 与请求不一致即视为不可用。
 */
export async function fetchApproval(
  jobId: string,
  options: IntakeRequestOptions = {},
): Promise<ApprovalView> {
  const { status, text } = await send(
    `${INTAKE_BASE}/jobs/${encodeURIComponent(jobId)}/approval`,
    { ...options },
  )
  let raw: unknown
  try {
    raw = JSON.parse(text) as unknown
  } catch {
    throw new IntakeApiError('invalid_response', status)
  }
  return parseApprovalView(raw, jobId, status)
}

/**
 * 提交审批决定。请求体只有 { expected_version, decision }，不接受任何写入参数。
 * 不在这里重试：结果暂不明时由调用方显式重新读取或重新确认。
 */
export async function decideApproval(
  jobId: string,
  command: ApprovalCommand,
  options: IntakeRequestOptions = {},
): Promise<ApprovalView> {
  const { status, text } = await send(
    `${INTAKE_BASE}/jobs/${encodeURIComponent(jobId)}/approval`,
    {
      method: 'POST',
      body: { expected_version: command.expected_version, decision: command.decision },
      ...options,
    },
  )
  let raw: unknown
  try {
    raw = JSON.parse(text) as unknown
  } catch {
    throw new IntakeApiError('invalid_response', status)
  }
  return parseApprovalView(raw, jobId, status)
}

export const CATALOG_BASE = '/api/v1/catalog'

/**
 * 目录模型行的资格检查。路径属于目录资源，但这里复用入库的错误处理与超时。
 * 与规则试测调用同一个后端业务入口，界面不自行推算资格。
 */
export async function fetchLineEligibility(
  lineId: string,
  maxMultiplier: string | null,
  options: IntakeRequestOptions = {},
): Promise<LineEligibility> {
  const suffix = buildQuery({ max_multiplier: maxMultiplier })
  const { status, text } = await send(
    `${CATALOG_BASE}/lines/${encodeURIComponent(lineId)}/eligibility${suffix}`,
    options,
  )
  try {
    // Rust 目录契约将倍率放在 quote 内；只映射展示字段，资格仍由后端决定。
    const result = JSON.parse(text) as {
      eligible: boolean
      reasons: string[]
      quote: { effective_multiplier: string | null }
    }
    return {
      eligible: result.eligible,
      reasons: result.reasons,
      effective_multiplier: result.quote.effective_multiplier,
    }
  } catch {
    throw new IntakeApiError('invalid_response', status)
  }
}

/** 供组合式函数注入的入库接口集合；测试用同样形状的桩替换。 */
export interface IntakeApi {
  fetchRules: typeof fetchRules
  fetchRule: typeof fetchRule
  createRule: typeof createRule
  updateRule: typeof updateRule
  deleteRule: typeof deleteRule
  previewRule: typeof previewRule
  enqueueRule: typeof enqueueRule
  fetchExecution: typeof fetchExecution
  fetchExecutionItems: typeof fetchExecutionItems
  createManualJobs: typeof createManualJobs
  fetchJobs: typeof fetchJobs
  fetchJob: typeof fetchJob
  fetchApproval: typeof fetchApproval
  decideApproval: typeof decideApproval
  fetchLineEligibility: typeof fetchLineEligibility
}

export const intakeApi: IntakeApi = {
  fetchRules,
  fetchRule,
  createRule,
  updateRule,
  deleteRule,
  previewRule,
  enqueueRule,
  fetchExecution,
  fetchExecutionItems,
  createManualJobs,
  fetchJobs,
  fetchJob,
  fetchApproval,
  decideApproval,
  fetchLineEligibility,
}
