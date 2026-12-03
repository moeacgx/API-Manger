import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import ChannelCatalog from './ChannelCatalog.vue'

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

const site = {
  id: 's1',
  name: 'DragonAPI',
  entry_url: 'https://dragon.example',
  collection_state: 'collected',
  authorization_state: 'unconfigured',
  group_count: 0,
}

function stubBackend() {
  const urls: string[] = []
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input)
      urls.push(url)
      if (url.includes('/favorites')) {
        return json({
          items: [
            {
              site_id: 's1',
              name: 'DragonAPI',
              entry_url: 'https://dragon.example',
              collected: true,
              created_at: '2026-12-01T08:00:00Z',
            },
          ],
          next_after: null,
          limit: 50,
        })
      }
      if (url.includes('/discovery/sources')) return json({ providers: [], sources: [] })
      if (url.includes('/sites/s1/sources')) {
        return json({ items: [], total: 0, limit: 10, cursor: null, watermark: 0 })
      }
      if (url.includes('/sites/s1')) return json({ site, groups: [], sources: [] })
      if (url.includes('/sites')) return json({ items: [site], total: 1, page: 1, limit: 25 })
      if (url.includes('/tags')) return json({ items: [] })
      return json({ items: [], total: 0, page: 1, limit: 25 })
    }),
  )
  return urls
}

afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('目录页：我的收藏入口', () => {
  it('页头有“我的收藏”入口；打开时读取收藏列表，列出站点', async () => {
    const urls = stubBackend()
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await flushPromises()
    const entry = wrapper.findAll('button').find((button) => button.text() === '我的收藏')
    expect(entry).toBeTruthy()
    const before = urls.filter((url) => url.includes('/favorites')).length
    await entry!.trigger('click')
    await flushPromises()
    expect(urls.filter((url) => url.includes('/favorites')).length).toBeGreaterThan(before)
    expect(document.body.querySelector('#favorites-title')).not.toBeNull()
    expect(document.body.textContent).toContain('只属于当前登录的账号')
    wrapper.unmount()
  })

  it('点“打开分组”：读取该站点详情，请求里没有任何所有者或账号参数', async () => {
    const urls = stubBackend()
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await flushPromises()
    await wrapper.findAll('button').find((button) => button.text() === '我的收藏')!.trigger('click')
    await flushPromises()
    document.body.querySelector<HTMLButtonElement>('button[data-action="open-site"]')!.click()
    await flushPromises()
    expect(urls.some((url) => url.endsWith('/sites/s1'))).toBe(true)
    for (const url of urls.filter((value) => value.includes('favorite'))) {
      expect(url).not.toMatch(/actor|owner|user/i)
    }
    wrapper.unmount()
  })
})
