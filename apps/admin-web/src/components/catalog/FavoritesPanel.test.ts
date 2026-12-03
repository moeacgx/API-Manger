import { flushPromises, mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import { CatalogApiError } from '@/api/catalog'
import type { FavoritePage } from '@/api/favorites'
import { useFavorites, type FavoritesApi } from '@/composables/useFavorites'
import FavoritesPanel from './FavoritesPanel.vue'

function page(ids: string[], next: string | null): FavoritePage {
  return {
    items: ids.map((id) => ({
      site_id: id,
      name: `站点 ${id}`,
      entry_url: `https://${id}.example`,
      collected: id !== 's2',
      created_at: '2026-12-01T08:00:00Z',
    })),
    next_after: next,
    limit: 50,
  }
}

async function setup(first: FavoritePage) {
  const api = {
    fetchFavorites: vi.fn().mockResolvedValue(first),
    addFavorite: vi.fn().mockResolvedValue(undefined),
    removeFavorite: vi.fn().mockResolvedValue(undefined),
  }
  const favorites = useFavorites({ api: api as unknown as FavoritesApi, autoLoad: false })
  await favorites.loadFirst()
  const wrapper = mount(FavoritesPanel, { props: { favorites } })
  await flushPromises()
  return { api, favorites, wrapper }
}

describe('个人收藏面板', () => {
  it('列出收藏站点，收录状态用文字区分；收藏只属于当前会话用户', async () => {
    const { wrapper } = await setup(page(['s1', 's2'], null))
    const text = wrapper.text()
    expect(text).toContain('站点 s1')
    expect(text).toContain('已收录')
    expect(text).toContain('未收录')
    expect(text).toContain('只属于当前登录的账号')
    expect(text).toContain('不改变站点的收录')
  })

  it('取消收藏走 DELETE 对应的客户端，只传站点 ID', async () => {
    const { api, wrapper } = await setup(page(['s1'], null))
    await wrapper.get(`button[aria-label='取消收藏站点 站点 s1']`).trigger('click')
    await flushPromises()
    expect(api.removeFavorite).toHaveBeenCalledTimes(1)
    expect(api.removeFavorite.mock.calls[0]![0]).toBe('s1')
  })

  it('打开分组：发出站点 ID，不改变任何状态', async () => {
    const { wrapper } = await setup(page(['s1'], null))
    await wrapper.get(`button[data-action='open-site']`).trigger('click')
    expect(wrapper.emitted('open')![0]).toEqual(['s1'])
  })

  it('按游标分页：有下一页才出现加载更多，点击带上游标', async () => {
    const { api, wrapper } = await setup(page(['s1'], 's1'))
    api.fetchFavorites.mockResolvedValueOnce(page(['s3'], null))
    await wrapper.get(`button[data-action='more-favorites']`).trigger('click')
    await flushPromises()
    expect(api.fetchFavorites.mock.calls[1]![0]).toBe('s1')
    expect(wrapper.text()).toContain('站点 s3')
    expect(wrapper.find(`button[data-action='more-favorites']`).exists()).toBe(false)
  })

  it('空态说明如何收藏', async () => {
    const { wrapper } = await setup(page([], null))
    expect(wrapper.text()).toContain('还没有收藏')
  })

  it('读取失败：显示原因并可重试，不显示空态', async () => {
    const { api, favorites, wrapper } = await setup(page([], null))
    api.fetchFavorites.mockRejectedValueOnce(new CatalogApiError('network'))
    await favorites.loadFirst()
    await flushPromises()
    expect(wrapper.text()).toContain('无法连接后端')
    expect(wrapper.text()).not.toContain('还没有收藏')
    api.fetchFavorites.mockResolvedValueOnce(page(['s1'], null))
    await wrapper.get(`button[data-action='retry-favorites']`).trigger('click')
    await flushPromises()
    expect(wrapper.text()).toContain('站点 s1')
  })
})
