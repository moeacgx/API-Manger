// 正式「模型测试」客户端：同源 /api/v1/quality。
//
// 契约来源按优先级：
// 1. 本分支当前后端 DTO（crates/quality-jobs/src/domain.rs、postgres.rs 的返回形状，
//    apps/api-server/src/quality_http.rs 的路由与状态码）。
// 2. docs/quality-scheduler.md 的说明文字。
// 文档与 DTO 不一致时以 1 为准；已知差异记在文件末尾。
//
// 约定：
// - 身份只来自同源 HttpOnly 会话 cookie；不读取、不存储、不拼接凭据，请求不带 Authorization 头。
// - 401 结束当前会话代际并取消在途请求；403 保留会话，由调用方显示范围问题；503 可重试。
// - 不提供任何 mock 回退：失败就按错误返回，界面显示服务端的真实状态。
// - 请求与响应使用 snake_case；金额、令牌都是整数，不做浮点折算，缺失就留空。
// - 202 只表示执行已受理，不代表逐线路任务已经开始或通过。
// - 浏览器不能提交来源、实例作用域、证据或执行器；DTO 里也没有这些字段。

import { readErrorMessage, sendProtected, TransportError } from './http'

export const QUALITY_BASE = '/api/v1/quality'
export const DEFAULT_QUALITY_TIMEOUT_MS = 8000
export const EVIDENCE_TIMEOUT_MS = 12000

export type CheckKind =
  | 'availability'
  | 'model_authenticity'
  | 'veridrop'
  | 'candy'
  | 'cache_stability'
  | 'html_drawing'
  | 'image_generation'

export type Outcome =
  | 'passed'
  | 'failed'
  | 'insufficient_evidence'
  | 'not_configured'
  | 'not_applicable'
  | 'budget_exhausted'

/** 证据来源：只有 authorized_trial 是正式授权实测。 */
export type Source = 'authorized_trial' | 'protocol_fixture' | 'simulation'

export interface CheckSelection {
  kind: CheckKind
  required: boolean
  samples: number
  minimum_samples: number
}

/** 线路选择只用目录的服务端标识；浏览器不能提交 URL、密钥或实例范围。 */
export interface Selection {
  line_id: string
  group_id: string
  checks: CheckSelection[]
}

export interface Budget {
  requests: number
  tokens: number
  cost_micros_cny: number
}

export interface CachePolicy {
  minimum_hits: number
  maximum_latency_ms: number
}

/** 不可变的计划版本内容；服务端拒绝未知字段。 */
export interface PlanSpec {
  name: string
  enabled: boolean
  selections: Selection[]
  rounds: number
  interval_seconds: number
  minimum_observation_seconds: number
  sample_observation_ms: number
  periodic_seconds: number | null
  maximum_concurrency: number
  round_requests: number
  round_timeout_seconds: number
  request_timeout_seconds: number
  line_budget: Budget
  plan_budget: Budget
  cache_policy: CachePolicy | null
}

/** 列表项只有稳定键与当前版本；名称、状态、周期与预算要读单个方案。 */
export interface PlanSummary {
  key: string
  version: number
}

export interface PlanList {
  items: PlanSummary[]
  next_after: string | null
  limit: number
}

/** 单方案详情：reserved 是稳定键上的累计保守预留，改版不会清零。 */
export interface PlanDetail {
  key: string
  version: number
  spec: PlanSpec
  reserved: Budget
}

export interface ModelBinding {
  line_id: string
  group_id: string
  request_model: string
  expected_model: string
  mapping_version: string
}

/**
 * 浏览器可见的快照白名单（后端 presentation::snapshot）：只有这四个字段。
 * 授权状态、凭据、实例、各类版本、报价与计费口径都不会下发，
 * 因此界面既不能显示“已授权/未授权”，也不能显示这些字段的数值。
 */
export interface PublicTargetSnapshot {
  binding: ModelBinding
  source: Source
  registration_version: number
  expires_at: string
}

export type JobStatus =
  | 'queued'
  | 'running'
  | 'completed'
  | 'blocked'
  | 'cancelled'
  | 'unknown'
  | 'budget_exhausted'
  | 'superseded'
  | 'expired'

