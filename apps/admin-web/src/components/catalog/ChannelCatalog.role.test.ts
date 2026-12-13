import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import ChannelCatalog from './ChannelCatalog.vue'

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function overview() {
  return {
    policy: {
      version: 5,
      template: '公共模板',
      rules: [{ kind: 'tag', key: 'm2_fixture', category_key: 'codex', version: 2, configuration: {
        name: '隔离标签', description: '', include_keywords: [], exclude_keywords: [], match_prompt: '', exclude_prompt: '', positive_examples: [], negative_examples: [], active: true,
      } }],
    },
    public_variables: ['group_name'],
    own_variable: 'x',
    provider: 'deterministic_fixture',
    schema: 'catalog.taxonomy.v1',
  }
}

function stubBackend(taxonomy: () => Promise<Response> | Response = () => json(overview())) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input)
      if (url.includes('/taxonomy/history')) return json({ items: [], next_after_revision: null, limit: 100 })
      if (url.includes('/taxonomy')) return taxonomy()
      if (url.includes('/favorites')) return json({ items: [], next_after: null, limit: 50 })
      if (url.includes('/tags')) return json({ items: [] })
      return json({ items: [], total: 0, page: 1, limit: 25 })
    }),
  )
}

function button(name: string): boolean {
  return Array.from(document.body.querySelectorAll('button')).some(
    (entry) => entry.getAttribute('aria-label') === name || entry.textContent?.trim() === name,
  )
}

afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('目录页角色：分类写入口', () => {
  it('只有精确 administrator 显示「分类配置」「稳定标签」，收藏入口保留', async () => {
    stubBackend()
    const wrapper = mount(ChannelCatalog, { props: { role: 'administrator' }, attachTo: document.body })
    await flushPromises()
    expect(button('分类配置')).toBe(true)
    expect(button('稳定标签')).toBe(true)

    await wrapper.setProps({ role: 'reader' })
    await flushPromises()
    expect(button('分类配置')).toBe(false)
    expect(button('稳定标签')).toBe(false)
    expect(button('我的收藏')).toBe(true)

    await wrapper.setProps({ role: undefined })
    await flushPromises()
    expect(button('分类配置')).toBe(false)
    wrapper.unmount()
  })

  it('角色丢失时关闭已打开的分类对话框，迟到响应不能重开', async () => {
    let release: (value: Response) => void = () => {}
    const pending = new Promise<Response>((resolve) => (release = resolve))
    stubBackend(() => pending)
    const wrapper = mount(ChannelCatalog, { props: { role: 'administrator' }, attachTo: document.body })
    await flushPromises()
    ;(Array.from(document.body.querySelectorAll('button')).find((entry) => entry.textContent?.trim() === '分类配置') as HTMLButtonElement).click()
    await flushPromises()
    expect(document.body.textContent).toContain('分类与标签配置')

    await wrapper.setProps({ role: 'reader' })
    await flushPromises()
    expect(document.body.textContent).not.toContain('分类与标签配置')

    release(json(overview()))
    await flushPromises()
    expect(document.body.textContent).not.toContain('分类与标签配置')
    expect(button('分类配置')).toBe(false)
    wrapper.unmount()
  })
})
