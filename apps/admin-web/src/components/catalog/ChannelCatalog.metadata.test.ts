import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import ChannelCatalog from './ChannelCatalog.vue'
import { resetSiteIconRevisions } from '@/lib/site-icon-refresh'

// 目录页的资料编辑：入口只给管理员；保存后按真实刷新事件更新列表、详情与图标地址。

afterEach(() => {
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

beforeEach(() => {
  resetSiteIconRevisions()
})

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

const siteSummary = {
  id: 's1',
  name: 'DragonAPI',
  entry_url: 'https://example.com',
  collection_state: 'collected',
  authorization_state: 'unconfigured',
  group_count: 1,
}

const detail = {
  site: siteSummary,
  groups: [
    {
      id: 'g1',
      name: 'Plus',
      description: '',
      category_key: 'codex',
      confirmed_tag_keys: [],
      suggested_tag_keys: [],
      version: 2,
      lines: [
        {
          id: 'l1',
          model_key: 'gpt-5',
          model_name: 'GPT-5',
          listed: true,
          quote: {
            state: 'comparable',
            nominal_multiplier: '2.00',
            effective_multiplier: '0.20',
            currency: 'CNY',
            billing_unit: '1M tokens',
            checked_at: '2026-12-01T08:00:00Z',
          },
        },
      ],
    },
  ],
  sources: [],
}

const taxonomyOverview = {
  policy: { version: 1, template: '', rules: [] },
  public_variables: [],
  own_variable: '',
  provider: 'deterministic_fixture',
  schema: 'v1',
}

interface Call {
  url: string
  method: string
  body?: string
}

function stubCatalog(role: string) {
  const calls: Call[] = []
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input)
    const method = init?.method ?? 'GET'
    calls.push({ url, method, body: typeof init?.body === 'string' ? init.body : undefined })

    if (url.includes('/auth/session')) return json({ id: 1, login: 'meo', role })
    if (url.includes('/taxonomy')) return json(taxonomyOverview)
    if (url.includes('/discovery/sources')) return json({ providers: [], sources: [] })
    if (url.includes('/metadata')) {
      if (method === 'PUT') {
        return json({ id: 's1', kind: 'site', version: 4, display_name: '新站点名', icon_mode: 'automatic' })
      }
      return json({ id: 's1', kind: 'site', version: 3, display_name: 'DragonAPI', icon_mode: 'automatic' })
    }
    if (url.includes('/sites/s1/sources')) {
      return json({ items: [], total: 0, limit: 10, cursor: null, watermark: 0 })
    }
    if (/\/catalog\/sites\/s1$/.test(url)) return json(detail)
    if (url.includes('/catalog/sites?')) return json({ items: [siteSummary], total: 1, page: 1, limit: 25 })
    if (url.includes('/catalog/tags')) return json({ items: [] })
    return json({ items: [], total: 0, page: 1, limit: 25 })
  })
  vi.stubGlobal('fetch', fetchImpl)
  return calls
}

function buttonByText(text: string): HTMLButtonElement | undefined {
  const exact = [...document.querySelectorAll('button')].find(
    (button) => button.textContent?.trim() === text,
  )
  if (exact) return exact as HTMLButtonElement
  return [...document.querySelectorAll('button')].find((button) =>
    (button.textContent ?? '').includes(text),
  ) as HTMLButtonElement | undefined
}

function buttonByLabel(label: string): HTMLButtonElement | undefined {
  return document.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`) ?? undefined
}

async function openDrawer() {
  // 目录默认停在“模型”页签：站点列表在“已收录”里。
  // Tabs 触发器和 Radix/Reka 一致，用 mousedown 激活。
  const tab = buttonByText('已收录站点')!
  tab.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
  tab.click()
  await flushPromises()
  await flushPromises()
  document.querySelector<HTMLButtonElement>('[data-site-id="s1"]')!.click()
  await flushPromises()
  const detail = [...document.querySelectorAll('button')].find(button => button.textContent?.trim() === '完整详情')
  expect(detail).toBeDefined()
  detail!.click()
  await flushPromises()
  await flushPromises()
}

describe('目录页：资料编辑入口的角色与保存刷新', () => {
  it('管理员打开站点详情后看到编辑入口，读到的角色来自服务端会话', async () => {
    const calls = stubCatalog('administrator')
    mount(ChannelCatalog, { attachTo: document.body })
    await flushPromises()
    await flushPromises()

    expect(buttonByLabel('编辑站点资料：DragonAPI')).toBeUndefined()

    await openDrawer()

    expect(calls.some((call) => call.url.includes('/auth/session'))).toBe(true)
    expect(buttonByLabel('编辑站点资料：DragonAPI')).toBeDefined()
    expect(buttonByLabel('编辑分组资料：Plus')).toBeDefined()
    expect(buttonByLabel('编辑模型资料：GPT-5')).toBeDefined()
  })

  it('非管理员看不到任何资料编辑入口', async () => {
    stubCatalog('operator')
    mount(ChannelCatalog, { attachTo: document.body })
    await flushPromises()
    await flushPromises()
    await openDrawer()

    expect(buttonByLabel('编辑站点资料：DragonAPI')).toBeUndefined()
    expect(buttonByLabel('编辑分组资料：Plus')).toBeUndefined()
    expect(buttonByLabel('编辑模型资料：GPT-5')).toBeUndefined()
  })

  it('用编辑器保存站点资料后：列表与详情真实重读，图标换新同源地址', async () => {
    const calls = stubCatalog('administrator')
    mount(ChannelCatalog, { attachTo: document.body })
    await flushPromises()
    await flushPromises()
    await openDrawer()

    const beforeList = calls.filter((call) => call.url.includes('/catalog/sites?')).length
    const beforeDetail = calls.filter((call) => /\/catalog\/sites\/s1$/.test(call.url)).length

    buttonByLabel('编辑站点资料：DragonAPI')!.click()
    await flushPromises()
    await vi.waitFor(() => {
      expect(document.getElementById('metadata-name')).not.toBeNull()
    })

    const input = document.getElementById('metadata-name') as HTMLInputElement
    input.value = '新站点名'
    input.dispatchEvent(new Event('input'))
    await flushPromises()

    document.querySelector<HTMLButtonElement>('[data-slot="dialog-content"] button[type="submit"]')!.click()
    await flushPromises()
    await flushPromises()

    const put = calls.find((call) => call.url.includes('/metadata') && call.method === 'PUT')
    expect(put).toBeDefined()
    expect(JSON.parse(String(put!.body))).toEqual({
      expected_version: 3,
      display_name: '新站点名',
    })

    // 保存成功后确实重新读取了列表与当前详情，而不是只改本地对象。
    expect(calls.filter((call) => call.url.includes('/catalog/sites?')).length).toBeGreaterThan(
      beforeList,
    )
    expect(calls.filter((call) => /\/catalog\/sites\/s1$/.test(call.url)).length).toBeGreaterThan(
      beforeDetail,
    )
    await vi.waitFor(() => {
      const icons = [...document.querySelectorAll<HTMLImageElement>('img')]
      expect(icons.some((img) => img.getAttribute('src') === '/api/v1/catalog/sites/s1/icon?v=1')).toBe(
        true,
      )
    })
  })
})
