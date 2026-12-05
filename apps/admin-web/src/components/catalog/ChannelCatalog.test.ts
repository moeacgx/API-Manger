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
      if (url.includes('/eligibility')) {
        calls.push(init ?? {})
        return json({ eligible: true, reasons: [], quote: { effective_multiplier: '0.2' } })
      }
      if (url.includes('/tags')) return json({ items: [] })
      return json({ items: [makeLine('pass', '0.2')], total: 1, page: 1, limit: 25 })
    }))
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await settle()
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

  it('渠道管理：initial-tab=collected 时初始就取已收录站点并显示站点视图', async () => {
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
          : json({ items: [], total: 0, page: 1, limit: 25 }),
    )
    const wrapper = mount(ChannelCatalog, {
      attachTo: document.body,
      props: { initialTab: 'collected', heading: '站点收录' },
    })
    await flushPromises()

    const urls = spy.mock.calls.map(([input]) => String(input))
    expect(urls.some((url) => url.includes('/sites') && url.includes('collection_state=collected'))).toBe(true)
    // 初始不读取模型线路；已收录、未收录与模型三个页签都还在。
    expect(urls.some((url) => url.includes('/catalog/lines'))).toBe(false)
    expect(document.body.textContent).toContain('已收录站点')
    expect(document.querySelector('#catalog-title')?.textContent).toBe('站点收录')
    const tabs = Array.from(document.querySelectorAll('[role="tab"]')).map((el) => el.textContent?.trim())
    expect(tabs).toEqual(['模型', '已收录', '未收录'])
    wrapper.unmount()
  })

  it('挂载即用会话 cookie 取数：同源、cache no-store，不带 Authorization', async () => {
    const spy = stubFetch((url) =>
      url.includes('/tags') ? json({ items: [] }) : json({ items: [], total: 0, page: 1, limit: 25 }),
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
        : json({
            items: [makeLine('unknown', null), makeLine('high', '0.60'), makeLine('low', '0.20')],
            total: 3,
            page: 1,
            limit: 25,
          }),
    )
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await settle()

    const lineCall = spy.mock.calls.find((call) => String(call[0]).includes('/lines'))
    expect(lineCall).toBeTruthy()
    const rows = wrapper.findAll('tbody tr')
    const order = rows.map((row) => /^M-(\w+)$/.exec(row.find('td p').text().trim())?.[1])
    expect(order).toEqual(['low', 'high', 'unknown'])
    expect(wrapper.text()).toContain('报价待核对')
    expect(wrapper.text()).toContain('0.20×')
    wrapper.unmount()
  })

  it('401：显示登录已失效说明，不提供重试按钮，也不显示空目录', async () => {
    stubFetch((url) =>
      url.includes('/tags')
        ? json({ items: [] })
        : json({ error: { code: 'unauthorized', message: 'nope' } }, 401),
    )
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await settle()

    expect(wrapper.find('[role=alert]').exists()).toBe(true)
    expect(wrapper.text()).toContain('登录已失效')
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

  it('空目录：显示空态说明', async () => {
    stubFetch((url) =>
      url.includes('/tags')
        ? json({ items: [] })
        : json({ items: [], total: 0, page: 1, limit: 25 }),
    )
    const wrapper = mount(ChannelCatalog, { attachTo: document.body })
    await settle()

    expect(wrapper.text()).toContain('没有符合条件的模型线路')
    wrapper.unmount()
  })
})
