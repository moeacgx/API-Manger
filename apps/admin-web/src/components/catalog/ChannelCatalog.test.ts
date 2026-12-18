import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import ChannelCatalog from './ChannelCatalog.vue'

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function makeLine(id: string, value: string | null) {
  return {
    id,
    model_key: `k-${id}`,
    model_name: `M-${id}`,
    listed: true,
    quote: {
      state: value === null ? 'unverified' : 'comparable',
      nominal_multiplier: '2.00',
      effective_multiplier: value,
      currency: 'CNY',
      billing_unit: '1M tokens',
      checked_at: '2026-12-01T08:00:00Z',
    },
    site_id: 's1',
    site_name: 'DragonAPI',
    group_id: 'g1',
    group_name: 'Plus',
    category_key: 'codex',
    confirmed_tag_keys: [],
  }
}

function modelSummary(id: string, minimum: string | null, count = 1) {
  return { key: `k-${id}`, name: `M-${id}`, vendor: 'OpenAI', sites: count, groups: count, minimum }
}
function directory(items: ReturnType<typeof modelSummary>[]) {
  return json({ items, total: items.length, vendors: [{ key: 'openai', name: 'OpenAI' }], page: 1, limit: 25 })
}

function stubFetch(handler: (url: string) => Response) {
  const spy = vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) => handler(String(input)))
  vi.stubGlobal('fetch', spy)
  return spy
}

async function settle() {
  await flushPromises()
}