/** 逐线路任务；status 与 reason 是服务端给出的封闭状态，界面不自行推断通过。 */
export interface QualityJob {
  id: string
  plan_key: string
  plan_version: number
  line_id: string
  /** 当前轮次指针：一轮执行后服务端会加一，因此可能大于计划轮数。 */
  round: number
  status: JobStatus
  reason: string
  fence: number
  /** 范围内才有；未登记、越界或旧任务为 null，原因看 status/reason。 */
  snapshot: PublicTargetSnapshot | null
  reserved: Budget
}

/** 执行回执：最多 32 条逐线路任务，按 line_id 排序。 */
export interface Operation {
  id: string
  type: 'formal_quality'
  items: QualityJob[]
}

export interface EvidenceSample {
  sample_id: string
  started_at_ms: number
  ended_at_ms: number
  /** 只有成功且可计时的请求才有延迟；失败或超时为 null。 */
  latency_ms: number | null
  request_attempted: boolean
  request_started_at_ms: number | null
  request_ended_at_ms: number | null
  outcome: Outcome
  reason: string
  http_status: number | null
  /** 只有摘要，不含响应原文或上游错误消息。 */
  response_sha256: string | null
  cached_tokens: number | null
  prompt_tokens: number | null
  score: number | null
}

export interface SampleStatistics {
  attempted: number
  successful: number
  cache_fields_present: number
  cache_hits: number
  minimum_latency_ms: number | null
  maximum_latency_ms: number | null
  observation_ms: number
}

export interface CheckEvidence {
  kind: CheckKind
  check_version: string
  sample_bank_version: string
  required: boolean
  outcome: Outcome
  reason: string
  samples: EvidenceSample[]
  statistics: SampleStatistics
}

export interface RoundEvidence {
  binding: ModelBinding
  source: Source
  executor_version: string
  plan_key: string
  plan_version: string
  round: number
  started_at_ms: number
  ended_at_ms: number
  duration_ms: number
  maximum_duration_ms: number
  outcome: Outcome
  checks: CheckEvidence[]
  requests_used: number
  /** 本片不签发入库资格，恒为 false。 */
  qualifies_for_intake: boolean
}

/**
 * 分页证据条目。后端对越界历史回执返回 source/snapshot/evidence 全部 null，
 * outcome 固定为 insufficient_evidence；这类行没有任何可展示的证据，
 * 不能从行 ID、job_id 或 line_id 反推来源，也不进入趋势或统计分母。
 */
interface EvidenceItemBase {
  id: number
  job_id: string
  line_id: string
  round: number
  recorded_at: string
}

export interface VisibleEvidenceItem extends EvidenceItemBase {
  source: Source
  outcome: Outcome
  snapshot: PublicTargetSnapshot
  evidence: RoundEvidence
}

export interface HiddenEvidenceItem extends EvidenceItemBase {
  source: null
  outcome: 'insufficient_evidence'
  snapshot: null
  evidence: null
}

export type EvidenceItem = VisibleEvidenceItem | HiddenEvidenceItem

/** 合规行才有可展示证据；判定只看服务端返回的 evidence/snapshot/source 是否齐全。 */
export function isVisibleEvidence(item: EvidenceItem): item is VisibleEvidenceItem {
  return item.evidence !== null && item.snapshot !== null && item.source !== null
}

export interface EvidencePage {
  items: EvidenceItem[]
  next_after: number | null
  limit: number
}

export type CandidateStatus =
  | 'pending_confirmation'
  | 'insufficient_evidence'
  | 'simulated_evidence'
  | 'scope_revoked'
  | 'scope_changed'
  | 'plan_changed'
  | 'authorization_expired'
  | 'authorization_denied'
  | 'periodic_forbidden'
  | 'simulation_not_formal'
  | 'not_configured'
  | 'credential_unavailable'
  | 'billing_not_configured'
  | 'catalog_changed'
  | 'registration_changed'
  | 'quote_unverified'

/** 单线路候选证明；automatic_sync 恒为 false。 */
export interface CandidateProof {
  job_id: string
  line_id: string
  plan_key: string
  plan_version: number
  rule_version: string
  evidence_ids: number[]
  snapshot: PublicTargetSnapshot
  automatic_sync: false
}

