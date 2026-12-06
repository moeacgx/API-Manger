import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'
import App from '@/App.vue'
import { json } from '@/api/operations-fixtures'

// 模型测试证据卡片 → 渠道管理的应用接线：
// 同源内部导航、精确 siteId、一次性意图；编辑只走现有资料编辑器并按服务端角色授权；
// 无权限只读；撤销、换会话、非法 ID 都不会误开别的渠道或编辑。没有真实后端、浏览器或网络。
// 卡片本身由并行工位交付，这里用桩组件按其约定的 open-channel 事件驱动 App。

const qualityProps: Array<Record<string, unknown>> = []

vi.mock('@/components/quality/QualityPage.vue', () => ({
  default: defineComponent({
    name: 'QualityPage',
    props: { userId: { type: [Number, String], default: null }, role: { type: String, default: null } },
    emits: ['open-channel'],
    setup(props, { emit }) {
      return () => {
        qualityProps.push({ userId: props.userId, role: props.role })
        return h('section', { 'data-testid': 'quality-stub' }, [
          h('button', { 'data-testid': 'go-groups', onClick: () => emit('open-channel', { siteId: 's1', intent: 'groups' }) }, 'groups'),
          h('button', { 'data-testid': 'go-edit', onClick: () => emit('open-channel', { siteId: 's1', intent: 'edit' }) }, 'edit'),
          h('button', { 'data-testid': 'go-edit-s2', onClick: () => emit('open-channel', { siteId: 's2', intent: 'edit' }) }, 'edit2'),
          h('button', { 'data-testid': 'go-name', onClick: () => emit('open-channel', { siteId: '第一站 Dragon', intent: 'groups' }) }, 'name'),
          h('button', { 'data-testid': 'go-bad-intent', onClick: () => emit('open-channel', { siteId: 's1', intent: 'delete' }) }, 'bad'),
        ])
      }
    },
  }),
}))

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

const SECRET = 'correct horse battery staple'
let user = { id: 42, login: 'admin', role: 'administrator' }
let session: typeof user | null = null
let gates: Record<string, Gate> = {}
let paths: Array<{ path: string; method: string }> = []
let wrappers: VueWrapper[] = []

function site(id: string, name: string) {
  return {
    id,
    name,
    entry_url: `https://${id}.example.com`,
    collection_state: 'collected',
    authorization_state: 'unconfigured',
    group_count: 1,
  }
}
function siteDetail(id: string, name: string) {
  return {
    site: site(id, name),
    groups: [
      {
        id: `${id}-g`,
        name: `${name} 分组`,
        description: '',
        category_key: 'codex',
        confirmed_tag_keys: [],
        suggested_tag_keys: [],
        version: 1,
        lines: [],
      },
    ],
    sources: [],
  }
}