describe('ChannelCatalog 页面', () => {
  it('挂载即用会话 cookie 取数；打开手动试测时请求不带令牌，并使用后端嵌套报价', async () => {
    const calls: RequestInit[] = []
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input)
      if (url.includes('/catalog/models?')) return directory([modelSummary('pass', '0.2')])
      if (url.includes('/eligibility')) {
        calls.push(init ?? {})
        return json({ eligible: true, reasons: [], quote: { effective_multiplier: '0.2' } })
      }
      if (url.includes('/tags')) return json({ items: [] })
      return json({ items: [makeLine('pass', '0.2')], total: 1, page: 1, limit: 25 })
    }))
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await settle()
    // 模型优先：先打开该模型的线路，再手动加入试测。
    await wrapper.get('[aria-label="查看 M-pass 的线路详情"]').trigger('click')
    await flushPromises()
    expect(calls).toHaveLength(0)
    await wrapper.get('[aria-label="把 M-pass 手动加入试测"]').trigger('click')
    await flushPromises()
    expect(calls).toHaveLength(1)
    expect(new Headers(calls[0]!.headers).has('Authorization')).toBe(false)
    expect(calls[0]!.credentials).toBe('same-origin')
    expect(document.body.textContent).toContain('当前折算倍率 0.2×')
    wrapper.unmount()
  })
  afterEach(() => {
    vi.unstubAllGlobals()
    document.body.innerHTML = ''
  })

  it('渠道管理始终请求已收录站点，忽略外部传入的全部站点页签', async () => {
    const spy = stubFetch((url) =>
      url.includes('/tags')
        ? json({ items: [] })
        : url.includes('/sites')
          ? json({
              items: [
                {
                  id: 's1',
                  name: '已收录站点',
                  entry_url: 'https://example.invalid',
                  collection_state: 'collected',
                  authorization_state: 'unconfigured',
                  group_count: 0,
                },
              ],
              total: 1,
              page: 1,
              limit: 25,
            })
          : directory([]),
    )
    const wrapper = mount(ChannelCatalog, {
      attachTo: document.body,
      props: { initialTab: 'all', heading: '站点收录', management: true },
    })
    await flushPromises()

    const urls = spy.mock.calls.map(([input]) => String(input))
    expect(urls.some((url) => url.includes('/sites') && url.includes('collection_state=collected'))).toBe(true)
    // 初始不读取模型线路；管理页只展示站点管理视图。
    expect(urls.some((url) => url.includes('/catalog/lines'))).toBe(false)
    expect(document.body.textContent).toContain('已收录站点')
    expect(document.querySelector('#catalog-title')?.textContent).toBe('站点收录')
    const tabs = Array.from(document.querySelectorAll('[role="tab"]')).map((el) => el.textContent?.trim())
    expect(tabs).toEqual([])
    expect(wrapper.text()).not.toContain('添加站点')
    wrapper.unmount()
  })

  it('挂载即用会话 cookie 取数：同源、cache no-store，不带 Authorization', async () => {
    const spy = stubFetch((url) =>
      url.includes('/tags') ? json({ items: [] }) : directory([]),
    )
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await flushPromises()

    expect(spy).toHaveBeenCalled()
    for (const [, init] of spy.mock.calls) {
      expect(new Headers((init as RequestInit).headers).has('Authorization')).toBe(false)
      expect((init as RequestInit).credentials).toBe('same-origin')
    }
    expect(wrapper.text()).not.toContain('访问令牌')
    expect(wrapper.find('input[type=password]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('挂载后请求真实接口，并把待核对线路排在可比线路之后', async () => {
    const spy = stubFetch((url) =>
      url.includes('/tags')
        ? json({ items: [] })
        : directory([modelSummary('low', '0.20'), modelSummary('high', '0.60'), modelSummary('unknown', null)]),
    )
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await settle()

    const lineCall = spy.mock.calls.find((call) => String(call[0]).includes('/catalog/models?'))
    expect(lineCall).toBeTruthy()
    const rows = wrapper.findAll('tbody tr')
    const order = rows.map((row) => /^M-(\w+)$/.exec(row.find('td button').text().trim())?.[1])
    expect(order).toEqual(['low', 'high', 'unknown'])
    expect(wrapper.text()).toContain('0.20×')
    wrapper.unmount()
  })

  it('401：显示登录已失效说明，不提供重试按钮，也不显示空目录', async () => {
    stubFetch((url) =>
      url.includes('/catalog/models?')
        ? json({ error: { code: 'unauthorized', message: 'nope' } }, 401)
        : json({ items: [] }),
    )
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await settle()

    expect(wrapper.find('[role=alert]').exists()).toBe(true)
    expect(wrapper.get('[role=alert]').text()).toContain('登录已失效')
    expect(wrapper.text()).not.toContain('没有符合条件的模型线路')
    expect(wrapper.findAll('button').some((button) => button.text() === '重试')).toBe(false)
    wrapper.unmount()
  })

  it('后端失败：显示错误并提供重试，不回退到任何模拟数据', async () => {
    stubFetch((url) =>
      url.includes('/tags') ? json({ items: [] }) : json({ error: { code: 'x', message: 'boom' } }, 500),
    )
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await settle()

    expect(wrapper.text()).toContain('后端返回了错误')
    expect(wrapper.text()).toContain('HTTP 500')
    expect(wrapper.findAll('button').some((button) => button.text() === '重试')).toBe(true)
    expect(wrapper.findAll('tbody tr')).toHaveLength(0)
    wrapper.unmount()
  })

  it('已收录站点：从卡片打开分组，在当前页查看站点详情与模型', async () => {
    const detail = {
      site: {
        id: 's1',
        name: '已收录站点',
        entry_url: 'https://example.invalid',
        collection_state: 'collected',
        authorization_state: 'authorized',
        group_count: 1,
      },
      groups: [
        {
          id: 'g1',
          name: 'Plus 分组',
          description: '',
          category_key: 'codex',
          confirmed_tag_keys: [],
          suggested_tag_keys: [],
          version: 1,
          lines: [
            {
              id: 'l1',
              model_key: 'k-gpt',
              model_name: 'M-gpt',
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
          ],
        },
      ],
      sources: [],
    }
    const spy = stubFetch((url) => {
      if (url.includes('/tags')) return json({ items: [] })
      if (url.includes('/sites/s1')) return json(detail)
      return json({
        items: [
          {
            id: 's1',
            name: '已收录站点',
            entry_url: 'https://example.invalid',
            collection_state: 'collected',
            authorization_state: 'authorized',
            group_count: 1,
          },
        ],
        total: 1,
        page: 1,
        limit: 25,
      })
    })
    const wrapper = mount(ChannelCatalog, {
      attachTo: document.body,
      props: { initialTab: 'collected', heading: '站点收录' },
    })
    await flushPromises()

    expect(spy.mock.calls.some(([input]) => String(input).endsWith('/sites/s1'))).toBe(false)
    expect(wrapper.find('[data-testid="site-detail-pane"]').exists()).toBe(false)
    await wrapper.get('[data-site-id="s1"]').trigger('click')
    await settle()
    expect(document.querySelector('[role="dialog"]')).not.toBeNull()
    expect(spy.mock.calls.some(([input]) => String(input).includes('/groups/ranking?') && String(input).includes('site_id=s1'))).toBe(true)
    const full = [...document.querySelectorAll('button')].find(b => b.textContent?.trim() === '完整详情')
    expect(full).toBeDefined()
    full!.click()
    await settle()
    expect(document.body.textContent).toContain('Plus 分组')
    expect(document.body.textContent).toContain('M-gpt')
    expect(spy.mock.calls.filter(([input]) => String(input).endsWith('/sites/s1'))).toHaveLength(1)
    wrapper.unmount()
  })

  it('空目录：显示空态说明', async () => {
    stubFetch((url) =>
      url.includes('/tags')
        ? json({ items: [] })
        : directory([]),
    )
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await settle()

    expect(wrapper.text()).toContain('没有符合条件的模型线路')
    wrapper.unmount()
  })

  it('模型优先：先按模型汇总，点开后进入模型详情（含概览、紧凑筛选与线路列表），可返回目录', async () => {
    const lines = [
      makeLine('pass', '0.20'),
      {
        ...makeLine('plus', '0.35'),
        model_key: 'k-pass',
        model_name: 'M-pass',
        site_id: 's2',
        site_name: 'PoolAPI',
        group_id: 'g2',
        group_name: 'Pro',
      },
    ]
    const spy = stubFetch((url) =>
      url.includes('/tags') ? json({ items: [] }) : url.includes('/catalog/models?')
        ? directory([modelSummary('pass', '0.2', 2)]) : json({ items: lines, total: 2, page: 1, limit: 25 }),
    )
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await settle()

    // 默认是模型汇总：一行一个模型，而不是一条线路一行。
    expect(wrapper.find('[data-testid="model-lines-table"]').exists()).toBe(true)
    expect(wrapper.findAll('tbody tr')).toHaveLength(1)
    expect(wrapper.text()).toContain('2 个分组')

    await wrapper.get('[aria-label="查看 M-pass 的线路详情"]').trigger('click')
    await settle()

    // 进入独立的模型详情层级：目录的页签、全局筛选与目录标题行让位给详情页首屏与概览。
    expect(wrapper.find('[data-testid="model-lines-table"]').exists()).toBe(false)
    expect(wrapper.find('[role="tab"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="model-detail-overview"]').exists()).toBe(true)
    expect(wrapper.find('#catalog-title').exists()).toBe(false)
    expect(wrapper.findAll('h1')).toHaveLength(1)
    expect(wrapper.get('h1').text()).toBe('M-pass')
    expect(wrapper.get('[aria-label="返回模型目录"]').text()).toContain('渠道与分组')
    // 外壳据此让出通用页名，避免同屏两个页面标题。
    expect(wrapper.emitted('detail-change')?.at(-1)).toEqual([true])
    expect(wrapper.text()).toContain('M-pass')
    expect(wrapper.text()).toContain('DragonAPI · Plus')
    expect(wrapper.text()).toContain('PoolAPI · Pro')
    expect(wrapper.findAll('[aria-label="把 M-pass 手动加入试测"]')).toHaveLength(2)
    expect(spy.mock.calls.some(([input]) => String(input).includes('model_key=k-pass'))).toBe(true)

    // 返回目录：模型汇总与页签一起回来，不再显示详情页。
    await wrapper.get('[aria-label="返回模型目录"]').trigger('click')
    await settle()
    expect(wrapper.find('[data-testid="model-lines-table"]').exists()).toBe(true)
    expect(wrapper.findAll('[role="tab"]').map((tab) => tab.text())).toEqual([
      '模型目录',
      '站点分组排行',
      '全部站点',
      '已收录站点',
      '未收录站点',
    ])
    expect(wrapper.find('[data-testid="model-detail-overview"]').exists()).toBe(false)
    // 回到目录：目录标题行回来，外壳恢复通用页名。
    expect(wrapper.find('#catalog-title').exists()).toBe(true)
    expect(wrapper.findAll('h1')).toHaveLength(0)
    expect(wrapper.emitted('detail-change')?.at(-1)).toEqual([false])
    wrapper.unmount()
  })
})
