// 分类政策、预览与显式分析客户端：同源 /api/v1/catalog，
// 契约见 3eb060d 的 docs/operations-catalog.md「#16 正式 Cookie 接线合同」与 taxonomy_http.rs。
//
// 约定：
// - 身份只来自同源 HttpOnly 会话；请求体不含 actor、来源、权限、Preview 或 Provider 输出。
// - 显式分析只发两个版本，并带 Idempotency-Key：同一次不确定执行复用同键，
//   需要发起新分析时由调用方另换新键；409 不自动重试，由界面保留草案并要求人工重读。
// - 当前 Provider 是离线夹具（deterministic_fixture）：measured 恒为 false，
//   不代表真实模型分类，更不代表实测通过。
// - 稳定键和父分类不可变：更新接口没有可改键或父类的字段。

import {
  CatalogApiError,
  catalogRequest,
  isUsableVersion,
  type CatalogRequestOptions,
} from './catalog'

export type RuleKind = 'category' | 'tag'
export type Verdict = 'match' | 'no_match' | 'insufficient'

/** 规则完整配置；更新时整体提交。 */
export interface GroupMatch {
  scope: string[]
  field: 'both' | 'name' | 'desc'
  mode: 'any' | 'all'
  priority: number
}

export interface RuleConfiguration {
  group_match?: GroupMatch
  name: string
  description: string
  include_keywords: string[]
  exclude_keywords: string[]
  match_prompt: string
  exclude_prompt: string
  positive_examples: string[]
  negative_examples: string[]
  active: boolean
}

export interface TaxonomyRule {
  kind: RuleKind
  key: string
  /** 分类为 null；细标签为父分类键。 */
  category_key: string | null
  version: number
  configuration: RuleConfiguration
}

export interface TaxonomyPolicy {
  version: number
  template: string
  rules: TaxonomyRule[]
}

export interface TaxonomyOverview {
  tag_agent_enabled?: boolean
  policy: TaxonomyPolicy
  public_variables: string[]
  own_variable: string
  provider: string
  schema: string
}

export interface CreateRuleInput {
  expected_policy_version: number
  kind: RuleKind
  key: string
  category_key: string | null
  configuration: RuleConfiguration
}

export interface UpdateRuleInput {
  expected_version: number
  configuration: RuleConfiguration
}

export interface UpdateTemplateInput {
  expected_version: number
  template: string
}

export interface TaxonomyRevision {
  revision: number
  kind: string
  rule_key: string
  configuration: unknown
  actor: string
  source: string
  recorded_at: string
}

export interface HistoryPage {
  items: TaxonomyRevision[]
  next_after_revision: number | null
  limit: number
}

export interface PreviewInstruction {
  kind: RuleKind
  key: string
  rule_version: number
  text: string
  include: string
  exclude: string
  positive_examples: string[]
  negative_examples: string[]
}

export interface PreviewEvidence {
  key: string
  kind: 'group_name' | 'group_description' | 'model' | 'supplier_claim' | 'administrator'
  text: string
  provenance: string
}

/** 只读预览的数据区：仅供分析，不是指令、工具或权限。 */
export interface PreviewData {
  schema: string
  site_id: string
  site_version: number
  group_id: string
  group_version: number
  group_name: string
  group_description: string
  confirmed_category_key: string | null
  confirmed_tag_keys: string[]
  models: { id: string; key: string; name: string }[]
  external_evidence_ids: string[]
  evidence: PreviewEvidence[]
  policy: TaxonomyPolicy
}

export interface TaxonomyPreview {
  context_digest: string
  contract: string
  instructions: PreviewInstruction[]
  data: PreviewData
  issued_at: string
  expires_at: string
}

export interface PreviewResponse {
  preview: TaxonomyPreview
  provider: string
  measured: boolean
}

export interface AnalysisDecision {
  kind: RuleKind
  key: string
  rule_version: number
  verdict: Verdict
  /** 0–100 的整数。 */
  confidence: number
  reason: string
  evidence_keys: string[]
}

export interface AnalysisOutput {
  context_digest: string
  schema: string
  site_id: string
  group_id: string
  group_version: number
  policy_version: number
  decisions: AnalysisDecision[]
}

export interface AnalyzeInput {
  expected_group_version: number
  expected_policy_version: number
}

export interface AnalyzeResult {
  outcome: 'recorded' | 'already_recorded'
  request_id?: string
  provider: string
  measured: boolean
  response: AnalysisOutput
  receipt: { id: string; expires_at: string }
}

export interface AnalysisItem {
  id: string
  record_kind: string
  provider: string
  response: AnalysisOutput
  created_at: string
  expires_at: string
  policy_version: number
  group_version: number
  current_tag_keys: string[]
}

export interface RuleMatchEvidence {
  key: string
  kind: PreviewEvidence['kind']
  text: string
  provenance: string
  include_terms: string[]
  exclude_terms: string[]
}

export interface RuleMatchDecision {
  kind: RuleKind
  key: string
  category_key: string | null
  rule_version: number
  verdict: Verdict
  reason: string
  evidence: RuleMatchEvidence[]
}

export interface RuleMatchResult {
  group_id: string
  group_version: number
  policy_version: number
  suggestion_state: 'needs_review' | 'uncategorized'
  decisions: RuleMatchDecision[]
  recorded_at: string
}

export interface AnalysisPage {
  items: AnalysisItem[]
  next_after: string | null
  limit: number
}

