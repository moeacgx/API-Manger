import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { CatalogApiError } from '@/api/catalog'
import {
  addFavorite,
  fetchFavorites,
  removeFavorite,
  type FavoriteItem,
  type FavoritePage,
} from '@/api/favorites'

// 个人收藏状态。所有者只来自服务端会话，这里不保存也不发送任何账号标识。
// 站点 DTO 没有收藏标志：已收藏只能以收藏列表为准。
// - 列表翻完之前，没见过的站点是 unknown，不能当作未收藏；
// - 收藏与取消都是幂等的，成功后以操作结果为准，重新读取列表后以服务端为准；
// - 收藏不改变站点的收录、授权、分类、上架、试测或下游同步。

export type FavoriteStatus = 'favorited' | 'not_favorited' | 'unknown'

export interface FavoritesApi {
  fetchFavorites: (after?: string, options?: { signal?: AbortSignal }) => Promise<FavoritePage>
  addFavorite: (siteId: string) => Promise<void>
  removeFavorite: (siteId: string) => Promise<void>
}

export interface FavoriteListState {
  phase: 'idle' | 'loading' | 'ready' | 'error'
  items: FavoriteItem[]
  /** 下一页游标；null 表示已经是最后一页（仅在 ready 时有意义）。 */
  nextAfter: string | null
  error: unknown
}

export type FavoriteActionResult = { ok: true } | { ok: false; error: unknown }

export interface UseFavoritesOptions {
  api?: FavoritesApi
  autoLoad?: boolean
}

export function useFavorites(options: UseFavoritesOptions = {}) {
  const api: FavoritesApi = options.api ?? { fetchFavorites, addFavorite, removeFavorite }

  const list = shallowRef<FavoriteListState>({ phase: 'idle', items: [], nextAfter: null, error: null })
  const overrides = shallowRef<ReadonlyMap<string, boolean>>(new Map())
  const pending = shallowRef<ReadonlySet<string>>(new Set())
  const actionError = shallowRef<{ siteId: string; error: unknown } | null>(null)

  let stopped = false
  let controller: AbortController | null = null
  let sequence = 0

  async function load(append: boolean) {
    if (stopped) return
    if (append && (list.value.nextAfter === null || list.value.phase === 'loading')) return
    const after = append ? (list.value.nextAfter ?? undefined) : undefined
    controller?.abort()
    const current = new AbortController()
    controller = current
    const id = ++sequence
    list.value = append
      ? { ...list.value, phase: 'loading', error: null }
      : { phase: 'loading', items: [], nextAfter: null, error: null }
    try {
      const page = await api.fetchFavorites(after, { signal: current.signal })
      if (id !== sequence) return
      list.value = {
        phase: 'ready',
        items: append ? [...list.value.items, ...page.items] : page.items,
        nextAfter: page.next_after ?? null,
        error: null,
      }
      // 重新从头读取代表服务端的最新事实，本地操作结果不再需要。
      if (!append) overrides.value = new Map()
    } catch (error) {
      if (id !== sequence) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      list.value = { ...list.value, phase: 'error', error }
    }
  }

  function loadFirst() {
    return load(false)
  }

  function loadMore() {
    return load(true)
  }

  function status(siteId: string): FavoriteStatus {
    const override = overrides.value.get(siteId)
    if (override !== undefined) return override ? 'favorited' : 'not_favorited'
    if (list.value.items.some((entry) => entry.site_id === siteId)) return 'favorited'
    if (list.value.phase === 'ready' && list.value.nextAfter === null) return 'not_favorited'
    return 'unknown'
  }

  async function act(siteId: string, enabled: boolean): Promise<FavoriteActionResult> {
    if (stopped || pending.value.has(siteId)) {
      return { ok: false, error: new CatalogApiError('cancelled') }
    }
    pending.value = new Set(pending.value).add(siteId)
    actionError.value = null
    try {
      await (enabled ? api.addFavorite(siteId) : api.removeFavorite(siteId))
      if (stopped) return { ok: false, error: new CatalogApiError('cancelled') }
      overrides.value = new Map(overrides.value).set(siteId, enabled)
      return { ok: true }
    } catch (error) {
      if (!stopped) actionError.value = { siteId, error }
      return { ok: false, error }
    } finally {
      const next = new Set(pending.value)
      next.delete(siteId)
      pending.value = next
    }
  }

  function add(siteId: string) {
    return act(siteId, true)
  }

  function remove(siteId: string) {
    return act(siteId, false)
  }

  function dismissActionError() {
    actionError.value = null
  }

  function stop() {
    stopped = true
    controller?.abort()
    sequence++
  }

  if (getCurrentScope()) onScopeDispose(stop)

  if (options.autoLoad !== false) void loadFirst()

  return { list, pending, actionError, status, loadFirst, loadMore, add, remove, dismissActionError, stop }
}