export interface CandidateResult {
  /** 服务端封闭状态码；界面按 CandidateStatus 映射，未知码原样显示。 */
  status: CandidateStatus | string
  candidate: CandidateProof | null
  automatic_sync: false
}

export interface SavePlanInput {
  expected_version: number
  spec: PlanSpec
}

/** PUT 的回执不含累计预留；保存后要重新读取方案才看到最新预留。 */
export interface SavePlanResult {
  key: string
  version: number
  spec: PlanSpec
}

export interface EnqueueInput {
  expected_version: number
  operation_key: string
}

export interface CancelInput {
  expected_fence: number
}

export interface EvidenceQuery {
  after?: number
  limit?: number
  /** 左闭右开时间窗口：from <= recorded_at < until。 */
  from?: string
  until?: string
  source?: Source
}

export type QualityErrorKind =
  | 'unauthorized'
  | 'forbidden'
  | 'not_found'
  | 'conflict'
  | 'invalid'
  | 'unavailable'
  | 'failed'
  | 'network'
  | 'timeout'
  | 'invalid_response'
  | 'cancelled'

export class QualityApiError extends Error {
  readonly kind: QualityErrorKind
  readonly status?: number

  constructor(kind: QualityErrorKind, status?: number, message?: string) {
    super(message ?? kind)
    this.name = 'QualityApiError'
    this.kind = kind
    this.status = status
  }
}

