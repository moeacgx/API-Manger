import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { useCatalog } from '@/composables/useCatalog'
import ChannelCatalog from './ChannelCatalog.vue'

// 假后端：带 group.version 的内存分组，PUT 按 expected_version 做乐观并发。
// 没有真实模型或下游，只验证管理端发出的请求与对 409 的处理。

interface FakeGroup {
  id: string
  name: string
  description: string
  category_key: string | null
  confirmed_tag_keys: string[]
  suggested_tag_keys: unknown[]
  version: number
  lines: unknown[]
}

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function makeServer() {
  const group: FakeGroup = {
    id: 'g1',
    name: 'Plus 分组',
    description: '原站描述',
    category_key: 'codex',
    confirmed_tag_keys: ['codex_plus'],
    suggested_tag_keys: [
      {
        key: 'codex_plus',
        verdict: 'match',
        confidence: 90,
        reason: '名称包含 Plus',
        evidence: '{}',
        created_at: '2026-12-01T08:00:00Z',
      },
      {
        key: 'codex_pro',
        verdict: 'no_match',
        confidence: 80,
        reason: '没有 Pro 迹象',
        evidence: '{}',
        created_at: '2026-12-01T08:00:00Z',
      },
    ],
    version: 3,
    lines: [],
  }
  const tags = [
    { key: 'codex_plus', name: 'Codex Plus', category_key: 'codex', active: true },
    { key: 'codex_pro', name: 'Codex Pro', category_key: 'codex', active: true },
    { key: 'claude_max', name: 'Claude Max', category_key: 'claude', active: true },
  ]
  const site = {
    id: 's1',
    name: 'DragonAPI',
    entry_url: 'https://dragon.example',
    collection_state: 'collected',
    authorization_state: 'unconfigured',
    group_count: 1,
  }
  const puts: Array<{ url: string; body: Record<string, unknown> }> = []
  const gets: string[] = []

  const handler = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = String(input)
    const method = init?.method ?? 'GET'
    if (method === 'PUT' && url.endsWith('/groups/g1/classification')) {
      const body = JSON.parse(String(init?.body)) as {
        category_key: string | null
        tag_keys: string[]
        expected_version: number
      }
      puts.push({ url, body })
      if (body.expected_version !== group.version) {
        return json({ error: { code: 'conflict', message: '分类已被其他人更新' } }, 409)
      }
      group.category_key = body.category_key
      group.confirmed_tag_keys = body.tag_keys
      group.version += 1
      return json(group)
    }
    gets.push(url)
    if (url.includes('/catalog/models?')) {
      return json({
        items: [{ key: 'gpt-x', name: 'GPT X', vendor: 'OpenAI', sites: 1, groups: 1, minimum: '0.20' }],
        vendors: [{ key: 'openai', name: 'OpenAI' }],
        total: 1, page: 1, limit: 25,
      })
    }
    if (url.includes('/tags')) return json({ items: tags })
    if (url.includes('/sites/s1')) return json({ site, groups: [group], sources: [] })
    if (url.includes('/sites')) return json({ items: [site], total: 1, page: 1, limit: 25 })
    return json({
      items: [
        {
          id: 'l1',
          model_key: 'gpt-x',
          model_name: 'GPT X',
          listed: true,
          quote: {
            state: 'comparable',
            nominal_multiplier: '2.00',
            effective_multiplier: '0.20',
            currency: 'CNY',
            billing_unit: '1M tokens',
            checked_at: '2026-12-01T08:00:00Z',
          },
          site_id: 's1',
          site_name: 'DragonAPI',
          group_id: 'g1',
          group_name: group.name,
          category_key: group.category_key,
          confirmed_tag_keys: group.confirmed_tag_keys,
        },
      ],
      total: 1,
      page: 1,
      limit: 25,
    })
  }
  return { group, puts, gets, handler }
}

describe('分类编辑：两页同时编辑', () => {
  afterEach(() => {
    vi.unstubAllGlobals()
    document.body.innerHTML = ''
  })

  it('第二页用旧版本提交拿到 409，没有自动重新读取、重试或覆盖，显式重新读取后才能基于新版本保存', async () => {
    const server = makeServer()
    vi.stubGlobal('fetch', vi.fn(server.handler))

    const pageA = useCatalog()
    const pageB = useCatalog()
    await flushPromises()
    pageA.openSite('s1')
    pageB.openSite('s1')
    await flushPromises()

    const versionSeenByB = (() => {
      const state = pageB.detail.value
      return state.phase === 'ready' ? state.detail.groups[0]!.version : undefined
    })()
    expect(versionSeenByB).toBe(3)

    // 页 A 先保存：版本 3 → 4。
    const savedA = await pageA.saveClassification('g1', {
      category_key: 'codex',
      tag_keys: ['codex_plus', 'codex_pro'],
      expected_version: 3,
    })
    expect(savedA.ok).toBe(true)
    expect(server.group.version).toBe(4)

    // 页 B 仍带着打开时的版本 3 提交：409，服务端数据不变。
    const getsBefore = server.gets.length
    const savedB = await pageB.saveClassification('g1', {
      category_key: null,
      tag_keys: [],
      expected_version: 3,
    })
    await flushPromises()

    expect(savedB.ok).toBe(false)
    expect(server.puts).toHaveLength(2)
    expect(server.group.category_key).toBe('codex')
    expect(server.group.confirmed_tag_keys).toEqual(['codex_plus', 'codex_pro'])
    expect(server.group.version).toBe(4)
    // 409 后没有任何自动重新读取、重试或第三次写入。
    expect(server.gets.length).toBe(getsBefore)
    expect(pageB.classificationFailure.value).toMatchObject({ groupId: 'g1' })
    const stateB = pageB.detail.value
    expect(stateB.phase === 'ready' && stateB.detail.groups[0]!.version).toBe(3)
    expect(pageB.lastSavedGroupId.value).toBeNull()

    // 显式重新读取后才拿到版本 4。
    await pageB.refreshDetail('s1')
    const refreshed = pageB.detail.value
    expect(refreshed.phase === 'ready' && refreshed.detail.groups[0]!.version).toBe(4)
    expect(server.puts).toHaveLength(2)
  })
})

