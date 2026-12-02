// 渠道目录客户端：同源 /api/v1/catalog，契约见
// .tmp/m1-kickoff-2026-12-02/catalog-contract.md。
//
// 约定：
// - 所有请求都要求管理员访问令牌，以 Bearer 头发送；令牌只存在于调用方内存，
//   客户端不写入存储、不回显、不放进错误信息或日志。
// - 不提供任何 mock 回退：请求失败就按错误返回，由界面显示真实状态。
// - 请求与响应使用 snake_case；金额与倍率是服务端给出的十进制字符串，这里只透传，
//   不做浮点折算，避免把未知值补成 0。
// - 错误体为 {"error":{"code","message"}}；只取 code/message，不展示驱动详情。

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
  sort?: 'multiplier'
  page?: number
  limit?: number
}

export interface SiteQuery {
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
  | 'not_found'
  | 'conflict'
  | 'invalid'
  | 'failed'
  | 'network'
  | 'timeout'
  | 'invalid_response'
  | 'cancelled'

export class CatalogApiError extends Error {
  readonly kind: CatalogErrorKind
  readonly status?: number

  constructor(kind: CatalogErrorKind, status?: number, message?: string) {
    super(message ?? kind)
    this.name = 'CatalogApiError'
    this.kind = kind
    this.status = status
  }
}

interface RequestOptions {
  method?: 'GET' | 'POST' | 'PUT'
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

function kindForStatus(status: number): CatalogErrorKind {
  if (status === 401) return 'unauthorized'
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
  const { token, signal, timeoutMs = DEFAULT_CATALOG_TIMEOUT_MS } = options
  const fetchImpl: typeof fetch =
    options.fetchImpl ?? ((input, init) => globalThis.fetch(input, init))

  if (!token.trim()) throw new CatalogApiError('unauthorized')
  if (signal?.aborted) throw new CatalogApiError('cancelled')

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
    const response = await fetchImpl(`${CATALOG_BASE}${path}`, {
      method: options.method ?? 'GET',
      headers,
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
      cache: 'no-store',
      credentials: 'same-origin',
      signal: controller.signal,
    })

    if (!response.ok) {
      const message = await readError(response)
      throw new CatalogApiError(kindForStatus(response.status), response.status, message)
    }

    if (response.status === 204) return undefined as T

    const text = await response.text()
    try {
      return JSON.parse(text) as T
    } catch {
      throw new CatalogApiError('invalid_response', response.status)
    }
  } catch (error) {
    if (error instanceof CatalogApiError) throw error
    if (timedOut) throw new CatalogApiError('timeout')
    if (signal?.aborted) throw new CatalogApiError('cancelled')
    throw new CatalogApiError('network')
  } finally {
    clearTimeout(timer)
    signal?.removeEventListener('abort', forwardAbort)
  }
}

export interface CatalogRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export function fetchLines(
  query: LineQuery,
  token: string,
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
  return request<PageResult<LineItem>>(`/lines${suffix}`, { token, ...options })
}

export function fetchSites(
  query: SiteQuery,
  token: string,
  options: CatalogRequestOptions = {},
): Promise<PageResult<SiteSummary>> {
  const suffix = buildQuery({
    q: query.q,
    page: query.page ?? 1,
    limit: query.limit ?? DEFAULT_LIMIT,
    collection_state: query.collection_state,
  })
  return request<PageResult<SiteSummary>>(`/sites${suffix}`, { token, ...options })
}

export function fetchSite(
  id: string,
  token: string,
  options: CatalogRequestOptions = {},
): Promise<SiteDetail> {
  return request<SiteDetail>(`/sites/${encodeURIComponent(id)}`, { token, ...options })
}

export function fetchTags(
  token: string,
  options: CatalogRequestOptions = {},
): Promise<{ items: TagItem[] }> {
  return request<{ items: TagItem[] }>('/tags', { token, ...options })
}

export function createSite(
  input: CreateSiteInput,
  token: string,
  options: CatalogRequestOptions = {},
): Promise<SiteSummary> {
  return request<SiteSummary>('/sites', { method: 'POST', body: input, token, ...options })
}

export function collectSite(
  id: string,
  token: string,
  options: CatalogRequestOptions = {},
): Promise<SiteSummary> {
  return request<SiteSummary>(`/sites/${encodeURIComponent(id)}/collect`, {
    method: 'POST',
    token,
    ...options,
  })
}

export function createTag(
  input: CreateTagInput,
  token: string,
  options: CatalogRequestOptions = {},
): Promise<TagItem> {
  return request<TagItem>('/tags', { method: 'POST', body: input, token, ...options })
}

export function saveClassification(
  groupId: string,
  input: ClassificationInput,
  token: string,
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
    token,
    ...options,
  })
}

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
