// 渠道目录客户端：同源 /api/v1/catalog，契约见
// .tmp/m1-kickoff-2026-12-02/catalog-contract.md。
//
// 约定：
// - 身份来自同源 HttpOnly 会话 cookie，由浏览器自动携带；客户端不读取、不存储、
//   不回显任何凭据，请求不带 Authorization 头（传输层见 http.ts）。
// - 401 会结束当前会话代际并取消在途请求；403 保留会话，由调用方显示权限不足。
// - 不提供任何 mock 回退：请求失败就按错误返回，由界面显示真实状态。
// - 请求与响应使用 snake_case；金额与倍率是服务端给出的十进制字符串，这里只透传，
//   不做浮点折算，避免把未知值补成 0。
// - 错误体为 {"error":{"code","message"}}；只取 code/message，不展示驱动详情。

import {
  METADATA_REQUEST_MAX_BYTES,
  buildIconPayload,
  displayNameMessage,
  metadataBodyBytes,
  normalizeDisplayName,
  parseMetadataReceipt,
  type IconMediaType,
  type MetadataExpectation,
} from '@/lib/catalog-metadata'
import { readErrorCode, readErrorMessage, sendProtected, TransportError } from './http'

export const CATALOG_BASE = '/api/v1/catalog'
export const DEFAULT_CATALOG_TIMEOUT_MS = 8000
export const DEFAULT_LIMIT = 25

export type CollectionState = 'collected' | 'uncollected'
export type AuthorizationState = 'unconfigured' | 'authorized' | 'expired'
export type QuoteState = 'comparable' | 'unverified' | 'stale' | 'incomparable'

export interface Quote {
  state: QuoteState
  nominal_multiplier: string | null
  effective_multiplier: string | null
  currency: string | null
  billing_unit: string | null
  checked_at: string | null
}

export interface ModelLine {
  id: string
  model_key: string
  model_name: string
  listed: boolean
  quote: Quote
}

export interface SiteSummary {
  id: string
  name: string
  entry_url: string
  collection_state: CollectionState
  authorization_state: AuthorizationState
  group_count: number
  account_count?: number
  configured_count?: number
  /** 契约允许增量字段：站点详情里的原始字段会一并返回，界面按原样展示。 */
  [key: string]: unknown
}

export type TagVerdict = 'match' | 'no_match' | 'insufficient'

/**
 * 后端 catalog_suggestions 的一行，原样出现在 SiteDetail.groups[].suggested_tag_keys。
 * verdict 只有 match / no_match / insufficient；confidence 为 0–100 的整数（Rust u8）；
 * evidence 是原始证据字符串，不做解析或改写。
 */
export interface TagSuggestion {
  key: string
  verdict: TagVerdict
  confidence: number
  reason: string
  evidence: string
  created_at: string
}

export interface GroupRawSource {
  source: string
  channel_id: string
  upstream_key: string
  account_id: string
  captured_at: string
  snapshot_id: string
}

export interface GroupInfo {
  id: string
  name: string
  description: string
  /** 与 Rust 的 Option<String> 对齐：未分类的分组为 null。 */
  category_key: string | null
  confirmed_tag_keys: string[]
  suggested_tag_keys: TagSuggestion[]
  /**
   * 分类乐观并发版本：正整数，编辑器打开时取快照，提交时作为 expected_version。
   * 后端未返回时为 undefined/null——此时没有可用版本，不能保存。
   */
  version?: number | null
  lines: ModelLine[]
  /** Historical account-group value, independent of model quote eligibility. */
  raw_multiplier?: string | null
  raw_source?: GroupRawSource | null
}

export interface SourceRef {
  name: string
  url: string
  captured_at: string
}

export interface SiteDetail {
  site: SiteSummary
  groups: GroupInfo[]
  sources: SourceRef[]
}

export interface TagItem {
  key: string
  name: string
  category_key: string
  active: boolean
}

export interface LineItem extends ModelLine {
  site_id: string
  site_name: string
  group_id: string
  group_name: string
  category_key: string
  confirmed_tag_keys: string[]
}