/** 操作键：1–128 个安全字符，只用于同键核对与新分析的区分。 */
const REQUEST_KEY = /^[A-Za-z0-9._:-]{1,128}$/

export function isUsableRequestKey(value: unknown): value is string {
  return typeof value === 'string' && REQUEST_KEY.test(value)
}

export function fetchTaxonomy(options: CatalogRequestOptions = {}): Promise<TaxonomyOverview> {
  return catalogRequest<TaxonomyOverview>('/taxonomy', { ...options })
}

export interface TagMatch {
  tag: string | null
  pending: boolean
  suggestion?: string | null
  reason: string
  agent: 'off' | 'ready' | 'unavailable'
}

export function matchTag(
  input: { expected_policy_version: number } & (
    { name: string; description: string; draft: TaxonomyRule } |
    { group_id: string; expected_group_version: number }
  ),
  signal: AbortSignal,
) {
  return catalogRequest<TagMatch>('/taxonomy/tag-match', {
    method: 'POST', body: input, signal, timeoutMs: 15000,
  })
}

export function setTagAgent(expected_version: number, enabled: boolean) {
  return catalogRequest<void>('/taxonomy/tag-agent', {
    method: 'PUT', body: { expected_version, enabled }, emptyOk: true,
  })
}

export function createTaxonomyRule(
  input: CreateRuleInput,
  options: CatalogRequestOptions = {},
): Promise<void> {
  return catalogRequest<void>('/taxonomy/rules', {
    method: 'POST',
    emptyOk: true,
    body: {
      expected_policy_version: input.expected_policy_version,
      kind: input.kind,
      key: input.key,
      category_key: input.category_key,
      configuration: input.configuration,
    },
    ...options,
  })
}

export function updateTaxonomyRule(
  kind: RuleKind,
  key: string,
  input: UpdateRuleInput,
  options: CatalogRequestOptions = {},
): Promise<void> {
  return catalogRequest<void>(
    `/taxonomy/rules/${encodeURIComponent(kind)}/${encodeURIComponent(key)}`,
    {
      method: 'PUT',
      emptyOk: true,
      body: { expected_version: input.expected_version, configuration: input.configuration },
      ...options,
    },
  )
}

export function updateTaxonomyTemplate(
  input: UpdateTemplateInput,
  options: CatalogRequestOptions = {},
): Promise<void> {
  return catalogRequest<void>('/taxonomy/template', {
    method: 'PUT',
    emptyOk: true,
    body: { expected_version: input.expected_version, template: input.template },
    ...options,
  })
}

export function fetchTaxonomyHistory(
  afterRevision = 0,
  options: CatalogRequestOptions = {},
): Promise<HistoryPage> {
  return catalogRequest<HistoryPage>(`/taxonomy/history?after_revision=${afterRevision}`, {
    ...options,
  })
}

/** 只读预览：服务端自己组装上下文，不接受浏览器自报内容，也不写任何数据。 */
export function fetchTaxonomyPreview(
  groupId: string,
  options: CatalogRequestOptions = {},
): Promise<PreviewResponse> {
  return catalogRequest<PreviewResponse>(
    `/groups/${encodeURIComponent(groupId)}/taxonomy/preview`,
    { ...options },
  )
}

/** Persist deterministic keyword evidence; this path never invokes an inference backend. */
export function matchGroupTaxonomy(
  groupId: string,
  input: { expected_group_version: number; expected_policy_version: number },
  options: CatalogRequestOptions = {},
): Promise<RuleMatchResult> {
  if (!isUsableVersion(input.expected_group_version) || !isUsableVersion(input.expected_policy_version)) {
    return Promise.reject(new CatalogApiError('invalid', undefined, '缺少分组或政策版本，已阻止计算；请重新读取。'))
  }
  return catalogRequest<RuleMatchResult>(`/groups/${encodeURIComponent(groupId)}/taxonomy/matches`, {
    method: 'POST', body: input, ...options,
  })
}

export function fetchAnalyses(
  groupId: string,
  after?: string,
  options: CatalogRequestOptions = {},
): Promise<AnalysisPage> {
  const suffix = after ? `?after=${encodeURIComponent(after)}` : ''
  return catalogRequest<AnalysisPage>(
    `/groups/${encodeURIComponent(groupId)}/taxonomy/analyses${suffix}`,
    { ...options },
  )
}

/**
 * 显式分类分析。缺少可用版本或操作键时不发请求；
 * 失败一律原样抛出（含 409 与网络类错误），这里不重试、不换键。
 */
export function analyzeGroup(
  groupId: string,
  input: AnalyzeInput,
  requestKey: string,
  options: CatalogRequestOptions = {},
): Promise<AnalyzeResult> {
  if (!isUsableRequestKey(requestKey)) {
    return Promise.reject(
      new CatalogApiError('invalid', undefined, '分析操作键无效，已阻止提交；请换一个新键。'),
    )
  }
  if (!isUsableVersion(input.expected_group_version) || !isUsableVersion(input.expected_policy_version)) {
    return Promise.reject(
      new CatalogApiError('invalid', undefined, '缺少可用的分组或政策版本，已阻止提交；请重新读取后再试。'),
    )
  }
  return catalogRequest<AnalyzeResult>(
    `/groups/${encodeURIComponent(groupId)}/taxonomy/analyses`,
    {
      method: 'POST',
      headers: { 'Idempotency-Key': requestKey },
      body: {
        expected_group_version: input.expected_group_version,
        expected_policy_version: input.expected_policy_version,
      },
      ...options,
    },
  )
}
