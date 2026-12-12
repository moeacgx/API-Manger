// 个人收藏客户端：同源 /api/v1/catalog，契约见 3eb060d 的 taxonomy_http.rs 与 favorites.rs。
//
// 约定：
// - 所有者只来自服务端会话：请求没有 actor、owner、user 之类的字段，也不带请求体。
// - PUT/DELETE 幂等，成功都是 204；重复收藏不是错误。
// - 站点 DTO 本身没有“是否已收藏”标志，已收藏状态只能以收藏列表为准，
//   由调用方自己维护，不能从站点详情推断。
// - 收藏不改变站点收录、授权、分类、上架、试测或下游同步。

import { catalogRequest, type CatalogRequestOptions } from './catalog'

export interface FavoriteItem {
  site_id: string
  name: string
  entry_url: string
  collected: boolean
  created_at: string
}

/** 按稳定站点 ID 排序的游标分页；next_after 为 null 表示没有下一页。 */
export interface FavoritePage {
  items: FavoriteItem[]
  next_after: string | null
  limit: number
}

export function fetchFavorites(
  after?: string,
  options: CatalogRequestOptions = {},
): Promise<FavoritePage> {
  const suffix = after ? `?after=${encodeURIComponent(after)}` : ''
  return catalogRequest<FavoritePage>(`/favorites${suffix}`, { ...options })
}

export function addFavorite(siteId: string, options: CatalogRequestOptions = {}): Promise<void> {
  return catalogRequest<void>(`/sites/${encodeURIComponent(siteId)}/favorite`, {
    method: 'PUT',
    emptyOk: true,
    ...options,
  })
}

export function removeFavorite(siteId: string, options: CatalogRequestOptions = {}): Promise<void> {
  return catalogRequest<void>(`/sites/${encodeURIComponent(siteId)}/favorite`, {
    method: 'DELETE',
    emptyOk: true,
    ...options,
  })
}