export interface PageResult<T> {
  items: T[]
  total: number
  page: number
  limit: number
}

export interface LineQuery {
  model_key?: string
  category_key?: string
  tag_key?: string
  q?: string
  /** 服务端支持 multiplier 与 name；名称排序适合从目录挑选线路。 */
  sort?: 'multiplier' | 'name'
  page?: number
  limit?: number
}

export interface GroupCatalogModel {
  line_id: string | null
  key: string | null
  name: string
  listed: boolean | null
  vendor_key: string | null
  vendor_name: string | null
  vendor_state: 'confirmed' | 'needs_review' | null
  vendor_version: number | null
  vendor_evidence_url: string | null
}

export interface GroupCatalogSourceReference {
  source: string
  stable_id: string
  snapshot_id: string
  url: string | null
  captured_at: string
  review_required: boolean
  raw_multiplier: string | null
  source_revision?: string
  channel_id?: string
  group_id?: string
}

export interface GroupCatalogRow {
  has_token?: boolean
  matched_tag?: string | null
  tag_pending?: boolean
  group_description?: string
  section_key?: string
  lowest_quote?: { model_key: string; checked_at: string; effective_multiplier: string } | null
  row_id: string
  record_kind: 'catalog_group' | 'account_group' | 'public_reference'
  site_id: string | null
  site_name: string | null
  entry_url: string | null
  collection_state: CollectionState | 'unknown'
  authorization_state: AuthorizationState | null
  account_id: string | null
  account_name: string | null
  account_parent_id: string | null
  account_balance_scale: string | null
  source_channel_enabled: boolean | null
  source_group_available: boolean | null
  account_source: string | null
  channel_id: string | null
  vendor: string | null
  platform: string | null
  group_id: string | null
  group_version: number | null
  upstream_key: string
  group_name: string
  category_key: string | null
  classification_state: 'confirmed' | 'needs_review' | 'uncategorized' | 'not_applicable'
  classification_source: string | null
  classification_actor_id: number | null
  classification_at: string | null
  classification_matches: {
    kind: 'category' | 'tag'
    key: string
    category_key: string | null
    rule_version: number
    verdict: 'match' | 'no_match' | 'insufficient'
    reason: string
    evidence: {
      key: string
      kind: 'group_name' | 'group_description' | 'model' | 'supplier_claim' | 'administrator'
      text: string
      provenance: string
      include_terms: string[]
      exclude_terms: string[]
    }[]
    recorded_at: string
  }[]
  tag_keys: string[]
  models: GroupCatalogModel[]
  model_keys: string[]
  aliases: string[]
  vendor_keys: string[]
  vendor_assignments: GroupModelVendor[]
  group_vendor_assignments: GroupModelVendor[]
  line_count: number
  listed_line_count: number
  raw_multiplier: string | null
  quote_state: 'select_model' | 'model_not_linked' | 'unknown' | 'unverified' | 'stale' | 'incomparable' | 'verified' | 'public_reference'
  quote_model_key: string | null
  quote_model_name: string | null
  nominal_multiplier: string | null
  effective_multiplier: string | null
  currency: string | null
  billing_unit: string | null
  checked_at: string | null
  price_rank: number | null
  rank_state: 'not_requested' | 'reference_only' | 'select_model' | 'purpose_unknown' | 'vendor_unknown' | 'quote_unknown' | 'ranked'
  source_references: GroupCatalogSourceReference[]
}

export interface GroupModelVendor {
  model_key: string
  vendor_key: string | null
  vendor_name: string | null
  state: 'confirmed' | 'needs_review'
  version: number
  evidence_url: string | null
}

export interface VendorItem {
  key: string
  name: string
  evidence_url: string
  active: boolean
}

export interface AccountItem {
  id: string
  display_name: string
  version: number
  source: string | null
  channel_id: string | null
  platform: string | null
  configured: boolean
  verified_at: string | null
}

export interface SiteAccounts {
  site_id: string
  legacy_pending: boolean
  items: AccountItem[]
}

