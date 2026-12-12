import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { SiteDetail, SiteSummary } from '@/api/catalog'
import SiteList from './SiteList.vue'

// 主从两栏：左列站点摘要，右列当前选中站点的详情。
// 只有选中才读取该站点详情；换站点或换角色时在途响应作废；窄屏可返回列表。

afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

type Deferred = {
  promise: Promise<Response>
  resolve: (body: unknown) => void
}

function deferred(): Deferred {
  let resolve!: (body: unknown) => void
  const promise = new Promise<Response>((done) => {
    resolve = (body) => done(json(body))
  })
  return { promise, resolve }
}

function site(id: string, name: string, overrides: Partial<SiteSummary> = {}): SiteSummary {
  return {
    id,
    name,
    entry_url: `https://${id}.example`,
    collection_state: 'collected',
    authorization_state: 'authorized',
    group_count: 1,
    ...overrides,
  }
}

function detail(id: string, name: string, groupName: string): SiteDetail {
  return {
    site: site(id, name),
    groups: [
      {
        id: `g-${id}`,
        name: groupName,
        description: '',
        category_key: 'codex',
        confirmed_tag_keys: [],
        suggested_tag_keys: [],
        version: 1,
        lines: [
          {
            id: `l-${id}-ok`,
            model_key: `k-${id}-ok`,
            model_name: `${groupName} 可比线路`,
            listed: true,
            quote: {
              state: 'comparable',
              nominal_multiplier: '2',
              effective_multiplier: '0.20',
              currency: 'CNY',
              billing_unit: 'token_reference',
              checked_at: '2026-12-01T08:00:00Z',
            },
          },
          {
            id: `l-${id}-unknown`,
            model_key: `k-${id}-unknown`,
            model_name: `${groupName} 待核对线路`,
            listed: false,
            quote: {
              state: 'unverified',
              nominal_multiplier: null,
              effective_multiplier: null,
              currency: null,
              billing_unit: null,
              checked_at: null,
            },
          },
        ],
      },
    ],
    sources: [],
  }
}

function readyState(items: SiteSummary[]): {
  phase: 'ready'
  items: SiteSummary[]
  total: number
  page: number
  limit: number
  error: null
} {
  return { phase: 'ready', items, total: items.length, page: 1, limit: 25, error: null }
}

function mountList(items: SiteSummary[], role: string | null = 'administrator') {
  return mount(SiteList, {
    attachTo: document.body,
    props: { state: readyState(items), tab: 'collected', hasFilters: false, role },
  })
}

describe('站点列表主从布局', () => {
  it('选中站点才读取该站点详情，右侧显示授权、分组与线路，缺项显示待核对', async () => {
    const pending = deferred()
    const spy = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input)
      if (url.includes('/sites/s1')) return pending.promise
      return json({ error: { code: 'x', message: 'unexpected' } }, 500)
    })
    vi.stubGlobal('fetch', spy)

    const wrapper = mountList([site('s1', 'DragonAPI')])
    await flushPromises()

    // 选中前：只有左边列表，没有右侧详情，也没有任何站点详情请求。
    expect(wrapper.find('[data-testid="site-list"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="site-detail-pane"]').text()).toContain('从左侧选择一个站点')
    expect(spy).not.toHaveBeenCalled()

    await wrapper.get('[aria-label="选择站点 DragonAPI"]').trigger('click')
    await flushPromises()
    expect(spy).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-testid="site-detail-pane"]').text()).toContain('正在读取站点详情')

    pending.resolve(detail('s1', 'DragonAPI', 'Plus 分组'))
    await flushPromises()

    const pane = wrapper.find('[data-testid="site-detail-pane"]')
    expect(pane.text()).toContain('Plus 分组')
    // 授权、收录、上架分开写，收藏不出现在授权里。
    expect(pane.text()).toContain('授权')
    expect(pane.text()).toContain('已授权')
    expect(pane.text()).toContain('已收录')
    expect(pane.text()).toContain('已上架 1/2 条')
    // 可比报价照服务端显示；不可比的线路显示待核对，不补 0。
    expect(pane.text()).toContain('0.20×')
    expect(pane.text()).toContain('报价待核对')
    expect(pane.text()).not.toContain('0.00×')

    // 重复选中同一站点只保持选中，不重复请求。
    await wrapper.get('[aria-label="选择站点 DragonAPI"]').trigger('click')
    await flushPromises()
    expect(spy).toHaveBeenCalledTimes(1)
    wrapper.unmount()
  })

  it('切换站点：先到的旧站点响应作废，右侧只显示当前站点', async () => {
    const first = deferred()
    const second = deferred()
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = String(input)
        return url.includes('/sites/s1') ? first.promise : second.promise
      }),
    )

    const wrapper = mountList([site('s1', 'DragonAPI'), site('s2', 'PoolAPI')])
    await flushPromises()

    await wrapper.get('[aria-label="选择站点 DragonAPI"]').trigger('click')
    await flushPromises()
    await wrapper.get('[aria-label="选择站点 PoolAPI"]').trigger('click')
    await flushPromises()

    second.resolve(detail('s2', 'PoolAPI', 'Pro 分组'))
    await flushPromises()
    expect(wrapper.find('[data-testid="site-detail-pane"]').text()).toContain('Pro 分组')

    // 旧站点的迟到响应不能覆盖当前站点。
    first.resolve(detail('s1', 'DragonAPI', 'Plus 分组'))
    await flushPromises()
    const paneText = wrapper.find('[data-testid="site-detail-pane"]').text()
    expect(paneText).toContain('Pro 分组')
    expect(paneText).not.toContain('Plus 分组')
    wrapper.unmount()
  })

  it('角色变更：之前在途的详情响应作废，不落到新角色下', async () => {
    const pending = deferred()
    vi.stubGlobal('fetch', vi.fn(async () => pending.promise))

    const wrapper = mountList([site('s1', 'DragonAPI')], 'administrator')
    await flushPromises()

    await wrapper.get('[aria-label="选择站点 DragonAPI"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="site-detail-pane"]').text()).toContain('正在读取站点详情')

    await wrapper.setProps({ role: 'reader' })
    await flushPromises()

    pending.resolve(detail('s1', 'DragonAPI', 'Plus 分组'))
    await flushPromises()

    const paneText = wrapper.find('[data-testid="site-detail-pane"]').text()
    expect(paneText).not.toContain('Plus 分组')
    expect(paneText).toContain('详情尚未读取')
    wrapper.unmount()
  })

  it('窄屏：选中进入详情，返回列表清空选中，不残留详情', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => json(detail('s1', 'DragonAPI', 'Plus 分组'))))

    const wrapper = mountList([site('s1', 'DragonAPI')])
    await flushPromises()

    await wrapper.get('[aria-label="选择站点 DragonAPI"]').trigger('click')
    await flushPromises()

    // 详情态：列表让位给详情，返回按钮只在窄屏出现。
    expect(wrapper.find('[data-testid="site-list"]').classes()).toContain('hidden')
    expect(wrapper.find('[data-testid="site-detail-pane"]').text()).toContain('Plus 分组')
    const back = wrapper.get('[aria-label="返回站点列表"]')
    expect(back.classes()).toContain('lg:hidden')

    await back.trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-testid="site-list"]').classes()).not.toContain('hidden')
    expect(wrapper.find('[data-testid="site-detail-pane"]').text()).toContain('从左侧选择一个站点')
    expect(wrapper.find('[aria-label="选择站点 DragonAPI"]').attributes('aria-pressed')).toBe('false')
    wrapper.unmount()
  })
})