const handler = (async (input: RequestInfo | URL, init?: RequestInit) => {
  const path = String(input)
  const method = init?.method ?? 'GET'
  paths.push({ path, method })
  for (const [pattern, held] of Object.entries(gates)) {
    if (new RegExp(pattern).test(path)) await held.promise
  }

  if (path === '/api/v1/health/ready') return json({ status: 'ready' })
  if (path === '/api/v1/auth/session') {
    return session ? json(session) : json({ status: 'unauthenticated' }, 401)
  }
  if (path === '/api/v1/auth/login' && method === 'POST') {
    session = user
    return json({ status: 'authenticated' })
  }
  if (path === '/api/v1/auth/logout' && method === 'POST') {
    session = null
    return new Response(null, { status: 204 })
  }
  const metadata = /\/sites\/(s[12])\/metadata/.exec(path)
  if (metadata) {
    return json({ id: metadata[1], kind: 'site', version: 3, display_name: '站点', icon_mode: 'automatic' })
  }
  if (path.includes('/taxonomy')) {
    return json({
      policy: { version: 1, template: '', rules: [] },
      public_variables: [],
      own_variable: '',
      provider: 'deterministic_fixture',
      schema: 'v1',
    })
  }
  if (path.includes('/discovery/sources')) return json({ providers: [], sources: [] })
  if (/\/sites\/s[12]\/sources/.test(path)) {
    return json({ items: [], total: 0, limit: 10, cursor: null, watermark: 0 })
  }
  if (/\/catalog\/sites\/s1$/.test(path)) return json(siteDetail('s1', '第一站'))
  if (/\/catalog\/sites\/s2$/.test(path)) return json(siteDetail('s2', '第二站'))
  if (path.includes('/catalog/sites?')) {
    return json({ items: [site('s1', '第一站'), site('s2', '第二站')], total: 2, page: 1, limit: 25 })
  }
  if (path.includes('/catalog/tags')) return json({ items: [] })
  if (path.startsWith('/api/v1/catalog')) return json({ items: [], total: 0, page: 1, limit: 25 })
  if (path.startsWith('/api/v1/operations') || path.startsWith('/api/v1/finance')) {
    return json({ items: [], next_cursor: null })
  }
  return json({ error: { code: 'not_found', message: 'x' } }, 404)
}) as typeof fetch

async function settle() {
  for (let i = 0; i < 8; i++) await flushPromises()
}

function nav(label: string): HTMLButtonElement {
  const found = Array.from(document.body.querySelectorAll('nav[aria-label=主导航] button')).find(
    (button) => button.textContent?.trim() === label,
  )
  if (!found) throw new Error(`找不到导航：${label}`)
  return found as HTMLButtonElement
}
function currentNav(): string | null {
  return document.querySelector('[aria-current=page]')?.textContent?.trim() ?? null
}
function press(testId: string) {
  document.querySelector<HTMLButtonElement>(`[data-testid=${testId}]`)!.click()
}
function buttonByText(text: string): HTMLButtonElement {
  const found = Array.from(document.body.querySelectorAll('button')).find(
    (button) => button.textContent?.trim() === text,
  )
  if (!found) throw new Error(`找不到按钮：${text}`)
  return found as HTMLButtonElement
}
async function typeInto(selector: string, value: string) {
  const input = document.querySelector<HTMLInputElement>(selector)!
  input.value = value
  input.dispatchEvent(new Event('input', { bubbles: true }))
  await flushPromises()
}
async function signIn() {
  await typeInto('#login-account', user.login)
  await typeInto('#login-secret', SECRET)
  document.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await settle()
}
async function openQuality() {
  const wrapper = mount(App, { attachTo: document.body })
  wrappers.push(wrapper)
  await settle()
  await signIn()
  nav('模型测试').click()
  await settle()
  expect(currentNav()).toBe('模型测试')
}

const siteReads = (id: string) => paths.filter((entry) => new RegExp(`/catalog/sites/${id}$`).test(entry.path)).length
const metadataReads = () => paths.filter((entry) => entry.path.includes('/metadata')).length
const writes = () => paths.filter((entry) => entry.method !== 'GET' && !entry.path.includes('/auth/'))
const editorOpen = () => document.getElementById('metadata-name') !== null

beforeEach(() => {
  document.body.innerHTML = ''
  paths = []
  gates = {}
  session = null
  user = { id: 42, login: 'admin', role: 'administrator' }
  qualityProps.length = 0
  Element.prototype.scrollIntoView = () => {}
  vi.stubGlobal('fetch', vi.fn(handler))
})

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
  delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView
})

