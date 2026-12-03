// 来源与发现客户端：来源能力、回执、固定路径刷新、站点来源分页与图标地址。
// 契约见 3eb060d 的 docs/public-site-discovery.md 与 apps/api-server/src/lib.rs。
//
// 约定：
// - 刷新请求只含 operation_id：不接受任意远程地址、路径、权限声明或请求头，
//   也不代答验证码、不携带真实凭据；是否可刷新只看服务端声明的 refresh_available。
// - 同一操作号永不重发：结果未知（网络、超时、5xx）时只查询专用操作，不再 POST。
// - 失败回执只保留固定枚举，没有错误正文；HTTP 200 的回执也不等于导入成功，以 status 为准。
// - 图标由服务端同源提供；404 时回退站名首字，由界面负责。

import {
  CATALOG_BASE,
  CatalogApiError,
  catalogRequest,
  type CatalogRequestOptions,
} from './catalog'

export const DISCOVERY_BASE = '/api/v1/discovery'

export type SourceKind = 'price_ai' | 'veridrop' | 'original_new_api' | 'administrator'

/** 公开来源能力：network_collectable 为 false 表示本系统不会对该来源发起网络采集。 */
export interface ProviderCapability {
  kind: SourceKind
  official_origin: string
  evidence_url: string
  capability: string
  network_collectable: boolean
}

export interface DiscoverySource {
  id: string
  kind: SourceKind
  enabled: boolean
  permission_configured: boolean
  acquisition: 'administrator_import' | 'server_fetch'
  /** 服务端声明可固定路径刷新；缺省或 false 时界面不提供可执行的刷新。 */
  refresh_available: boolean
  icon_available: boolean
}

export interface DiscoveryCapabilities {
  providers: ProviderCapability[]
  sources: DiscoverySource[]
}

export type ReceiptStatus =
  | 'success'
  | 'forbidden'
  | 'rate_limited'
  | 'missing_permission'
  | 'disabled'
  | 'invalid_data'
  | 'failed'

export interface SourceReceipt {
  source_id: string
  operation_id: string
  status: ReceiptStatus
  captured_at: string
  source_kind: SourceKind
  permission: string
  permission_reference: string
  acquisition: string
  snapshots: unknown[]
}

export interface SourceReceipts {
  latest: SourceReceipt | null
  last_success: SourceReceipt | null
}

export type FetchState =
  | 'reserved'
  | 'unknown'
  | 'succeeded'
  | 'failed'
  | 'disabled'
  | 'missing_permission'
  | 'rate_limited'
  | 'blocked_unknown'

export interface FetchOperation {
  source_id: string
  operation_id: string
  state: FetchState
  failure_code: string | null
  receipt: SourceReceipt | null
  version: number
  started_at: string
  finished_at: string | null
}

/** 站点来源字段：缺项为 not_published 且 value 为 null，不当作 0。 */
export interface SourceField {
  state: string
  value: unknown
  source_url: string | null
  captured_at: string | null
}

export interface SourceSnapshot {
  claimed_entry_url: string | null
  fields: Record<string, SourceField>
  projection: string
}

export interface SourceHistoryItem {
  source_id: string
  stable_id: string
  snapshot_id: string
  url: string
  captured_at: string
  review_required: boolean
  raw_snapshot: SourceSnapshot
}

/** 来源历史按固定水位的游标分页；cursor 为 null 表示没有下一页。 */
export interface SourceHistoryPage {
  items: SourceHistoryItem[]
  total: number
  limit: number
  cursor: string | null
  watermark: number
}

export interface SourceHistoryQuery {
  source_id?: string
  cursor?: string
  limit?: number
}

export const SOURCE_HISTORY_MAX_LIMIT = 10

/** 操作号：小写字母开头，仅小写字母、数字、下划线，最多 64 字符。 */
const OPERATION_ID = /^[a-z][a-z0-9_]{0,63}$/

export function isUsableOperationId(value: unknown): value is string {
  return typeof value === 'string' && OPERATION_ID.test(value)
}

function discovery(options: CatalogRequestOptions): CatalogRequestOptions & { base: string } {
  return { ...options, base: DISCOVERY_BASE }
}

export function fetchDiscoverySources(
  options: CatalogRequestOptions = {},
): Promise<DiscoveryCapabilities> {
  return catalogRequest<DiscoveryCapabilities>('/sources', discovery(options))
}

export function fetchReceipts(
  sourceId: string,
  options: CatalogRequestOptions = {},
): Promise<SourceReceipts> {
  return catalogRequest<SourceReceipts>(
    `/sources/${encodeURIComponent(sourceId)}/receipts`,
    discovery(options),
  )
}

/**
 * 固定路径刷新：只发 operation_id。操作号无效时不发请求；
 * 失败原样抛出，不重试、不换号。
 */
export function refreshSource(
  sourceId: string,
  operationId: string,
  options: CatalogRequestOptions = {},
): Promise<FetchOperation> {
  if (!isUsableOperationId(operationId)) {
    return Promise.reject(
      new CatalogApiError(
        'invalid',
        undefined,
        '刷新操作号无效：需以小写字母开头，仅含小写字母、数字、下划线，最多 64 字符。',
      ),
    )
  }
  return catalogRequest<FetchOperation>(`/sources/${encodeURIComponent(sourceId)}/refresh`, {
    ...discovery(options),
    method: 'POST',
    body: { operation_id: operationId },
  })
}

/** 结果未知时只查这个专用操作；它是 GET，不会触发新的刷新。 */
export function fetchFetchOperation(
  sourceId: string,
  operationId: string,
  options: CatalogRequestOptions = {},
): Promise<FetchOperation> {
  return catalogRequest<FetchOperation>(
    `/sources/${encodeURIComponent(sourceId)}/operations/${encodeURIComponent(operationId)}`,
    discovery(options),
  )
}

export function fetchSiteSources(
  siteId: string,
  query: SourceHistoryQuery = {},
  options: CatalogRequestOptions = {},
): Promise<SourceHistoryPage> {
  const search = new URLSearchParams()
  if (query.source_id) search.set('source_id', query.source_id)
  if (query.cursor) search.set('cursor', query.cursor)
  const limit = Math.min(Math.max(1, Math.trunc(query.limit ?? SOURCE_HISTORY_MAX_LIMIT)), SOURCE_HISTORY_MAX_LIMIT)
  search.set('limit', String(limit))
  return catalogRequest<SourceHistoryPage>(
    `/sites/${encodeURIComponent(siteId)}/sources?${search.toString()}`,
    { ...options },
  )
}

/** 服务端同源图标（image/png）；404 时响应带 fallback_initial，界面回退站名首字。 */
export function siteIconUrl(siteId: string): string {
  return `${CATALOG_BASE}/sites/${encodeURIComponent(siteId)}/icon`
}
