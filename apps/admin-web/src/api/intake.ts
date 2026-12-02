// 渠道入库客户端：同源 /api/v1/intake，字段与错误码以后端分支
// docs/intake-api.md（Issue #3 实现）为准，共享契约见
// .tmp/m1-kickoff-2026-12-02/issue-03-contract.md。
//
// 约定：
// - 所有请求都要求管理员访问令牌，以 Bearer 头发送；读取同样鉴权。
//   令牌只存在于调用方内存，客户端不写入存储、不回显、不放进错误信息或日志。
// - 不提供任何 mock 回退：请求失败就按错误返回，由界面显示真实状态。
// - 请求与响应使用 snake_case；倍率是精确十进制字符串，这里只透传，不补 0。
// - 写入规则必须带 expected_version：版本不一致返回 409，不覆盖服务端内容。
// - 预览与入队由后端重新计算资格；界面展示的原因码来自服务端，不自行推断。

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
  max_multiplier: string
  plan: TestPlan
  target: RuleTarget
}

/** 新建规则必须停用：传 enabled=true 后端返回 422。 */
export interface CreateRuleInput {
  name: string
  tag_keys: string[]
  match_mode: MatchMode
  allow_suggested_tags: boolean
  max_multiplier: string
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
  token: string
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

async function readError(response: Response): Promise<string | undefined> {
  try {
    const text = await response.text()
    if (!text) return undefined
    const data: unknown = JSON.parse(text)
    if (typeof data === 'object' && data !== null && 'error' in data) {
      const error = (data as { error: unknown }).error
      if (typeof error === 'object' && error !== null && 'message' in error) {
        const message = (error as { message: unknown }).message
        if (typeof message === 'string' && message.trim()) return message
      }
    }
  } catch {
    // 错误体解析失败时只保留状态码，不把原文带进界面。
  }
  return undefined
}

async function request<T>(path: string, options: RequestOptions): Promise<T> {
  const { token, signal, timeoutMs = DEFAULT_INTAKE_TIMEOUT_MS } = options
  const fetchImpl: typeof fetch =
    options.fetchImpl ?? ((input, init) => globalThis.fetch(input, init))

  if (!token.trim()) throw new IntakeApiError('unauthorized')
  if (signal?.aborted) throw new IntakeApiError('cancelled')

  const controller = new AbortController()
  let timedOut = false
  const timer = setTimeout(() => {
    timedOut = true
    controller.abort()
  }, timeoutMs)
  const forwardAbort = () => controller.abort()
  signal?.addEventListener('abort', forwardAbort, { once: true })

  const headers: Record<string, string> = {
    Accept: 'application/json',
    Authorization: `Bearer ${token.trim()}`,
  }
  if (options.body !== undefined) headers['Content-Type'] = 'application/json'

  try {
    const response = await fetchImpl(`${INTAKE_BASE}${path}`, {
      method: options.method ?? 'GET',
      headers,
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
      cache: 'no-store',
      credentials: 'same-origin',
      signal: controller.signal,
    })

    if (!response.ok) {
      const message = await readError(response)
      throw new IntakeApiError(kindForStatus(response.status), response.status, message)
    }

    if (response.status === 204) return undefined as T

    const text = await response.text()
    try {
      return JSON.parse(text) as T
    } catch {
      throw new IntakeApiError('invalid_response', response.status)
    }
  } catch (error) {
    if (error instanceof IntakeApiError) throw error
    if (timedOut) throw new IntakeApiError('timeout')
    if (signal?.aborted) throw new IntakeApiError('cancelled')
    throw new IntakeApiError('network')
  } finally {
    clearTimeout(timer)
    signal?.removeEventListener('abort', forwardAbort)
  }
}

export interface IntakeRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export function fetchRules(
  token: string,
  options: IntakeRequestOptions = {},
): Promise<{ items: IntakeRule[] }> {
  return request<{ items: IntakeRule[] }>('/rules', { token, ...options })
}

export function fetchRule(
  id: string,
  token: string,
  options: IntakeRequestOptions = {},
): Promise<IntakeRule> {
  return request<IntakeRule>(`/rules/${encodeURIComponent(id)}`, { token, ...options })
}

/** 新建返回 201；必须停用，传 enabled=true 会得到 422。 */
export function createRule(
  input: CreateRuleInput,
  token: string,
  options: IntakeRequestOptions = {},
): Promise<IntakeRule> {
  return request<IntakeRule>('/rules', {
    method: 'POST',
    body: { ...input, enabled: false },
    token,
    ...options,
  })
}

export function updateRule(
  id: string,
  input: UpdateRuleInput,
  token: string,
  options: IntakeRequestOptions = {},
): Promise<IntakeRule> {
  return request<IntakeRule>(`/rules/${encodeURIComponent(id)}`, {
    method: 'PUT',
    body: input,
    token,
    ...options,
  })
}

/** 逻辑删除；版本不一致返回 409，不覆盖当前规则。 */
export function deleteRule(
  id: string,
  expectedVersion: number,
  token: string,
  options: IntakeRequestOptions = {},
): Promise<void> {
  const suffix = buildQuery({ expected_version: expectedVersion })
  return request<void>(`/rules/${encodeURIComponent(id)}${suffix}`, {
    method: 'DELETE',
    token,
    ...options,
  })
}

/**
 * 只读预览；后端保证不产生任何写入。
 * page 默认 1，limit 默认 25、最大 100（超出 422）；未知 query 是 400。
 */
export function previewRule(
  id: string,
  token: string,
  query: { page?: number; limit?: number } = {},
  options: IntakeRequestOptions = {},
): Promise<RulePreview> {
  const suffix = buildQuery({
    page: query.page ?? 1,
    limit: Math.min(query.limit ?? 25, 100),
  })
  return request<RulePreview>(`/rules/${encodeURIComponent(id)}/preview${suffix}`, {
    method: 'POST',
    token,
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
  token: string,
  options: IntakeRequestOptions = {},
): Promise<EnqueueResult> {
  const body: Record<string, unknown> = { expected_version: expectedVersion }
  if (requestKey) body.request_key = requestKey
  return request<EnqueueResult>(`/rules/${encodeURIComponent(id)}/enqueue`, {
    method: 'POST',
    body,
    token,
    ...options,
  })
}

export function fetchExecution(
  id: string,
  token: string,
  options: IntakeRequestOptions = {},
): Promise<Execution> {
  return request<Execution>(`/executions/${encodeURIComponent(id)}`, { token, ...options })
}

export function fetchExecutionItems(
  id: string,
  query: { page?: number; limit?: number },
  token: string,
  options: IntakeRequestOptions = {},
): Promise<PageResult<ExecutionItem>> {
  const suffix = buildQuery({
    page: query.page ?? 1,
    limit: Math.min(query.limit ?? 25, 100),
  })
  return request<PageResult<ExecutionItem>>(
    `/executions/${encodeURIComponent(id)}/items${suffix}`,
    { token, ...options },
  )
}

export function createManualJobs(
  input: CreateManualJobsInput,
  token: string,
  options: IntakeRequestOptions = {},
): Promise<ManualEnqueueResult> {
  return request<ManualEnqueueResult>('/jobs/manual', {
    method: 'POST',
    body: input,
    token,
    ...options,
  })
}

export function fetchJobs(
  query: JobQuery,
  token: string,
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
  return request<PageResult<IntakeJob>>(`/jobs${suffix}`, { token, ...options })
}

export function fetchJob(
  id: string,
  token: string,
  options: IntakeRequestOptions = {},
): Promise<IntakeJob> {
  return request<IntakeJob>(`/jobs/${encodeURIComponent(id)}`, { token, ...options })
}

export const CATALOG_BASE = '/api/v1/catalog'

/**
 * 目录模型行的资格检查。路径属于目录资源，但这里复用入库的错误处理与超时。
 * 与规则试测调用同一个后端业务入口，界面不自行推算资格。
 */
export async function fetchLineEligibility(
  lineId: string,
  maxMultiplier: string | null,
  token: string,
  options: IntakeRequestOptions = {},
): Promise<LineEligibility> {
  const suffix = buildQuery({ max_multiplier: maxMultiplier })
  const { signal, timeoutMs = DEFAULT_INTAKE_TIMEOUT_MS } = options
  const fetchImpl: typeof fetch =
    options.fetchImpl ?? ((input, init) => globalThis.fetch(input, init))

  if (!token.trim()) throw new IntakeApiError('unauthorized')
  if (signal?.aborted) throw new IntakeApiError('cancelled')

  const controller = new AbortController()
  let timedOut = false
  const timer = setTimeout(() => {
    timedOut = true
    controller.abort()
  }, timeoutMs)
  const forwardAbort = () => controller.abort()
  signal?.addEventListener('abort', forwardAbort, { once: true })

  try {
    const response = await fetchImpl(
      `${CATALOG_BASE}/lines/${encodeURIComponent(lineId)}/eligibility${suffix}`,
      {
        method: 'GET',
        headers: { Accept: 'application/json', Authorization: `Bearer ${token.trim()}` },
        cache: 'no-store',
        credentials: 'same-origin',
        signal: controller.signal,
      },
    )
    if (!response.ok) {
      const message = await readError(response)
      throw new IntakeApiError(kindForStatus(response.status), response.status, message)
    }
    const text = await response.text()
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
      throw new IntakeApiError('invalid_response', response.status)
    }
  } catch (error) {
    if (error instanceof IntakeApiError) throw error
    if (timedOut) throw new IntakeApiError('timeout')
    if (signal?.aborted) throw new IntakeApiError('cancelled')
    throw new IntakeApiError('network')
  } finally {
    clearTimeout(timer)
    signal?.removeEventListener('abort', forwardAbort)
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
  fetchLineEligibility,
}
