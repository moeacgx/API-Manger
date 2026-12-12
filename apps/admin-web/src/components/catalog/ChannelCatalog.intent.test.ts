import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import ChannelCatalog from './ChannelCatalog.vue'
import type { ChannelIntent } from '@/lib/app-pages'
import { resetSiteIconRevisions } from '@/lib/site-icon-refresh'

// 模型测试证据卡片发来的一次性渠道意图：只按精确站点 ID 打开现有站点抽屉；
// “groups” 定位到分组区，“edit” 只在服务端会话确认管理员且角色允许后才打开现有资料编辑器。
// 迟到的详情、撤权、离开、换意图都不会误开别的渠道或编辑；没有任何写入请求。

let wrappers: VueWrapper[] = []
const scrolled: Element[] = []

beforeEach(() => {
  resetSiteIconRevisions()
  scrolled.length = 0
  Element.prototype.scrollIntoView = function scrollIntoView(this: Element) {
    scrolled.push(this)
  }
})

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
  delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView
})

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function siteOf(id: string, name: string) {
  return {
    id,
    name,
    entry_url: `https://${id}.example.com`,
    collection_state: 'collected',
    authorization_state: 'unconfigured',
    group_count: 1,
  }
}

function detailOf(id: string, name: string) {
  return {
    site: siteOf(id, name),
    groups: [
      {
        id: `${id}-g1`,
        name: `${name} 分组`,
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
}

interface Call {
  url: string
  method: string
}

interface Gate {
  promise: Promise<void>
  open: () => void
}

function gate(): Gate {
  let open!: () => void
  const promise = new Promise<void>((resolve) => {
    open = resolve
  })
  return { promise, open }
}

function stub(options: { sessionRole?: string; gates?: Record<string, Gate> } = {}) {
  const calls: Call[] = []
  const role = options.sessionRole ?? 'administrator'
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input)
    const method = init?.method ?? 'GET'
    calls.push({ url, method })
    for (const [pattern, held] of Object.entries(options.gates ?? {})) {
      if (new RegExp(pattern).test(url)) await held.promise
    }

    if (url.includes('/auth/session')) return json({ id: 1, login: 'meo', role })
    if (url.includes('/taxonomy')) {
      return json({
        policy: { version: 1, template: '', rules: [] },
        public_variables: [],
        own_variable: '',
        provider: 'deterministic_fixture',
        schema: 'v1',
      })
    }
    if (url.includes('/discovery/sources')) return json({ providers: [], sources: [] })
    const metadata = /\/catalog\/(site|group|line)s\/([^/]+)\/metadata/.exec(url)
    if (metadata) {
      return json({
        id: metadata[2],
        kind: metadata[1],
        version: 3,
        display_name: metadata[2] === 's2' ? '第二站' : '第一站',
        icon_mode: 'automatic',
      })
    }
    if (/\/sites\/s[12]\/sources/.test(url)) {
      return json({ items: [], total: 0, limit: 10, cursor: null, watermark: 0 })
    }
    if (/\/catalog\/sites\/s1$/.test(url)) return json(detailOf('s1', '第一站'))
    if (/\/catalog\/sites\/s2$/.test(url)) return json(detailOf('s2', '第二站'))
    if (/\/catalog\/sites\/s9$/.test(url)) return json({ error: { code: 'not_found', message: 'x' } }, 404)
    // 异常响应：按 s8 请求却回了 s1 的记录。
    if (/\/catalog\/sites\/s8$/.test(url)) return json(detailOf('s1', '第一站'))
    if (url.includes('/catalog/sites?')) {
      return json({ items: [siteOf('s1', '第一站'), siteOf('s2', '第二站')], total: 2, page: 1, limit: 25 })
    }
    if (url.includes('/catalog/tags')) return json({ items: [] })
    return json({ items: [], total: 0, page: 1, limit: 25 })
  })
  vi.stubGlobal('fetch', fetchImpl)
  return calls
}

async function settle() {
  for (let i = 0; i < 6; i++) await flushPromises()
}