describe('模型测试 → 渠道管理 的应用接线', () => {
  it('把会话用户 ID 与角色交给模型测试页', async () => {
    await openQuality()
    expect(qualityProps.at(-1)).toEqual({ userId: 42, role: 'administrator' })
  })

  it('查看分组：同源导航到渠道管理，按精确 siteId 打开站点抽屉，不开编辑、不写入', async () => {
    await openQuality()
    press('go-groups')
    await settle()

    expect(currentNav()).toBe('渠道管理')
    expect(document.querySelector('h1')?.textContent).toBe('渠道管理')
    expect(siteReads('s1')).toBe(1)
    expect(siteReads('s2')).toBe(0)
    expect(document.body.textContent).toContain('第一站 分组')
    expect(editorOpen()).toBe(false)
    expect(writes()).toEqual([])
    expect(location.pathname + location.search + location.hash).toBe('/')
  })

  it('编辑渠道（管理员）：经现有资料编辑器打开该站点，只读取、不写入', async () => {
    await openQuality()
    press('go-edit')
    await settle()
    await vi.waitFor(() => expect(editorOpen()).toBe(true))

    expect(currentNav()).toBe('渠道管理')
    expect(paths.some((entry) => /\/sites\/s1\/metadata/.test(entry.path))).toBe(true)
    expect(writes()).toEqual([])
  })

  it('编辑渠道（非管理员）：只读打开抽屉，没有编辑器也没有资料请求', async () => {
    user = { id: 7, login: 'reader', role: 'operator' }
    await openQuality()
    press('go-edit')
    await settle()

    expect(currentNav()).toBe('渠道管理')
    expect(siteReads('s1')).toBe(1)
    expect(document.body.textContent).toContain('第一站 分组')
    expect(editorOpen()).toBe(false)
    expect(metadataReads()).toBe(0)
    expect(writes()).toEqual([])
  })

  it('站点名或未知意图不是有效目标：不导航、不读取任何站点', async () => {
    await openQuality()
    press('go-name')
    await settle()
    press('go-bad-intent')
    await settle()

    expect(currentNav()).toBe('模型测试')
    expect(siteReads('s1')).toBe(0)
    expect(paths.some((entry) => /\/catalog\/sites\/[^?]/.test(entry.path))).toBe(false)
  })

  it('离开后再进入渠道管理不会重放旧意图', async () => {
    await openQuality()
    press('go-groups')
    await settle()
    expect(siteReads('s1')).toBe(1)

    // 关闭抽屉，离开，再从导航进入：意图已作废，不再自动打开。
    document.querySelector<HTMLButtonElement>('[data-slot="dialog-content"] button[aria-label="关闭"]')?.click()
    await settle()
    nav('模型测试').click()
    await settle()
    nav('渠道管理').click()
    await settle()

    expect(currentNav()).toBe('渠道管理')
    expect(siteReads('s1')).toBe(1)
    expect(editorOpen()).toBe(false)
  })

  it('请求晚到：站点 1 的编辑意图被站点 2 取代后，站点 1 的迟到详情不会打开它的编辑', async () => {
    const held = gate()
    gates = { '/catalog/sites/s1$': held }
    await openQuality()
    press('go-edit')
    await settle()
    expect(currentNav()).toBe('渠道管理')

    nav('模型测试').click()
    await settle()
    press('go-edit-s2')
    await settle()
    held.open()
    await settle()
    await vi.waitFor(() => expect(editorOpen()).toBe(true))

    // 打开的是站点 2 的编辑器，站点 1 从未被编辑。
    expect(paths.some((entry) => /\/sites\/s2\/metadata/.test(entry.path))).toBe(true)
    expect(paths.some((entry) => /\/sites\/s1\/metadata/.test(entry.path))).toBe(false)
    expect(writes()).toEqual([])
  })

  it('会话切换：退出后重新登录，旧的编辑意图不会在新会话里打开', async () => {
    const detailGate = gate()
    gates = { '/catalog/sites/s1$': detailGate }
    await openQuality()
    press('go-edit')
    await settle()

    buttonByText('退出登录').click()
    await settle()
    await signIn()
    detailGate.open()
    await settle()

    expect(editorOpen()).toBe(false)
    expect(currentNav()).toBe('首页')
    expect(metadataReads()).toBe(0)
    expect(writes()).toEqual([])
  })
})
