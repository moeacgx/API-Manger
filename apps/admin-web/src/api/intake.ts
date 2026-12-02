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

/** 预览无副作用：不写库、不创建任务。 */
export interface RulePreview {
  rule_id: string
  rule_version: number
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

/** 入队结果：重复提交返回原任务，created=false。 */
export interface EnqueueResult {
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

/** 只读预览；后端保证不产生任何写入。 */
export function previewRule(
  id: string,
  token: string,
  options: IntakeRequestOptions = {},
): Promise<RulePreview> {
  return request<RulePreview>(`/rules/${encodeURIComponent(id)}/preview`, {
    method: 'POST',
    token,
    ...options,
  })
}

/** 按当前规则版本入队；后端重新计算资格，不接受客户端预览结论。 */
export function enqueueRule(
  id: string,
  expectedVersion: number,
  token: string,
  options: IntakeRequestOptions = {},
): Promise<EnqueueResult> {
  return request<EnqueueResult>(`/rules/${encodeURIComponent(id)}/enqueue`, {
    method: 'POST',
    body: { expected_version: expectedVersion },
    token,
    ...options,
  })
}

export function createManualJobs(
  input: CreateManualJobsInput,
  token: string,
  options: IntakeRequestOptions = {},
): Promise<EnqueueResult> {
  return request<EnqueueResult>('/jobs/manual', {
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
      return JSON.parse(text) as LineEligibility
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
  createManualJobs,
  fetchJobs,
  fetchJob,
  fetchLineEligibility,
}