interface RequestOptions {
  method?: 'GET' | 'POST' | 'PUT'
  body?: unknown
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export interface QualityRequestOptions {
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

function kindForStatus(status: number): QualityErrorKind {
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  if (status === 404) return 'not_found'
  if (status === 409) return 'conflict'
  if (status === 400 || status === 422) return 'invalid'
  if (status === 503) return 'unavailable'
  return 'failed'
}

async function request<T>(path: string, options: RequestOptions): Promise<T> {
  let response
  try {
    response = await sendProtected(`${QUALITY_BASE}${path}`, {
      method: options.method,
      body: options.body,
      signal: options.signal,
      timeoutMs: options.timeoutMs ?? DEFAULT_QUALITY_TIMEOUT_MS,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError) throw new QualityApiError(error.failure)
    throw new QualityApiError('network')
  }

  if (!response.ok) {
    // 403 只给固定文案，不回显服务端正文。
    const message = response.status === 403 ? undefined : readErrorMessage(response.text)
    throw new QualityApiError(kindForStatus(response.status), response.status, message)
  }
  if (response.status === 204) return undefined as T
  try {
    return JSON.parse(response.text) as T
  } catch {
    throw new QualityApiError('invalid_response', response.status)
  }
}

export function fetchPlans(
  query: { after?: string } = {},
  options: QualityRequestOptions = {},
): Promise<PlanList> {
  const suffix = buildQuery({ after: query.after })
  return request<PlanList>(`/plans${suffix}`, { ...options })
}

export function fetchPlan(
  key: string,
  options: QualityRequestOptions = {},
): Promise<PlanDetail> {
  return request<PlanDetail>(`/plans/${encodeURIComponent(key)}`, { ...options })
}

export function savePlan(
  key: string,
  input: SavePlanInput,
  options: QualityRequestOptions = {},
): Promise<SavePlanResult> {
  return request<SavePlanResult>(`/plans/${encodeURIComponent(key)}`, {
    method: 'PUT',
    body: input,
    ...options,
  })
}

/** 返回 202 回执；只表示已受理，逐线路状态在 items 与后续读取里。 */
export function enqueuePlan(
  key: string,
  input: EnqueueInput,
  options: QualityRequestOptions = {},
): Promise<Operation> {
  return request<Operation>(`/plans/${encodeURIComponent(key)}/executions`, {
    method: 'POST',
    body: input,
    ...options,
  })
}

export function fetchOperation(
  id: string,
  options: QualityRequestOptions = {},
): Promise<Operation> {
  return request<Operation>(`/executions/${encodeURIComponent(id)}`, { ...options })
}

export function fetchJob(
  id: string,
  options: QualityRequestOptions = {},
): Promise<QualityJob> {
  return request<QualityJob>(`/jobs/${encodeURIComponent(id)}`, { ...options })
}

export function cancelJob(
  id: string,
  input: CancelInput,
  options: QualityRequestOptions = {},
): Promise<QualityJob> {
  return request<QualityJob>(`/jobs/${encodeURIComponent(id)}/cancel`, {
    method: 'POST',
    body: input,
    ...options,
  })
}

export function fetchEvidence(
  key: string,
  query: EvidenceQuery = {},
  options: QualityRequestOptions = {},
): Promise<EvidencePage> {
  const suffix = buildQuery({
    after: query.after,
    limit: query.limit,
    from: query.from,
    until: query.until,
    source: query.source,
  })
  return request<EvidencePage>(`/plans/${encodeURIComponent(key)}/evidence${suffix}`, {
    timeoutMs: EVIDENCE_TIMEOUT_MS,
    ...options,
  })
}

export function fetchCandidate(
  jobId: string,
  options: QualityRequestOptions = {},
): Promise<CandidateResult> {
  return request<CandidateResult>(`/jobs/${encodeURIComponent(jobId)}/candidate`, { ...options })
}

/**
 * 一次显式执行的操作键。服务端只要求 1–128 字符且不以 periodic: 开头；
 * 同一键 + 同一版本重放会返回原执行，因此键必须在重试之间保持不变。
 */
export function newOperationKey(randomUUID = defaultRandomUUID()): string {
  return `manual:${randomUUID}`
}

function defaultRandomUUID(): string {
  const source = globalThis.crypto
  if (source && typeof source.randomUUID === 'function') return source.randomUUID()
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`
}

/** 供组合式函数注入的接口集合；测试用同样形状的桩替换。 */
export interface QualityApi {
  fetchPlans: typeof fetchPlans
  fetchPlan: typeof fetchPlan
  savePlan: typeof savePlan
  enqueuePlan: typeof enqueuePlan
  fetchOperation: typeof fetchOperation
  fetchJob: typeof fetchJob
  cancelJob: typeof cancelJob
  fetchEvidence: typeof fetchEvidence
  fetchCandidate: typeof fetchCandidate
}

export const qualityApi: QualityApi = {
  fetchPlans,
  fetchPlan,
  savePlan,
  enqueuePlan,
  fetchOperation,
  fetchJob,
  cancelJob,
  fetchEvidence,
  fetchCandidate,
}

// ---- 与 docs/quality-scheduler.md 的已知差异（以当前 DTO 为准） ----
//
// 1. GET /plans 的每一项只有 {key, version}；文档只写了“稳定键游标”，
//    没有说列表带 spec。名称、启停、周期和累计预算要逐个读取 GET /plans/{key}，
//    因此界面按行懒加载，不臆造未返回的字段。
// 2. PUT /plans/{key} 的回执是 {key, version, spec}，没有 reserved；
//    保存后必须重新读取方案才显示最新累计预留。
// 3. 服务端没有“按 operation_key 查询执行”的端点。丢失 202 回执后的“查回”
//    只能按原 operation_key + 原 expected_version 重放同一个 POST；服务端会返回
//    原执行。因此界面绝不能自动换键。
// 4. 服务端没有“列出某方案执行/任务”的端点，也没有按 line_id 反查目录名称的端点；
//    刷新页面后，执行回执不保留，只能从证据行（带 job_id）重新打开任务。
// 5. POST /jobs/{id}/cancel 的 409 同时覆盖“栅栏不匹配”和“任务已不在排队/执行中”，
//    消息不给区分原因，界面据回执状态解释。
// 6. GET /plans/{key}/evidence 按 id 升序（由早到晚）分页，after 是“更晚的 id”，
//    不是“更新的证据优先”；界面据此说明分页方向，不做倒序假象。
// 7. 方案范围（quality_plan_scopes）与登记状态没有在读接口里返回；
//    线路是否已登记只能在执行回执的 blocked/target_not_registered 里看到。
// 8. 浏览器可见快照只有 binding/source/registration_version/expires_at（presentation.rs）；
//    证据样本不再投影 concurrency_wait_ms；历史越界回执的 source/snapshot/evidence 为 null，
//    outcome 为 insufficient_evidence；候选可能返回 scope_changed（候选为 null）。