describe('分类编辑：页面内流程', () => {
  afterEach(() => {
    vi.unstubAllGlobals()
    document.body.innerHTML = ''
  })

  function bodyButton(text: string) {
    return Array.from(document.body.querySelectorAll('button')).find((button) =>
      button.textContent?.includes(text),
    ) as HTMLButtonElement | undefined
  }

  async function openEditor() {
    const wrapper = mount(ChannelCatalog, { props: { role: 'administrator' }, attachTo: document.body })
    await flushPromises()
    // 模型目录里的站点名单是同模型的多站汇总，不承担单站导航：
    // 先进入该模型的分组视图，再点组名打开它所在的站点抽屉。
    await wrapper.get('[aria-label="查看 GPT X 的分组"]').trigger('click')
    await flushPromises()
    await wrapper.get('[aria-label="查看 DragonAPI · Plus 分组 所在站点"]').trigger('click')
    await flushPromises()
    bodyButton('确认 / 修订分类')!.click()
    await flushPromises()
    return wrapper
  }

  function radio(label: string): HTMLInputElement {
    const found = Array.from(document.body.querySelectorAll('label')).find(
      (item) => item.textContent?.trim() === label && item.querySelector('input[type="radio"]'),
    )
    return found!.querySelector('input[type="radio"]') as HTMLInputElement
  }

  it('待判断：发 category_key=null、空 tag_keys 与打开时的 expected_version；保存后列表筛选与抽屉保留，分类与版本取服务端返回', async () => {
    const server = makeServer()
    vi.stubGlobal('fetch', vi.fn(server.handler))
    const wrapper = await openEditor()

    expect(document.body.textContent).toContain('草稿基于分组版本：v3')
    radio('待判断').click()
    radio('待判断').dispatchEvent(new Event('change', { bubbles: true }))
    await flushPromises()
    bodyButton('保存分类')!.click()
    await flushPromises()

    expect(server.puts).toHaveLength(1)
    expect(server.puts[0]!.body).toEqual({
      category_key: null,
      tag_keys: [],
      expected_version: 3,
    })
    // 抽屉仍打开，编辑器已收起，分类已按服务端返回更新为待判断。
    expect(document.body.textContent).toContain('Plus 分组')
    expect(document.body.querySelector('form[aria-label="分组分类编辑"]')).toBeNull()
    expect(document.body.textContent).toContain('待判断')
    expect(document.body.textContent).toContain('已保存分组分类')
    wrapper.unmount()
  })

  it('409：编辑器内原地显示冲突，草稿保留、不再发请求；显式重新读取后才能以新版本重新编辑', async () => {
    const server = makeServer()
    vi.stubGlobal('fetch', vi.fn(server.handler))
    const wrapper = await openEditor()

    // 另一页抢先保存，服务端版本变成 4。
    server.group.version = 4
    server.group.confirmed_tag_keys = ['codex_pro']

    const proBox = document.body.querySelector(
      '[data-tag-key="codex_pro"] [role="checkbox"]',
    ) as HTMLButtonElement
    proBox.click()
    await flushPromises()
    bodyButton('保存分类')!.click()
    await flushPromises()

    expect(server.puts).toHaveLength(1)
    expect(server.puts[0]!.body.expected_version).toBe(3)
    const conflict = document.body.querySelector('[data-testid="conflict-alert"]')
    expect(conflict?.textContent).toContain('版本冲突')
    expect(conflict?.textContent).toContain('分类已被其他人更新')
    expect(bodyButton('保存分类')!.disabled).toBe(true)
    expect(proBox.getAttribute('aria-checked')).toBe('true')

    // 没有自动重新读取：详情仍是版本 3 的快照。
    const detailGets = () => server.gets.filter((url) => url.includes('/sites/s1')).length
    const detailGetsAfterConflict = detailGets()
    await flushPromises()
    expect(detailGets()).toBe(detailGetsAfterConflict)
    expect(server.puts).toHaveLength(1)

    bodyButton('重新读取最新版本')!.click()
    await flushPromises()
    expect(detailGets()).toBe(detailGetsAfterConflict + 1)
    // 读取回来后编辑器没有被换掉，草稿仍在。
    expect(document.body.querySelector('[data-testid="draft-version"]')?.textContent).toContain('v3')
    expect(bodyButton('保存分类')!.disabled).toBe(true)

    bodyButton('以最新版本重新编辑')!.click()
    await flushPromises()
    expect(document.body.querySelector('[data-testid="draft-version"]')?.textContent).toContain('v4')
    expect(document.body.querySelector('[data-testid="reference-draft"]')).not.toBeNull()
    expect(server.puts).toHaveLength(1)
    wrapper.unmount()
  })
})