export interface CreateVendorInput {
  key: string
  name: string
  evidence_url: string
}

export interface SaveGroupModelVendorInput {
  expected_group_version: number
  model_key: string
  expected_attribution_version: number
  vendor_key: string | null
  state: 'confirmed' | 'needs_review'
  evidence_url: string | null
}

export interface ModelVendorRuleRecord {
  namespace: 'model_key' | 'public_name'
  identifier: string
  version: number
  vendor_key: string | null
  vendor_name: string | null
  evidence_url: string | null
  state: 'confirmed' | 'needs_review'
}

export interface SaveModelVendorRuleInput {
  namespace: ModelVendorRuleRecord['namespace']
  identifier: string
  expected_version: number
  vendor_key: string | null
  evidence_url: string | null
}

export interface GroupModelVendorReceipt {
  group_id: string
  site_id: string
  group_version: number
  model_key: string
  vendor_key: string | null
  state: 'confirmed' | 'needs_review'
  evidence_url: string | null
  version: number
}

export interface GroupCatalogQuery {
  source_records?: boolean
  sync_revision?: string
  section?: string
  scope?: 'all' | CollectionState
  site_id?: string
  account_id?: string
  q?: string
  vendor?: string
  platform?: string
  category_key?: string
  classification_state?: 'confirmed' | 'needs_review' | 'uncategorized'
  tag_key?: string
  model_key?: string
  sort?: 'group' | 'multiplier' | 'multiplier_desc' | 'price'
  page?: number
  limit?: number
}

export interface GroupCatalogResult {
  vendors?: { key: string; name: string }[]
  sync_revision?: string
  sections?: { key: string; name: string; count: number }[]
  items: GroupCatalogRow[]
  total: number
  page: number
  limit: number
  sort: 'group' | 'multiplier' | 'multiplier_desc' | 'price'
  counts: { all: number; collected: number; uncollected: number; unknown: number }
}

export interface SiteQuery {
  discovery_source?: string
  q?: string
  page?: number
  limit?: number
  /**
   * 按收录状态筛选。服务端按该状态过滤并分页，
   * 返回的 items/total 就是当前页签的事实，调用方不再二次筛选。
   */
  collection_state?: CollectionState
}

export interface CreateSiteInput {
  name: string
  entry_url: string
}

export interface CreateTagInput {
  key: string
  name: string
  category_key: string
  description?: string
  match_prompt?: string
  exclude_prompt?: string
}

export interface ClassificationInput {
  expected_policy_version?: number
  /** 字符串为确认的用途；显式 null 表示“待判断”，此时 tag_keys 必须为空。 */
  category_key: string | null
  tag_keys: string[]
  /** 打开编辑器时的 group.version 快照，必须是正整数。 */
  expected_version: number
}

/** 版本只接受正整数；缺失、0、小数、字符串都不是可用版本。 */
export function isUsableVersion(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0
}

export type CatalogErrorKind =
  | 'unauthorized'
  | 'forbidden'
  | 'not_found'
  | 'conflict'
  | 'invalid'
  | 'too_large'
  | 'unsupported_media'
  | 'failed'
  | 'network'
  | 'timeout'
  | 'invalid_response'
  | 'cancelled'

export class CatalogApiError extends Error {
  readonly kind: CatalogErrorKind
  readonly status?: number
  /** 服务端稳定错误码（如 conflict、stale_context、provider_timeout）；没有则为 undefined。 */
  readonly code?: string

  constructor(kind: CatalogErrorKind, status?: number, message?: string, code?: string) {
    super(message ?? kind)
    this.name = 'CatalogApiError'
    this.kind = kind
    this.status = status
    this.code = code
  }
}

