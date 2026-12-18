import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import ChannelCatalog from './ChannelCatalog.vue'

// 目录页的手动新增：入口只给管理员；打开时显式 GET 父级；成功后只重读当前详情与列表。

afterEach(() => {
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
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
      lines: [],
    },
  ],
  sources: [],
}

interface Call {
  url: string
  method: string
  body?: string
}

function stubCatalog(role: string, postResponse: () => Response) {
  const calls: Call[] = []
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input)
      const method = init?.method ?? 'GET'
      calls.push({ url, method, body: typeof init?.body === 'string' ? init.body : undefined })
      if (url.includes('/auth/session')) return json({ id: 1, login: 'meo', role })
      if (url.includes('/taxonomy')) {
        return json({ policy: { version: 1, template: '', rules: [] }, public_variables: [], own_variable: '', provider: 'deterministic_fixture', schema: 'v1' })
      }
      if (url.includes('/discovery/sources')) return json({ providers: [], sources: [] })
      if (url.endsWith('/lines/manual') || url.endsWith('/groups/manual')) return postResponse()
      if (url.includes('/groups/g1/metadata')) return json({ id: 'g1', kind: 'group', version: 5, display_name: 'Plus' })
      if (url.includes('/sites/s1/metadata')) return json({ id: 's1', kind: 'site', version: 7, display_name: 'DragonAPI', icon_mode: 'automatic' })
      if (url.includes('/sites/s1/sources')) return json({ items: [], total: 0, limit: 10, cursor: null, watermark: 0 })
      if (/\/catalog\/sites\/s1$/.test(url)) return json(detail)
      if (url.includes('/catalog/sites?')) return json({ items: [siteSummary], total: 1, page: 1, limit: 25 })
      if (url.includes('/catalog/tags')) return json({ items: [] })
      return json({ items: [], total: 0, page: 1, limit: 25 })
    }),
  )
  return calls
}

