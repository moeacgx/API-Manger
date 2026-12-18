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
import { reportUnauthorized, sessionEpoch, sessionSignal } from './session-guard'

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

/** 测速口径：文本/HTML 绘画走 text_*，原生图片走 image_*；stream 为流式，final 为只拿到最终结果。 */
export type OutputPerformanceMode = 'text_stream' | 'text_final' | 'image_stream' | 'image_final'
/** 输出 token 计数来自上游用量的哪个字段；没有用量为 null，不用网络块数代替。 */
export type OutputTokenSource = 'completion_tokens' | 'output_tokens'

/**
 * 单个样本的测速（output_performance v1）。所有时刻都是从同一请求发出起算的相对毫秒；
 * 数值是非负安全整数或 null（未测得），null 不等于 0。
 */
export interface OutputPerformance {
  version: 1
  mode: OutputPerformanceMode
  output_tokens: number | null
  output_token_source: OutputTokenSource | null
  request_duration_ms: number | null
  first_text_ms: number | null
  last_text_ms: number | null
  post_first_output_tokens: number | null
  first_preview_ms: number | null
  final_image_ms: number | null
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
  /**
   * 测速。键缺失 = 历史记录（测速上线前），null = 本样本未测得，'invalid' = 结构或时序不自洽；
   * 三者都不当 0、不参与计算，也不影响本样本的其他字段。
   */
  output_performance?: OutputPerformance | null | 'invalid'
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

/**
 * 服务端按精确 scope 投影出的正式渠道归属；只用于展示与跳转，名称不当作 ID 使用。
 * 缺失或 null 表示归属未知，界面不提供任何渠道操作。
 */
export interface EvidenceCatalogRef {
  site_id: string
  site_name: string
  group_id: string
  group_name: string
}

export interface VisibleEvidenceItem extends EvidenceItemBase {
  source: Source
  outcome: Outcome
  snapshot: PublicTargetSnapshot
  evidence: RoundEvidence
  /** 可选；隐藏条目没有该字段，也不额外暴露归属。 */
  catalog?: EvidenceCatalogRef | null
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
  /** 正式渠道（站点）筛选；只在指定时才进入请求，必须是合理的站点 ID。 */
  site_id?: string
}

/** 与服务端站点 ID 约束一致：1–200 个 ASCII 字母数字或 - _ . : /。 */
const SITE_ID_PATTERN = /^[A-Za-z0-9_.:/-]{1,200}$/

export function isValidSiteId(value: unknown): value is string {
  return typeof value === 'string' && SITE_ID_PATTERN.test(value)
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

export interface PlanDefaults {
  revision: number
  rounds: number
  interval_seconds: number
  minimum_observation_seconds: number
}

/** Read-only projection. Runtime adapter/plan approval is deliberately not inferred. */
export interface QualityTarget {
  line_id: string
  group_id: string
  site_id: string
  site_name: string
  group_name: string
  model_key: string
  model_name: string
  listed: boolean
  account_id: string | null
  account_name: string | null
  reason: string | null
  source: Source | null
  registration_version: number | null
  request_token_ceiling: number | null
  request_cost_micros_cny: number | null
  executor_verified: false
}

export type QualityTargetOption = Pick<QualityTarget, 'line_id' | 'group_id' | 'site_id' | 'site_name' | 'group_name' | 'model_key' | 'model_name' | 'listed' | 'account_id' | 'account_name'>
export interface QualityTargetPage { items: QualityTargetOption[]; page: number; has_more: boolean }

function isTargetOption(value: unknown): value is QualityTargetOption {
  if (!value || typeof value !== 'object') return false
  const item = value as Record<string, unknown>
  return ['line_id', 'group_id', 'site_id', 'site_name', 'group_name', 'model_key', 'model_name']
    .every(key => typeof item[key] === 'string' && (item[key] as string).length > 0) &&
    typeof item.listed === 'boolean' &&
    (item.account_id === null || typeof item.account_id === 'string') &&
    (item.account_name === null || typeof item.account_name === 'string')
}

export async function searchQualityTargets(q = '', page = 1, options: QualityRequestOptions = {}): Promise<QualityTargetPage> {
  const value = await request<QualityTargetPage>(`/targets${buildQuery({ q, page })}`, options)
  if (!value || !Array.isArray(value.items) || !Number.isInteger(value.page) || typeof value.has_more !== 'boolean' ||
      value.items.some(item => !isTargetOption(item))) {
    throw new QualityApiError('invalid_response')
  }
  return value
}

export async function fetchQualityTarget(line: string, options: QualityRequestOptions = {}): Promise<QualityTarget> {
  const value = await request<QualityTarget>(`/targets/${encodeURIComponent(line)}`, options)
  if (!isTargetOption(value) || value.line_id !== line ||
      value.executor_verified !== false ||
      (value.source !== null && !['authorized_trial', 'protocol_fixture', 'simulation'].includes(value.source)) ||
      (value.reason !== null && typeof value.reason !== 'string') ||
      (value.reason === null && (!Number.isSafeInteger(value.registration_version) ||
        !Number.isSafeInteger(value.request_token_ceiling) || !Number.isSafeInteger(value.request_cost_micros_cny)))) {
    throw new QualityApiError('invalid_response')
  }
  return value
}

async function planDefaults(options: RequestOptions): Promise<PlanDefaults> {
  const data = await request<PlanDefaults>('/plan-defaults', options)
  if (!data || !Number.isSafeInteger(data.revision) || data.revision < 1 ||
      !Number.isInteger(data.rounds) || data.rounds < 1 || data.rounds > 20 ||
      !Number.isInteger(data.interval_seconds) || data.interval_seconds < 1 || data.interval_seconds > 86400 ||
      !Number.isInteger(data.minimum_observation_seconds) || data.minimum_observation_seconds < 0 || data.minimum_observation_seconds > 604800) {
    throw new QualityApiError('invalid_response')
  }
  return data
}

export function fetchPlanDefaults(signal?: AbortSignal) {
  return planDefaults({ signal })
}

export function savePlanDefaults(body: PlanDefaults) {
  return planDefaults({ method: 'PUT', body })
}

interface GroupAvailability {
  site_id: string
  group_id: string
  line_id: string
  recorded_at: string
  samples: number
  passed: number
  p95_ms: number | null
}

export function fetchGroupAvailability(groups: string[], model: string | undefined, signal: AbortSignal) {
  const query = buildQuery({ groups: JSON.stringify(groups), model })
  return request<GroupAvailability[]>(`/group-availability${query}`, { signal })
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
  if (query.site_id !== undefined && !isValidSiteId(query.site_id)) {
    return Promise.reject(new QualityApiError('invalid'))
  }
  const suffix = buildQuery({
    after: query.after,
    limit: query.limit,
    from: query.from,
    until: query.until,
    source: query.source,
    site_id: query.site_id,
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

// ---- 受限作品（后端 artifacts.rs / quality_http.rs） ----
//
// 浏览器只拿到安全白名单元数据与一个任务内引用；作品正文（HTML / PNG）永远是
// 不透明附件：不内嵌、不注入 DOM、不当站外 URL、不进 iframe，只能经同源授权下载。
// 后端没有评分/复核写接口，也没有受信的复核提交合同，所以这里没有任何写操作；
// qualifies_for_intake 恒为 false，状态不会变成“已通过”或“可入库”。

export type ArtifactMedia = 'text/html' | 'image/png'
export type ArtifactCategory = 'html_drawing' | 'image_generation'
export type ArtifactServerState = 'manual_review_required' | 'unavailable' | 'expired'

export const ARTIFACT_REFERENCE_PATTERN = /^qa-[0-9a-f]{64}$/
const ARTIFACT_SAMPLE_PATTERN = /^(HtmlDrawing|ImageGeneration)-([1-9][0-9]?)$/
const SHA256_PATTERN = /^[0-9a-f]{64}$/
export const MAX_ARTIFACT_ITEMS = 128
/** PNG 至多 4 MiB；下载超过这个体积的响应一律拒绝。 */
export const MAX_ARTIFACT_BYTES = 4 * 1024 * 1024

/** 通过校验、可以展示的作品元数据。 */
export interface ArtifactItem {
  job_id: string
  round: number
  sample_id: string
  category: ArtifactCategory
  /** 样本序号（HtmlDrawing-2 → 2）。 */
  sample_index: number
  state: ArtifactServerState
  expires_at: string
  /** 恒为 false：本界面不会也不能把作品标成可入库。 */
  qualifies_for_intake: false
  /** 仅 manual_review_required 才有；不合规的引用不会出现在这里。 */
  reference: string | null
  sha256: string | null
  media_type: ArtifactMedia | null
  width: number | null
  height: number | null
  rule_version: string | null
  sample_bank_version: string | null
  check_version: string | null
}

/** 引用/摘要/媒体类型异常的条目：只显示“异常”，不提供下载，也不展示可疑字符串。 */
export interface RejectedArtifact {
  round: number | null
  sample_id: string | null
  reason: 'bad_reference' | 'bad_digest' | 'bad_media' | 'bad_sample' | 'bad_state' | 'bad_shape'
}

export interface ArtifactList {
  items: ArtifactItem[]
  rejected: RejectedArtifact[]
}

function textOrNull(value: unknown): string | null {
  return typeof value === 'string' && value.length > 0 && value.length <= 128 ? value : null
}

function dimensionOrNull(value: unknown): number | null {
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0 && value <= 1024
    ? value
    : null
}

/**
 * 严格解析作品列表。整体结构不对、条数超限、任何条目的 job_id 与请求的任务不一致
 * （越范围）都抛 invalid_response；单个条目的引用/摘要/媒体类型异常只拒绝该条目。
 */
export function parseArtifactList(value: unknown, jobId: string): ArtifactList {
  if (typeof value !== 'object' || value === null) throw new QualityApiError('invalid_response')
  const raw = (value as { items?: unknown }).items
  if (!Array.isArray(raw) || raw.length > MAX_ARTIFACT_ITEMS) {
    throw new QualityApiError('invalid_response')
  }
  const items: ArtifactItem[] = []
  const rejected: RejectedArtifact[] = []
  for (const entry of raw) {
    if (typeof entry !== 'object' || entry === null) {
      rejected.push({ round: null, sample_id: null, reason: 'bad_shape' })
      continue
    }
    const row = entry as Record<string, unknown>
    if (row.job_id !== jobId) throw new QualityApiError('invalid_response')
    const round =
      typeof row.round === 'number' && Number.isSafeInteger(row.round) && row.round >= 1
        ? row.round
        : null
    const sampleId = typeof row.sample_id === 'string' ? row.sample_id : null
    const sample = sampleId ? ARTIFACT_SAMPLE_PATTERN.exec(sampleId) : null
    if (round === null || !sampleId || !sample) {
      rejected.push({ round, sample_id: null, reason: 'bad_sample' })
      continue
    }
    const state = row.state
    if (state !== 'manual_review_required' && state !== 'unavailable' && state !== 'expired') {
      rejected.push({ round, sample_id: sampleId, reason: 'bad_state' })
      continue
    }
    const expiresAt = typeof row.expires_at === 'string' ? row.expires_at : ''
    if (Number.isNaN(Date.parse(expiresAt))) {
      rejected.push({ round, sample_id: sampleId, reason: 'bad_shape' })
      continue
    }
    const category: ArtifactCategory =
      sample[1] === 'HtmlDrawing' ? 'html_drawing' : 'image_generation'
    const base: ArtifactItem = {
      job_id: jobId,
      round,
      sample_id: sampleId,
      category,
      sample_index: Number(sample[2]),
      state,
      expires_at: expiresAt,
      qualifies_for_intake: false,
      reference: null,
      sha256: null,
      media_type: null,
      width: null,
      height: null,
      rule_version: null,
      sample_bank_version: null,
      check_version: null,
    }
    if (state === 'manual_review_required') {
      const expectedMedia: ArtifactMedia = category === 'html_drawing' ? 'text/html' : 'image/png'
      if (typeof row.reference !== 'string' || !ARTIFACT_REFERENCE_PATTERN.test(row.reference)) {
        rejected.push({ round, sample_id: sampleId, reason: 'bad_reference' })
        continue
      }
      if (typeof row.sha256 !== 'string' || !SHA256_PATTERN.test(row.sha256)) {
        rejected.push({ round, sample_id: sampleId, reason: 'bad_digest' })
        continue
      }
      // 媒体类型必须和样本类别一致，且只接受两种。
      if (row.media_type !== expectedMedia) {
        rejected.push({ round, sample_id: sampleId, reason: 'bad_media' })
        continue
      }
      base.reference = row.reference
      base.sha256 = row.sha256
      base.media_type = expectedMedia
      base.width = dimensionOrNull(row.width)
      base.height = dimensionOrNull(row.height)
      base.rule_version = textOrNull(row.rule_version)
      base.sample_bank_version = textOrNull(row.sample_bank_version)
      base.check_version = textOrNull(row.check_version)
    }
    items.push(base)
  }
  return { items, rejected }
}

export function fetchArtifacts(
  jobId: string,
  options: QualityRequestOptions = {},
): Promise<ArtifactList> {
  return request<unknown>(`/jobs/${encodeURIComponent(jobId)}/artifacts`, { ...options }).then(
    (value) => parseArtifactList(value, jobId),
  )
}

export interface ArtifactFile {
  blob: Blob
  filename: string
}

/**
 * 边读边计数，超过上限立即停止：取消未读正文并中止连接，然后抛 invalid_response。
 * 只保留已通过的块，因此内存上限就是 limit 加一个块，不会先整体读入再检查。
 * 声明的 Content-Length 超出上限可以提前拒绝，但始终以实际字节数为准。
 * 不使用无界的 blob()/arrayBuffer() 作为回退：没有可读正文就算空正文。
 */
async function readBounded(
  response: Response,
  limit: number,
  stop: () => void,
): Promise<Uint8Array<ArrayBuffer>> {
  const declared = response.headers?.get('content-length')?.trim()
  if (declared && /^\d+$/.test(declared)) {
    const size = Number(declared)
    if (!Number.isSafeInteger(size) || size > limit) {
      discardBody(response)
      stop()
      throw new QualityApiError('invalid_response', response.status)
    }
  }
  const body = response.body
  if (!body) {
    stop()
    throw new QualityApiError('invalid_response', response.status)
  }
  const reader = body.getReader()
  const chunks: Uint8Array<ArrayBufferLike>[] = []
  let total = 0
  try {
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      if (!value) continue
      total += value.byteLength
      if (total > limit) {
        await reader.cancel().catch(() => undefined)
        stop()
        throw new QualityApiError('invalid_response', response.status)
      }
      chunks.push(value)
    }
  } finally {
    try {
      reader.releaseLock()
    } catch {
      // 已取消的流不能再释放锁；忽略。
    }
  }
  const bytes = new Uint8Array(new ArrayBuffer(total))
  let offset = 0
  for (const chunk of chunks) {
    bytes.set(chunk, offset)
    offset += chunk.byteLength
  }
  return bytes
}

/** 放弃未读正文：取消流，避免继续占用连接或内存。 */
function discardBody(response: Response): void {
  try {
    void response.body?.cancel().catch(() => undefined)
  } catch {
    // 流已锁定或已关闭；没有可取消的内容。
  }
}

/** 非成功响应只读很小一段用于取安全 message；读不到或超限就回退到通用状态映射。 */
const ERROR_BODY_LIMIT = 4096

/**
 * 同源授权下载：带会话 cookie，绑定当前会话代际（代际结束即取消，晚到响应丢弃，
 * 401 通知会话层）。响应必须是不透明附件（application/octet-stream + attachment），
 * 否则拒绝；体积超过 4 MiB 也拒绝。文件名由媒体类型决定，不取自响应或引用。
 * 返回 Blob，由调用方触发保存；这里不创建 URL，不渲染，不执行。
 */
export async function downloadArtifact(
  jobId: string,
  item: Pick<ArtifactItem, 'reference' | 'media_type'>,
  options: QualityRequestOptions = {},
): Promise<ArtifactFile> {
  const reference = item.reference
  if (!reference || !ARTIFACT_REFERENCE_PATTERN.test(reference) || !item.media_type) {
    throw new QualityApiError('invalid', undefined, '作品引用不合规，已阻止下载')
  }
  const startedIn = sessionEpoch()
  const scope = sessionSignal()
  if (options.signal?.aborted || scope.aborted) throw new QualityApiError('cancelled')

  const controller = new AbortController()
  let timedOut = false
  const timer = setTimeout(() => {
    timedOut = true
    controller.abort()
  }, options.timeoutMs ?? 20000)
  const forward = () => controller.abort()
  options.signal?.addEventListener('abort', forward, { once: true })
  scope.addEventListener('abort', forward, { once: true })
  const fetchImpl: typeof fetch =
    options.fetchImpl ?? ((input, init) => globalThis.fetch(input, init))

  try {
    const response = await fetchImpl(
      `${QUALITY_BASE}/jobs/${encodeURIComponent(jobId)}/artifacts/${reference}`,
      {
        method: 'GET',
        cache: 'no-store',
        credentials: 'same-origin',
        redirect: 'error',
        signal: controller.signal,
      },
    )
    if (startedIn !== sessionEpoch()) {
      discardBody(response)
      controller.abort()
      throw new QualityApiError('cancelled')
    }
    if (response.status === 401) reportUnauthorized(startedIn)
    if (!response.ok) {
      let message: string | undefined
      if (response.status !== 403) {
        try {
          const bytes = await readBounded(response, ERROR_BODY_LIMIT, () => controller.abort())
          message = readErrorMessage(new TextDecoder().decode(bytes))
        } catch (error) {
          // 错误正文不可读或超限：只用状态码映射，不回显原始文本。
          if (!(error instanceof QualityApiError) || error.kind !== 'invalid_response') throw error
          message = undefined
        }
      } else {
        // 403 不回显正文，也不再读取。
        discardBody(response)
        controller.abort()
      }
      throw new QualityApiError(kindForStatus(response.status), response.status, message)
    }
    const type = response.headers?.get('content-type')?.split(';')[0]?.trim().toLowerCase()
    const disposition = response.headers?.get('content-disposition') ?? ''
    if (type !== 'application/octet-stream' || !/^attachment\b/i.test(disposition)) {
      discardBody(response)
      controller.abort()
      throw new QualityApiError('invalid_response', response.status)
    }
    const bytes = await readBounded(response, MAX_ARTIFACT_BYTES, () => controller.abort())
    if (startedIn !== sessionEpoch()) {
      controller.abort()
      throw new QualityApiError('cancelled')
    }
    if (bytes.byteLength === 0) {
      controller.abort()
      throw new QualityApiError('invalid_response', response.status)
    }
    return {
      blob: new Blob([bytes], { type: 'application/octet-stream' }),
      filename: item.media_type === 'image/png' ? 'artifact.png' : 'artifact.html',
    }
  } catch (error) {
    if (error instanceof QualityApiError) throw error
    if (timedOut) throw new QualityApiError('timeout')
    if (options.signal?.aborted || scope.aborted) throw new QualityApiError('cancelled')
    throw new QualityApiError('network')
  } finally {
    clearTimeout(timer)
    options.signal?.removeEventListener('abort', forward)
    scope.removeEventListener('abort', forward)
  }
}

/** 供组合式函数注入的接口集合；测试用同样形状的桩替换。 */
export interface QualityApi {
  /** Optional for existing injected clients; production always supplies these readers. */
  fetchQualityTarget?: typeof fetchQualityTarget
  searchQualityTargets?: typeof searchQualityTargets
  fetchPlanDefaults?: typeof fetchPlanDefaults
  fetchPlans: typeof fetchPlans
  fetchPlan: typeof fetchPlan
  savePlan: typeof savePlan
  enqueuePlan: typeof enqueuePlan
  fetchOperation: typeof fetchOperation
  fetchJob: typeof fetchJob
  cancelJob: typeof cancelJob
  fetchEvidence: typeof fetchEvidence
  fetchCandidate: typeof fetchCandidate
  fetchArtifacts: typeof fetchArtifacts
  downloadArtifact: typeof downloadArtifact
}

export const qualityApi: QualityApi = {
  fetchQualityTarget,
  searchQualityTargets,
  fetchPlanDefaults,
  fetchPlans,
  fetchPlan,
  savePlan,
  enqueuePlan,
  fetchOperation,
  fetchJob,
  cancelJob,
  fetchEvidence,
  fetchCandidate,
  fetchArtifacts,
  downloadArtifact,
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
// 9. 作品接口（后端 61308f7）：GET /jobs/{id}/artifacts 返回 {items}，最多 128 条，
//    状态只有 manual_review_required / unavailable / expired，qualifies_for_intake 恒为 false；
//    引用 qa-<64 位小写十六进制>，只在任务路径内解析。下载是 application/octet-stream 的 attachment。
//    后端没有评分/复核写接口，因此本界面没有任何写操作；快照缺失的任务读取会失败，界面不发请求。
