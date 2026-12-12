import {
  CATALOG_BASE,
  CatalogApiError,
  DEFAULT_CATALOG_TIMEOUT_MS,
  fetchMetadata,
  type CatalogErrorKind,
  type CatalogRequestOptions,
} from '@/api/catalog'
import {
  buildManualCreateBody,
  parseManualCreateReceipt,
  type ManualCreated,
  type ManualKind,
} from '@/lib/catalog-manual-create'
import { readErrorCode, readErrorMessage, sendProtected, TransportError } from './http'

// 管理员手动新增分组 / 模型线路的同源客户端。
// 合同：docs/catalog-manual-create.md（交付提交 00c38424）。
// - 只走 POST /sites/{id}/groups/manual 与 POST /groups/{id}/lines/manual。
// - 请求体严格三项：expected_parent_version、stable_key、display_name。
// - 只有 HTTP 201 且回执白名单全部对上才返回对象；其余一律抛 CatalogApiError，
//   由调用方按“确定拒绝”或“结果未知”分别处理，这里从不自动重发。

export interface ManualCreateInput {
  expected_parent_version: number
  stable_key: string
  display_name: string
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

/** 父级 ID 只编码一次；分组挂在站点下，线路挂在分组下。 */
export function manualCreatePath(kind: ManualKind, parentId: string): string {
  const id = encodeURIComponent(parentId)
  return kind === 'group'
    ? `${CATALOG_BASE}/sites/${id}/groups/manual`
    : `${CATALOG_BASE}/groups/${id}/lines/manual`
}

export async function createManual(
  kind: ManualKind,
  parentId: string,
  input: ManualCreateInput,
  options: CatalogRequestOptions = {},
): Promise<ManualCreated> {
  if (typeof parentId !== 'string' || parentId === '') {
    throw new CatalogApiError('invalid', undefined, '缺少所选父级，已阻止提交。')
  }
  const built = buildManualCreateBody(input)
  if (!built.ok) throw new CatalogApiError('invalid', undefined, built.message)

  let response
  try {
    response = await sendProtected(manualCreatePath(kind, parentId), {
      method: 'POST',
      body: built.body,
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
  // 只有 201 才可能是“已创建”；200、202、204 等成功码不是合同里的回执。
  if (response.status !== 201) {
    throw new CatalogApiError('invalid_response', response.status, '新增回执的状态码不是 201。')
  }
  let raw: unknown
  try {
    raw = JSON.parse(response.text)
  } catch {
    throw new CatalogApiError('invalid_response', response.status)
  }
  const parsed = parseManualCreateReceipt(raw, { kind, parentId, submitted: built.body })
  if (!parsed.ok) throw new CatalogApiError('invalid_response', response.status, parsed.message)
  return parsed.value
}

/** 供组合式函数注入；测试用同形状的桩替换。fetchParent 是显式的 metadata GET。 */
export interface ManualCreateApi {
  fetchParent: typeof fetchMetadata
  createManual: typeof createManual
}

export const manualCreateApi: ManualCreateApi = { fetchParent: fetchMetadata, createManual }