export interface RequestOptions {
  method?: 'GET' | 'POST' | 'PUT' | 'DELETE'
  body?: unknown
  /** 额外请求头（如 Idempotency-Key）；传输层会丢弃 Authorization 与 Cookie。 */
  headers?: Record<string, string>
  /** 请求前缀，默认 /api/v1/catalog；来源与发现接口使用 /api/v1/discovery。 */
  base?: string
  /** 成功响应允许空正文（201/204 的写入）；其余情况空正文仍是 invalid_response。 */
  emptyOk?: boolean
  /**
   * 只接受这一个成功状态码。同步资料 PUT 只返回 200；202 等其它 2xx 不能证明写入已提交。
   * 不设置时保持通用传输的原行为。
   */
  successStatus?: number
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

function kindForStatus(status: number): CatalogErrorKind {
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  if (status === 404) return 'not_found'
  if (status === 409) return 'conflict'
  if (status === 413) return 'too_large'
  if (status === 415) return 'unsupported_media'
  if (status === 422) return 'invalid'
  return 'failed'
}

async function request<T>(path: string, options: RequestOptions): Promise<T> {
  let response
  try {
    response = await sendProtected(`${options.base ?? CATALOG_BASE}${path}`, {
      method: options.method,
      body: options.body,
      headers: options.headers,
      signal: options.signal,
      timeoutMs: options.timeoutMs ?? DEFAULT_CATALOG_TIMEOUT_MS,
      fetchImpl: options.fetchImpl,
    })
  } catch (error) {
    if (error instanceof TransportError) throw new CatalogApiError(error.failure)
    throw new CatalogApiError('network')
  }

  if (!response.ok) {
    // 403 只给固定文案，不回显服务端正文。
    const message = response.status === 403 ? undefined : readErrorMessage(response.text)
    const code = response.status === 403 ? undefined : readErrorCode(response.text)
    throw new CatalogApiError(kindForStatus(response.status), response.status, message, code)
  }
  if (options.successStatus !== undefined && response.status !== options.successStatus) {
    // 合同只允许一个成功状态码：其它 2xx 一律结果未知，不能按成功解析。
    throw new CatalogApiError('invalid_response', response.status)
  }
  if (response.status === 204 || (options.emptyOk === true && response.text === '')) {
    return undefined as T
  }
  try {
    return JSON.parse(response.text) as T
  } catch {
    throw new CatalogApiError('invalid_response', response.status)
  }
}

/** 分类、收藏、来源等同域客户端共用同一条受保护请求通道。 */
export { request as catalogRequest }

export interface CatalogRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export function fetchLines(
  query: LineQuery,
  options: CatalogRequestOptions = {},
): Promise<PageResult<LineItem>> {
  const suffix = buildQuery({
    model_key: query.model_key,
    category_key: query.category_key,
    tag_key: query.tag_key,
    q: query.q,
    sort: query.sort ?? 'multiplier',
    page: query.page ?? 1,
    limit: query.limit ?? DEFAULT_LIMIT,
  })
  return request<PageResult<LineItem>>(`/lines${suffix}`, { ...options })
}

export interface ModelDirectoryRow {
  key: string
  name: string
  vendor: string | null
  sites: number
  groups: number
  minimum: string | null
  effective_minimum?: string | null
}
export interface ModelDirectory extends PageResult<ModelDirectoryRow> {
  vendors: { key: string; name: string }[]
}
export function fetchModelDirectory(query: GroupCatalogQuery, options: CatalogRequestOptions = {}) {
  const suffix = buildQuery({ sort: query.sort ?? 'multiplier', q: query.q, category_key: query.category_key,
    vendor: query.vendor, tag_key: query.tag_key, page: query.page, limit: query.limit })
  return request<ModelDirectory>(`/models${suffix}`, options)
}

export function fetchGroupCatalog(
  query: GroupCatalogQuery,
  options: CatalogRequestOptions = {},
): Promise<GroupCatalogResult> {
  const suffix = buildQuery({
    source_records: query.source_records ? 'true' : undefined,
    sync_revision: query.sync_revision,
    section: query.section,
    scope: query.scope ?? 'all',
    site_id: query.site_id,
    account_id: query.account_id,
    q: query.q,
    vendor: query.vendor,
    platform: query.platform,
    category_key: query.category_key,
    classification_state: query.classification_state,
    tag_key: query.tag_key,
    model_key: query.model_key,
    sort: query.sort ?? 'group',
    page: query.page ?? 1,
    limit: query.limit ?? DEFAULT_LIMIT,
  })
  return request<GroupCatalogResult>(`/groups/ranking${suffix}`, { ...options })
}

export function fetchVendors(options: CatalogRequestOptions = {}): Promise<{ items: VendorItem[] }> {
  return request<{ items: VendorItem[] }>('/vendors', { ...options })
}

export function createVendor(
  input: CreateVendorInput,
  options: CatalogRequestOptions = {},
): Promise<VendorItem> {
  return request<VendorItem>('/vendors', { method: 'POST', body: input, ...options })
}

export function fetchGroupVendorAttributions(
  groupId: string,
  options: CatalogRequestOptions = {},
): Promise<{ site_id: string; group_id: string; group_version: number; items: GroupModelVendor[] }> {
  return request(`/groups/${encodeURIComponent(groupId)}/vendor-attributions`, { ...options })
}

export function saveGroupModelVendor(
  groupId: string,
  input: SaveGroupModelVendorInput,
  options: CatalogRequestOptions = {},
): Promise<GroupModelVendorReceipt> {
  return request<GroupModelVendorReceipt>(`/groups/${encodeURIComponent(groupId)}/vendor-attributions`, {
    method: 'PUT', body: input, ...options,
  })
}

export function fetchModelVendorRule(
  namespace: ModelVendorRuleRecord['namespace'],
  identifier: string,
  options: CatalogRequestOptions = {},
): Promise<ModelVendorRuleRecord> {
  const suffix = buildQuery({ namespace, identifier })
  return request<ModelVendorRuleRecord>(`/model-vendor-rules${suffix}`, { ...options })
}

export function saveModelVendorRule(
  input: SaveModelVendorRuleInput,
  options: CatalogRequestOptions = {},
): Promise<ModelVendorRuleRecord> {
  return request<ModelVendorRuleRecord>('/model-vendor-rules', { method: 'PUT', body: input, ...options })
}

export interface TokenHistory {
  site_id: string
  account_id: string
  mapped: boolean
  page: number
  limit: number
  total: number
  items: {
    exported_at: string
    enabled_at_export: boolean
    recorded_group_name: string | null
    linked_groups: string[]
    main_model: string | null
    selected_models: string[]
  }[]
}

export function fetchTokenHistory(site: string, account: string, page: number, limit: number, options: CatalogRequestOptions = {}) {
  const path = `/sites/${encodeURIComponent(site)}/accounts/${encodeURIComponent(account)}/token-history`
  return request<TokenHistory>(path + buildQuery({ page, limit }), options)
}

export function fetchSiteAccounts(siteId: string, options: CatalogRequestOptions = {}): Promise<SiteAccounts> {
  return request<SiteAccounts>(`/sites/${encodeURIComponent(siteId)}/accounts`, { ...options })
}

export function createSiteAccount(
  siteId: string,
  input: { display_name: string; expected_version: number },
  options: CatalogRequestOptions = {},
): Promise<{ site_id: string; id: string; version: number; display_name: string }> {
  return request(`/sites/${encodeURIComponent(siteId)}/accounts`, { method: 'POST', body: input, ...options })
}

export function confirmLegacyAccountOwnership(
  siteId: string,
  accountId: string,
  expectedAccountVersion: number,
  options: CatalogRequestOptions = {},
): Promise<{ site_id: string; id: string; version: number; connection_moved: boolean }> {
  return request(`/sites/${encodeURIComponent(siteId)}/accounts/${encodeURIComponent(accountId)}/resolve-legacy`, {
    method: 'POST', body: { expected_account_version: expectedAccountVersion }, ...options,
  })
}

export function renameSiteAccount(
  siteId: string,
  accountId: string,
  input: { display_name: string; expected_version: number },
  options: CatalogRequestOptions = {},
): Promise<{ site_id: string; id: string; version: number; display_name: string }> {
  return request(`/sites/${encodeURIComponent(siteId)}/accounts/${encodeURIComponent(accountId)}`, {
    method: 'PUT', body: input, ...options,
  })
}

export function createAccountGroup(
  siteId: string,
  accountId: string,
  input: { expected_parent_version: number; stable_key: string; display_name: string },
  options: CatalogRequestOptions = {},
): Promise<{ site_id: string; account_id: string; group_id: string; upstream_key: string; listed: boolean }> {
  return request(`/sites/${encodeURIComponent(siteId)}/accounts/${encodeURIComponent(accountId)}/groups/manual`, {
    method: 'POST', body: input, ...options,
  })
}

export function fetchSites(
  query: SiteQuery,
  options: CatalogRequestOptions = {},
): Promise<PageResult<SiteSummary>> {
  const suffix = buildQuery({
    q: query.q,
    page: query.page ?? 1,
    limit: query.limit ?? DEFAULT_LIMIT,
    collection_state: query.collection_state,
    discovery_source: query.discovery_source,
  })
  return request<PageResult<SiteSummary>>(`/sites${suffix}`, { ...options })
}

export function fetchSite(
  id: string,
  options: CatalogRequestOptions = {},
): Promise<SiteDetail> {
  return request<SiteDetail>(`/sites/${encodeURIComponent(id)}`, { ...options })
}

export function fetchTags(
  options: CatalogRequestOptions = {},
): Promise<{ items: TagItem[] }> {
  return request<{ items: TagItem[] }>('/tags', { ...options })
}

export function createSite(
  input: CreateSiteInput,
  options: CatalogRequestOptions = {},
): Promise<SiteSummary> {
  return request<SiteSummary>('/sites', { method: 'POST', body: input, ...options })
}

export function collectSite(
  id: string,
  options: CatalogRequestOptions = {},
): Promise<SiteSummary> {
  return request<SiteSummary>(`/sites/${encodeURIComponent(id)}/collect`, {
    method: 'POST',
    ...options,
  })
}

export function createTag(
  input: CreateTagInput,
  options: CatalogRequestOptions = {},
): Promise<TagItem> {
  return request<TagItem>('/tags', { method: 'POST', body: input, ...options })
}

export function saveClassification(
  groupId: string,
  input: ClassificationInput,
  options: CatalogRequestOptions = {},
): Promise<GroupInfo> {
  // 缺少可用版本时不发写请求：没有版本就无法判断是否覆盖了别人的修改。
  if (!isUsableVersion(input.expected_version)) {
    return Promise.reject(
      new CatalogApiError('invalid', undefined, '缺少可用的分组版本，已阻止保存；请重新读取后再试。'),
    )
  }
  return request<GroupInfo>(`/groups/${encodeURIComponent(groupId)}/classification`, {
    method: 'PUT',
    body: input,
    ...options,
  })
}

/** 目录资料编辑的实体作用域：回执必须与请求的类型和 ID 是同一个对象。 */
export type MetadataKind = 'site' | 'group' | 'line'

/** 只有站点有图标模式：automatic 走来源图标或站名首字，custom 是管理员指定图片。 */
export type IconMode = 'automatic' | 'custom'

/** GET/PUT 成功都是同一个 DTO；分组和线路不含 icon_mode。 */
export interface CatalogMetadata {
  id: string
  kind: MetadataKind
  version: number
  display_name: string
  icon_mode?: IconMode
}

export type MetadataIconInput =
  | { mode: 'automatic' }
  | { mode: 'custom'; media_type: IconMediaType; content_base64: string }

/** PUT 严格字段：只有 expected_version、display_name 和站点可选的 icon。 */
export interface SaveMetadataInput {
  expected_version: number
  display_name: string
  icon?: MetadataIconInput
}

export interface MetadataBody {
  expected_version: number
  display_name: string
  icon?: MetadataIconInput
}

const METADATA_SEGMENT: Record<MetadataKind, string> = {
  site: 'sites',
  group: 'groups',
  line: 'lines',
}

function metadataPath(kind: MetadataKind, id: string): string {
  return `/${METADATA_SEGMENT[kind]}/${encodeURIComponent(id)}/metadata`
}

function acceptMetadata(raw: unknown, expected: MetadataExpectation): CatalogMetadata {
  const parsed = parseMetadataReceipt(raw, expected)
  if (!parsed.ok) throw new CatalogApiError('invalid_response', 200, parsed.message)
  return parsed.value
}

/**
 * 组装 PUT 请求体：版本必须是正整数，名称按契约归一化，图标只允许站点。
 * 任一项不合格都不发请求——宁可不写，也不把含糊的值交给服务端。
 */
export function buildMetadataBody(kind: MetadataKind, input: SaveMetadataInput): MetadataBody {
  if (!isUsableVersion(input.expected_version)) {
    throw new CatalogApiError('invalid', undefined, '缺少可用的资料版本，已阻止保存；请重新读取后再试。')
  }
  const name = normalizeDisplayName(input.display_name)
  if (!name.ok) throw new CatalogApiError('invalid', undefined, displayNameMessage(name.reason))
  const icon = buildIconPayload(kind, input.icon)
  if (!icon.ok) throw new CatalogApiError('invalid', undefined, icon.message)

  const body: MetadataBody = {
    expected_version: input.expected_version,
    display_name: name.value,
  }
  if (icon.payload) body.icon = icon.payload
  if (metadataBodyBytes(body) > METADATA_REQUEST_MAX_BYTES) {
    throw new CatalogApiError(
      'too_large',
      413,
      `保存内容超过 ${METADATA_REQUEST_MAX_BYTES} 字节上限，已阻止发送。`,
    )
  }
  return body
}

export function fetchMetadata(
  kind: MetadataKind,
  id: string,
  options: CatalogRequestOptions = {},
): Promise<CatalogMetadata> {
  return request<unknown>(metadataPath(kind, id), { ...options }).then((raw) =>
    acceptMetadata(raw, { kind, id }),
  )
}

/**
 * 保存展示资料。只接受本次请求对象的回执：ID、类型、版本、名称与图标模式
 * 有任何一项对不上，都按 invalid_response 返回，调用方必须重读后才能再提交。
 */
export function saveMetadata(
  kind: MetadataKind,
  id: string,
  input: SaveMetadataInput,
  options: CatalogRequestOptions = {},
): Promise<CatalogMetadata> {
  let body: MetadataBody
  try {
    body = buildMetadataBody(kind, input)
  } catch (error) {
    return Promise.reject(error)
  }
  return request<unknown>(metadataPath(kind, id), {
    method: 'PUT',
    body,
    // 后端同步 PUT 合同只返回 200；202 等其它 2xx 都不算保存成功。
    successStatus: 200,
    ...options,
  }).then((raw) =>
    acceptMetadata(raw, {
      kind,
      id,
      submitted: {
        display_name: body.display_name,
        icon_mode: body.icon === undefined ? null : body.icon.mode,
        expected_version: body.expected_version,
      },
    }),
  )
}

/** 资料编辑客户端；组合式函数注入同形状的桩进行测试。 */
export interface MetadataApi {
  fetchMetadata: typeof fetchMetadata
  saveMetadata: typeof saveMetadata
}

export const metadataApi: MetadataApi = { fetchMetadata, saveMetadata }

/** 供组合式函数注入的目录接口集合；测试用同样形状的桩替换。 */
export interface CatalogApi {
  fetchLines: typeof fetchLines
  fetchSites: typeof fetchSites
  fetchSite: typeof fetchSite
  fetchTags: typeof fetchTags
  createSite: typeof createSite
  collectSite: typeof collectSite
  createTag: typeof createTag
  saveClassification: typeof saveClassification
}

export const catalogApi: CatalogApi = {
  fetchLines,
  fetchSites,
  fetchSite,
  fetchTags,
  createSite,
  collectSite,
  createTag,
  saveClassification,
}
