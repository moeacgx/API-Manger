import { flushPromises } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import { CatalogApiError } from '@/api/catalog'
import type { FavoriteItem, FavoritePage } from '@/api/favorites'
import { useFavorites, type FavoritesApi } from './useFavorites'

function item(siteId: string): FavoriteItem {
  return {
    site_id: siteId,
    name: `站点 ${siteId}`,
    entry_url: `https://${siteId}.example`,
    collected: true,
    created_at: '2026-12-01T08:00:00Z',
  }
}

function page(ids: string[], next: string | null): FavoritePage {
  return { items: ids.map(item), next_after: next, limit: 50 }
}

function setup() {
  const fetchFavorites = vi.fn<(after?: string) => Promise<FavoritePage>>()
  const addFavorite = vi.fn<(id: string) => Promise<void>>()
  const removeFavorite = vi.fn<(id: string) => Promise<void>>()
  const api = { fetchFavorites, addFavorite, removeFavorite } as unknown as FavoritesApi
  const favorites = useFavorites({ api, autoLoad: false })
  return { fetchFavorites, addFavorite, removeFavorite, favorites }
}

describe('个人收藏状态', () => {
  it('列表按游标翻页；没翻完时没见过的站点是未知，翻完才算未收藏', async () => {
    const { fetchFavorites, favorites } = setup()
    fetchFavorites.mockResolvedValueOnce(page(['s1', 's2'], 's2'))
    await favorites.loadFirst()
    expect(favorites.status('s1')).toBe('favorited')
    expect(favorites.status('s9')).toBe('unknown')

    fetchFavorites.mockResolvedValueOnce(page(['s3'], null))
    await favorites.loadMore()
    expect(fetchFavorites.mock.calls[1]![0]).toBe('s2')
    expect(favorites.list.value.items.map((entry) => entry.site_id)).toEqual(['s1', 's2', 's3'])
    expect(favorites.status('s9')).toBe('not_favorited')
  })

  it('收藏与取消：成功后状态以操作结果为准，且每次只发一个请求', async () => {
    const { addFavorite, removeFavorite, favorites } = setup()
    addFavorite.mockResolvedValue(undefined)
    removeFavorite.mockResolvedValue(undefined)
    expect((await favorites.add('s9')).ok).toBe(true)
    expect(favorites.status('s9')).toBe('favorited')
    expect((await favorites.remove('s9')).ok).toBe(true)
    expect(favorites.status('s9')).toBe('not_favorited')
    expect(addFavorite).toHaveBeenCalledTimes(1)
    expect(removeFavorite).toHaveBeenCalledTimes(1)
  })

  it('同一站点的操作在途时不发第二个请求', async () => {
    const { addFavorite, favorites } = setup()
    let release: () => void = () => {}
    addFavorite.mockReturnValue(new Promise<void>((resolve) => (release = resolve)))
    const first = favorites.add('s1')
    const second = await favorites.add('s1')
    expect(second.ok).toBe(false)
    expect(favorites.pending.value.has('s1')).toBe(true)
    release()
    await first
    expect(addFavorite).toHaveBeenCalledTimes(1)
    expect(favorites.pending.value.has('s1')).toBe(false)
  })

  it('失败不改变状态，并保留原因供原地提示', async () => {
    const { addFavorite, favorites } = setup()
    addFavorite.mockRejectedValue(new CatalogApiError('forbidden', 403))
    const result = await favorites.add('s1')
    expect(result.ok).toBe(false)
    expect(favorites.status('s1')).toBe('unknown')
    expect(favorites.actionError.value?.siteId).toBe('s1')
  })

  it('重新读取列表后以服务端为准，清掉本地操作结果', async () => {
    const { fetchFavorites, addFavorite, favorites } = setup()
    addFavorite.mockResolvedValue(undefined)
    await favorites.add('s9')
    fetchFavorites.mockResolvedValueOnce(page(['s1'], null))
    await favorites.loadFirst()
    expect(favorites.status('s9')).toBe('not_favorited')
    expect(favorites.status('s1')).toBe('favorited')
  })

  it('读取失败：保留原因并可重试', async () => {
    const { fetchFavorites, favorites } = setup()
    fetchFavorites.mockRejectedValueOnce(new CatalogApiError('network'))
    await favorites.loadFirst()
    expect(favorites.list.value.phase).toBe('error')
    fetchFavorites.mockResolvedValueOnce(page(['s1'], null))
    await favorites.loadFirst()
    expect(favorites.list.value.phase).toBe('ready')
  })

  it('会话结束后晚到的响应被丢弃', async () => {
    const { fetchFavorites, favorites } = setup()
    let release: (value: FavoritePage) => void = () => {}
    fetchFavorites.mockReturnValue(new Promise<FavoritePage>((resolve) => (release = resolve)))
    const loading = favorites.loadFirst()
    favorites.stop()
    release(page(['s1'], null))
    await loading
    await flushPromises()
    expect(favorites.list.value.items).toHaveLength(0)
    expect((await favorites.add('s1')).ok).toBe(false)
  })
})