function mountCatalog(props: { role?: string | null; channelIntent?: ChannelIntent | null }) {
  const wrapper = mount(ChannelCatalog, {
    attachTo: document.body,
    props: { initialTab: 'collected', ...props },
  })
  wrappers.push(wrapper)
  return wrapper
}

const intent = (siteId: string, kind: 'groups' | 'edit', nonce: number): ChannelIntent => ({
  siteId,
  intent: kind,
  nonce,
})

const editorOpen = () => document.getElementById('metadata-name') !== null
const detailCalls = (calls: Call[], id: string) =>
  calls.filter((call) => new RegExp(`/catalog/sites/${id}$`).test(call.url)).length
const writes = (calls: Call[]) => calls.filter((call) => call.method !== 'GET')

describe('目录页：模型测试直达意图', () => {
  it('查看分组：按精确站点 ID 打开抽屉并定位分组区，不打开编辑也不写入', async () => {
    const calls = stub()
    mountCatalog({ role: 'administrator', channelIntent: intent('s1', 'groups', 1) })
    await settle()

    expect(detailCalls(calls, 's1')).toBe(1)
    expect(detailCalls(calls, 's2')).toBe(0)
    expect(document.body.textContent).toContain('第一站 分组')
    const heading = document.getElementById('groups-title')
    expect(heading).not.toBeNull()
    expect(scrolled).toEqual([heading!.closest('section')])
    expect(editorOpen()).toBe(false)
    expect(writes(calls)).toEqual([])
  })

  it('晚于挂载到达的意图同样生效，且同一 nonce 只处理一次', async () => {
    const calls = stub()
    const wrapper = mountCatalog({ role: 'administrator' })
    await settle()
    expect(detailCalls(calls, 's1')).toBe(0)

    await wrapper.setProps({ channelIntent: intent('s1', 'groups', 5) })
    await settle()
    expect(detailCalls(calls, 's1')).toBe(1)

    // 抽屉关闭后，同一 nonce 再次出现（例如父级重渲染）不会再次打开。
    document.querySelector<HTMLButtonElement>('[data-slot="dialog-content"] button[aria-label="关闭"]')?.click()
    await wrapper.setProps({ channelIntent: { ...intent('s1', 'groups', 5) } })
    await settle()
    expect(detailCalls(calls, 's1')).toBe(1)

    // 更大的 nonce 会重新触发。
    await wrapper.setProps({ channelIntent: intent('s1', 'groups', 6) })
    await settle()
    expect(detailCalls(calls, 's1')).toBe(2)
  })

  it('编辑渠道：管理员会话确认后才打开现有站点资料编辑器，只读取、不写入', async () => {
    const session = gate()
    const calls = stub({ gates: { '/auth/session': session } })
    mountCatalog({ role: 'administrator', channelIntent: intent('s1', 'edit', 1) })
    await settle()

    // 详情已到，但会话角色还没读完：不得提前编辑。
    expect(document.body.textContent).toContain('第一站 分组')
    expect(editorOpen()).toBe(false)
    expect(calls.some((call) => call.url.includes('/metadata'))).toBe(false)

    session.open()
    await settle()
    await vi.waitFor(() => expect(editorOpen()).toBe(true))
    expect(calls.some((call) => /\/sites\/s1\/metadata/.test(call.url))).toBe(true)
    expect(writes(calls)).toEqual([])
  })

  it('非管理员会话：只读打开抽屉，没有编辑器也没有资料请求', async () => {
    const calls = stub({ sessionRole: 'operator' })
    mountCatalog({ role: 'operator', channelIntent: intent('s1', 'edit', 1) })
    await settle()

    expect(document.body.textContent).toContain('第一站 分组')
    expect(editorOpen()).toBe(false)
    expect(document.querySelector('button[aria-label="编辑站点资料：第一站"]')).toBeNull()
    expect(calls.some((call) => call.url.includes('/metadata'))).toBe(false)
    expect(writes(calls)).toEqual([])
  })

  it('外壳角色不是管理员时，即使会话读到管理员也不打开编辑器', async () => {
    const calls = stub({ sessionRole: 'administrator' })
    mountCatalog({ role: 'reader', channelIntent: intent('s1', 'edit', 1) })
    await settle()

    expect(document.body.textContent).toContain('第一站 分组')
    expect(editorOpen()).toBe(false)
    expect(calls.some((call) => call.url.includes('/metadata'))).toBe(false)
  })

  it('撤权：角色在会话读取期间变成非管理员，迟到的会话结果不会打开编辑', async () => {
    const session = gate()
    stub({ gates: { '/auth/session': session } })
    const wrapper = mountCatalog({ role: 'administrator', channelIntent: intent('s1', 'edit', 1) })
    await settle()
    expect(editorOpen()).toBe(false)

    await wrapper.setProps({ role: 'reader' })
    session.open()
    await settle()
    expect(editorOpen()).toBe(false)
  })

  it('请求晚到：意图已撤销或换成别的站点，旧站点的详情不会打开编辑或别的渠道', async () => {
    const first = gate()
    const calls = stub({ gates: { '/catalog/sites/s1$': first } })
    const wrapper = mountCatalog({ role: 'administrator', channelIntent: intent('s1', 'edit', 1) })
    await settle()
    expect(detailCalls(calls, 's1')).toBe(1)
    expect(editorOpen()).toBe(false)

    // 换成站点 2 的“查看分组”：站点 1 的迟到详情既不能覆盖抽屉也不能触发编辑。
    await wrapper.setProps({ channelIntent: intent('s2', 'groups', 2) })
    await settle()
    first.open()
    await settle()

    expect(document.body.textContent).toContain('第二站 分组')
    expect(document.body.textContent).not.toContain('第一站 分组')
    expect(editorOpen()).toBe(false)
    expect(calls.some((call) => /\/sites\/s1\/metadata/.test(call.url))).toBe(false)
    expect(writes(calls)).toEqual([])
  })

  it('意图被撤销（离开页面）后，迟到的详情不会再触发编辑', async () => {
    const detailGate = gate()
    const calls = stub({ gates: { '/catalog/sites/s1$': detailGate } })
    const wrapper = mountCatalog({ role: 'administrator', channelIntent: intent('s1', 'edit', 1) })
    await settle()

    await wrapper.setProps({ channelIntent: null })
    detailGate.open()
    await settle()

    expect(editorOpen()).toBe(false)
    expect(calls.some((call) => call.url.includes('/metadata'))).toBe(false)
  })

  it('不合规的站点 ID（如把站点名当 ID）被忽略：不读详情、不开抽屉', async () => {
    const calls = stub()
    const wrapper = mountCatalog({ role: 'administrator' })
    await settle()

    await wrapper.setProps({ channelIntent: intent('第一站 Dragon', 'groups', 1) })
    await settle()
    await wrapper.setProps({ channelIntent: intent('', 'edit', 2) })
    await settle()

    expect(calls.filter((call) => /\/catalog\/sites\/[^?]/.test(call.url))).toEqual([])
    expect(document.querySelector('[data-slot="dialog-content"]')).toBeNull()
  })

  it('读取失败的站点不会留下待办意图：之后会话到达也不打开编辑', async () => {
    const session = gate()
    const calls = stub({ gates: { '/auth/session': session } })
    const wrapper = mountCatalog({ role: 'administrator' })
    await settle()
    await wrapper.setProps({ channelIntent: intent('s9', 'edit', 1) })
    await settle()
    session.open()
    await settle()

    expect(editorOpen()).toBe(false)
    expect(calls.some((call) => call.url.includes('/metadata'))).toBe(false)
  })

  it('回执里的站点不是目标站点时不当作目标：不打开编辑', async () => {
    const calls = stub()
    mountCatalog({ role: 'administrator', channelIntent: intent('s8', 'edit', 1) })
    await settle()

    expect(editorOpen()).toBe(false)
    expect(calls.some((call) => call.url.includes('/metadata'))).toBe(false)
    expect(writes(calls)).toEqual([])
  })
})