function buttonByLabel(label: string): HTMLButtonElement | undefined {
  return document.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`) ?? undefined
}

async function openDrawer() {
  const tab = [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === '已收录站点')!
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

async function mountCatalog(role: string, post: () => Response = () => json({}, 500)) {
  const calls = stubCatalog(role, post)
  mount(ChannelCatalog, { attachTo: document.body })
  await flushPromises()
  await flushPromises()
  await openDrawer()
  return calls
}

async function fillAndSubmit(key: string, name: string) {
  for (const [id, value] of [['manual-key', key], ['manual-name', name]] as const) {
    const input = document.getElementById(id) as HTMLInputElement
    input.value = value
    input.dispatchEvent(new Event('input'))
  }
  await flushPromises()
  document.querySelector<HTMLButtonElement>('[data-slot="dialog-content"] button[type="submit"]')!.click()
  await flushPromises()
  await flushPromises()
}

const lineReceipt = {
  kind: 'line',
  id: 'l9',
  parent_id: 'g1',
  parent_version: 5,
  stable_key: 'vendor/dialogue-v2',
  display_name: '示例对话模型',
  version: 1,
  listed: false,
}

describe('目录页：管理员手动新增入口', () => {
  it('管理员在站点与分组上看到两个入口，非管理员一个也看不到', async () => {
    await mountCatalog('administrator')
    expect(buttonByLabel('在站点下新增分组：DragonAPI')).toBeDefined()
    expect(buttonByLabel('在分组下添加模型：Plus')).toBeDefined()
    document.body.innerHTML = ''

    await mountCatalog('operator')
    expect(buttonByLabel('在站点下新增分组：DragonAPI')).toBeUndefined()
    expect(buttonByLabel('在分组下添加模型：Plus')).toBeUndefined()
  })

  it('打开分组入口只显式 GET 当前分组资料，不预取也不提交', async () => {
    const calls = await mountCatalog('administrator')
    expect(calls.some((c) => c.url.endsWith('/groups/g1/metadata'))).toBe(false)
    buttonByLabel('在分组下添加模型：Plus')!.click()
    await flushPromises()
    await flushPromises()
    expect(calls.filter((c) => c.url.endsWith('/groups/g1/metadata') && c.method === 'GET')).toHaveLength(1)
    expect(calls.some((c) => c.method === 'POST')).toBe(false)
    expect(document.body.textContent).toContain('父级资料 v5')
  })

  it('打开站点入口读取站点资料', async () => {
    const calls = await mountCatalog('administrator')
    buttonByLabel('在站点下新增分组：DragonAPI')!.click()
    await flushPromises()
    await flushPromises()
    expect(calls.filter((c) => c.url.endsWith('/sites/s1/metadata') && c.method === 'GET')).toHaveLength(1)
    expect(document.body.textContent).toContain('父级资料 v7')
  })

  it('201 回执全部对上后：POST 一次，重读当前详情与列表，抽屉仍停在原站点', async () => {
    const calls = await mountCatalog('administrator', () => json(lineReceipt, 201))
    const beforeList = calls.filter((c) => c.url.includes('/catalog/sites?')).length
    const beforeDetail = calls.filter((c) => /\/catalog\/sites\/s1$/.test(c.url)).length
    buttonByLabel('在分组下添加模型：Plus')!.click()
    await flushPromises()
    await flushPromises()
    await fillAndSubmit('vendor/dialogue-v2', '示例对话模型')

    const posts = calls.filter((c) => c.method === 'POST')
    expect(posts).toHaveLength(1)
    expect(posts[0]!.url).toBe('/api/v1/catalog/groups/g1/lines/manual')
    expect(JSON.parse(posts[0]!.body!)).toEqual({
      expected_parent_version: 5,
      stable_key: 'vendor/dialogue-v2',
      display_name: '示例对话模型',
    })
    expect(calls.filter((c) => c.url.includes('/catalog/sites?')).length).toBeGreaterThan(beforeList)
    expect(calls.filter((c) => /\/catalog\/sites\/s1$/.test(c.url)).length).toBeGreaterThan(beforeDetail)
    expect(document.body.textContent).toContain('已创建')
    expect(buttonByLabel('在分组下添加模型：Plus')).toBeDefined()
    expect(document.body.textContent).toContain('DragonAPI')
  })

  it('409 与结果未知都不刷新目录、不宣告创建，也不自动重发', async () => {
    for (const failing of [() => json({ error: { code: 'conflict', message: '冲突' } }, 409), () => json({}, 503)]) {
      document.body.innerHTML = ''
      const calls = await mountCatalog('administrator', failing)
      const beforeDetail = calls.filter((c) => /\/catalog\/sites\/s1$/.test(c.url)).length
      buttonByLabel('在分组下添加模型：Plus')!.click()
      await flushPromises()
      await flushPromises()
      await fillAndSubmit('vendor/dialogue-v2', '示例对话模型')
      expect(calls.filter((c) => c.method === 'POST')).toHaveLength(1)
      expect(calls.filter((c) => /\/catalog\/sites\/s1$/.test(c.url)).length).toBe(beforeDetail)
      expect(document.body.textContent).not.toContain('已创建')
      expect((document.getElementById('manual-key') as HTMLInputElement).value).toBe('vendor/dialogue-v2')
    }
  })

  it('分组新增使用站点路径', async () => {
    const groupReceipt = { ...lineReceipt, kind: 'group', parent_id: 's1', parent_version: 7, stable_key: 'dialogue-next' }
    const calls = await mountCatalog('administrator', () => json(groupReceipt, 201))
    buttonByLabel('在站点下新增分组：DragonAPI')!.click()
    await flushPromises()
    await flushPromises()
    await fillAndSubmit('dialogue-next', '示例对话模型')
    const post = calls.find((c) => c.method === 'POST')!
    expect(post.url).toBe('/api/v1/catalog/sites/s1/groups/manual')
    expect(JSON.parse(post.body!).expected_parent_version).toBe(7)
  })
})
