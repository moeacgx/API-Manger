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
import { decodeFetchOperation } from '@/lib/source-fetch-operation'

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

/** 成功快照的不可变标识；只有成功回执才带快照。 */
export interface SnapshotReceipt {
  site_id: string
  snapshot_id: string
  review_required: boolean
}

export interface SourceReceipt {
  source_id: string
  operation_id: string
  status: ReceiptStatus
  captured_at: string
  source_kind: SourceKind
  permission: string
  permission_reference: string
  acquisition: string
  snapshots: SnapshotReceipt[]
}

export interface SourceReceipts {
  latest: SourceReceipt | null
  last_success: SourceReceipt | null
}

export interface ImportDeclaredModel {
  name: string
  price?: string | null
  model_ratio?: string | null
  completion_ratio?: string | null
  billing_unit?: string | null
  currency?: string | null
  groups?: string[] | null
}

export interface ImportGroup {
  key: string
  name?: string | null
  description?: string | null
  desc?: string | null
  multiplier?: string | null
}

export interface ImportRecharge {
  paid?: string | null
  paid_currency?: string | null
  credited?: string | null
  credited_currency?: string | null
}

/** facts 在服务端是带默认值的具体结构，不能传 null；缺省时整个字段省略。 */
export interface ImportFacts {
  category?: string | null
  declared_models?: ImportDeclaredModel[] | null
  groups?: ImportGroup[] | null
  recharge?: ImportRecharge | null
}

/**
 * NewAPI 定价来源：服务端解析时会丢弃扩展字段。
 * 金额与倍率是 JSON 数字（不是十进制字符串），缺值保持 null/省略。
 */
export interface NewApiModelInput {
  model_name: string
  quota_type?: number | null
  model_price?: number | null
  model_ratio?: number | null
  completion_ratio?: number | null
  model_price_unit?: string | null
  enable_groups?: string[] | null
}

export interface NewApiPricingInput {
  success: boolean
  data?: NewApiModelInput[] | null
  group_ratio?: Record<string, number> | null
  group_names?: Record<string, string> | null
  usable_group?: Record<string, string> | null
}

export type ImportRecord =
  | {
      kind: 'price_ai'
      name: string
      website_url?: string
      api_url?: string
      pricing_url?: string
      ambiguous?: boolean
      facts?: ImportFacts
    }
  | {
      kind: 'veridrop'
      label: string
      homepage?: string
      endpoint?: string
      ambiguous?: boolean
      detected_models?: string[]
      facts?: ImportFacts
    }
  | {
      kind: 'original_new_api'
      name: string
      website_url?: string
      api_url?: string
      pricing_url?: string
      ambiguous?: boolean
      pricing: NewApiPricingInput
    }
  | {
      kind: 'administrator'
      name: string
      website_url?: string
      api_url?: string
      pricing_url?: string
      ambiguous?: boolean
      facts?: ImportFacts
    }

export interface ImportItem {
  stable_id: string
  detail_url: string
  record: ImportRecord
}

/** 结构化授权导入；操作指纹只含 status 与 items，观察时间不参与。 */
export interface ImportRequest {
  operation_id: string
  captured_at: string
  status: ReceiptStatus
  items?: ImportItem[]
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
 * 结构化导入：请求体已由本地检查整理为契约形状。
 * 超时给服务端 20 秒处理留出余量；服务端返回 200 也只是回执，成功与否看 status。
 * 同一操作号与相同内容重放会返回原回执；内容不同返回 409，不会被覆盖。
 */
export function importSource(
  sourceId: string,
  request: ImportRequest,
  options: CatalogRequestOptions = {},
): Promise<SourceReceipt> {
  return catalogRequest<SourceReceipt>(`/sources/${encodeURIComponent(sourceId)}/imports`, {
    ...discovery(options),
    method: 'POST',
    body: request,
    timeoutMs: options.timeoutMs ?? 25_000,
  })
}

/** 刷新与回查共用同一解码：只接受本次来源与操作号绑定、字段有界的结果。 */
function decodeRefreshOperation(
  raw: unknown,
  sourceId: string,
  operationId: string,
): FetchOperation {
  const decoded = decodeFetchOperation(raw, { sourceId, operationId })
  if (!decoded.ok) {
    throw new CatalogApiError('invalid_response', undefined, decoded.reason)
  }
  return decoded.operation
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
  return catalogRequest<unknown>(`/sources/${encodeURIComponent(sourceId)}/refresh`, {
    ...discovery(options),
    method: 'POST',
    body: { operation_id: operationId },
    // 固定刷新只以 200 证明结果；201/202 等其它 2xx 一律结果未知，
    // 即使正文是合法操作也不能当成功。放在展开之后，调用方选项不能覆盖。
    successStatus: 200,
  }).then((raw) => decodeRefreshOperation(raw, sourceId, operationId))
}

/** 结果未知时只查这个专用操作；它是 GET，不会触发新的刷新。 */
export function fetchFetchOperation(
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
  return catalogRequest<unknown>(
    `/sources/${encodeURIComponent(sourceId)}/operations/${encodeURIComponent(operationId)}`,
    {
      ...discovery(options),
      // 回查与刷新同一合同：只有 200 是结果，其它 2xx 不能当成可展示的成功。
      successStatus: 200,
    },
  ).then((raw) => decodeRefreshOperation(raw, sourceId, operationId))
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
