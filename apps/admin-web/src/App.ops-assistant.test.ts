import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import App from '@/App.vue'
import { SEL_A, consultation, json, targetsPage } from '@/api/consultation-fixtures'

// 受控 fetch + 真实 App：运营助手只在已登录外壳里按导航进入；进入只读目标列表，选择并提问后才发咨询；
// 401 与退出清除问答并回到登录；403 保留会话；离开页面清除问答。没有真实后端、浏览器或网络。

interface Logged {
  method: string
  path: string
  headers: Headers
  credentials: RequestCredentials | undefined
  body: string | null
}

const ADMIN = { id: 1, login: 'admin', role: 'administrator' }
const EXPLAIN = '已核实的目录试测观察到可用结果'

let log: Logged[] = []
let session: typeof ADMIN | null = null
let consultStatus = 200
let wrappers: VueWrapper[] = []

const count = (prefix: string) => log.filter((entry) => entry.path.startsWith(prefix)).length

const handler = (async (input: RequestInfo | URL, init?: RequestInit) => {
  const path = String(input)
  const method = init?.method ?? 'GET'
  log.push({ method, path, headers: new Headers(init?.headers), credentials: init?.credentials, body: init?.body === undefined ? null : String(init.body) })
  if (path === '/api/v1/health/ready') return json({ status: 'ready' })
  if (path === '/api/v1/auth/session') return session ? json(session) : json({ status: 'unauthenticated' }, 401)
  if (path === '/api/v1/auth/login' && method === 'POST') {
    session = ADMIN
    return json({ status: 'authenticated' })
  }
  if (path === '/api/v1/auth/logout' && method === 'POST') {
    session = null
    return new Response(null, { status: 204 })
  }
  if (path.startsWith('/api/v1/ops/') && !session) return json({ error: { code: 'unauthenticated', message: 'x' } }, 401)
  if (path.startsWith('/api/v1/ops/targets')) return json(targetsPage([SEL_A]))
  // 对话旁的“操作预览”会读取已有审批资格任务；这里没有候选，页面应显示真实空状态。
  if (path === '/api/v1/ops/agent/candidates') return json({ items: [], truncated: false })
  if (path === '/api/v1/ops/consultation' && method === 'POST') {
    if (consultStatus !== 200) return json({ error: { code: 'x', message: 'x' } }, consultStatus)
    return json(consultation(SEL_A, 4))
  }
  return json({ error: { code: 'not_found', message: 'x' } }, 404)
}) as typeof fetch

async function settle() {
  for (let i = 0; i < 6; i++) await flushPromises()
}
const bodyText = () => document.body.textContent ?? ''
const currentNav = () => document.querySelector('[aria-current=page]')?.textContent?.trim() ?? null
function buttonByText(label: string): HTMLButtonElement {
  const found = Array.from(document.body.querySelectorAll('button')).find((b) => b.textContent?.trim() === label)
  if (!found) throw new Error(`找不到按钮：${label}`)
  return found as HTMLButtonElement
}
async function typeInto(selector: string, value: string) {
  const input = document.querySelector<HTMLInputElement | HTMLTextAreaElement>(selector)!
  input.value = value
  input.dispatchEvent(new Event('input', { bubbles: true }))
  await flushPromises()
}
async function login() {
  await typeInto('#login-account', ADMIN.login)
  await typeInto('#login-secret', 'correct horse battery staple')
  document.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await settle()
}
async function openAssistant() {
  // 运营助手是顶栏一级入口，不再经过线上运营次导航。
  buttonByText('运营助手').click()
  await settle()
}
async function sendDraft() {
  document.querySelector('[data-testid=assistant-composer]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await settle()
}
async function openPicker() {
  document.querySelector<HTMLButtonElement>('[data-testid=assistant-target-button]')!.click()
  await settle()
}
async function pickAndAsk() {
  await openPicker()
  document.querySelector<HTMLButtonElement>(`button[data-selector="${SEL_A}"]`)!.click()
  await settle()
  await typeInto('#assistant-question', '最近的试测质量如何？')
  await sendDraft()
}
async function start() {
  wrappers.push(mount(App, { attachTo: document.body }))
  await settle()
  await login()
}

beforeEach(() => {
  document.body.innerHTML = ''
  log = []
  session = null
  consultStatus = 200
  vi.stubGlobal('fetch', vi.fn(handler))
})
afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  document.body.innerHTML = ''
})

describe('运营助手在真实外壳中的导航与读取边界', () => {
  it('未登录不挂载也不读取；登录后默认落在首页，进入只读目标列表，提问才发咨询', async () => {
    wrappers.push(mount(App, { attachTo: document.body }))
    await settle()
    expect(document.querySelector('nav[aria-label=主导航]')).toBeNull()
    expect(count('/api/v1/ops')).toBe(0)
    await login()
    expect(currentNav()).toBe('首页')
    expect(count('/api/v1/ops')).toBe(0)
    const homeFinanceReads = count('/api/v1/finance')
    await openAssistant()
    expect(currentNav()).toBe('运营助手')
    const reads = log.filter((e) => e.path.startsWith('/api/v1/ops')).map((e) => e.path)
    expect(reads).toContain('/api/v1/ops/targets?limit=10')
    // 进入只有聊天；历史、知识库、设置与操作预览是右上角工具，未打开不预取。
    expect(count('/api/v1/ops/agent/candidates')).toBe(0)
    expect(count('/api/v1/ops/agent/runs')).toBe(0)
    expect(count('/api/v1/ops/agent/settings')).toBe(0)
    expect(count('/api/v1/ops/knowledge')).toBe(0)
    expect(bodyText()).toContain('开始与运营助手对话')
    expect(document.querySelector('#assistant-question')).not.toBeNull()
    expect(bodyText()).not.toContain(SEL_A)
    expect(count('/api/v1/ops/consultation')).toBe(0)
    await pickAndAsk()
    const posts = log.filter((e) => e.method === 'POST' && e.path === '/api/v1/ops/consultation')
    expect(posts).toHaveLength(1)
    expect(JSON.parse(posts[0]!.body!)).toEqual({ selector: SEL_A, question: '最近的试测质量如何？', business_version: 4 })
    expect(posts[0]!.credentials).toBe('same-origin')
    expect(posts[0]!.headers.get('authorization')).toBeNull()
    expect(bodyText()).toContain(EXPLAIN)
    // 首页会读取财务概览，进入助手并提问不得增加财务请求。
    expect(count('/api/v1/finance')).toBe(homeFinanceReads)
    expect(count('/api/v1/traffic/targets/traffic-1/history')).toBe(0)
  })

  it('右上角工具按需打开：操作预览才读取已有待确认任务，关闭后回到原聊天且问答仍在', async () => {
    await start()
    await openAssistant()
    await pickAndAsk()
    expect(count('/api/v1/ops/agent/candidates')).toBe(0)
    await typeInto('#assistant-question', '未发送的草稿')
    document.querySelector<HTMLButtonElement>('[data-testid=agent-tool-actions]')!.click()
    await settle()
    expect(count('/api/v1/ops/agent/candidates')).toBe(1)
    expect(bodyText()).toContain('当前没有已通过试测、仍待确认的任务')
    expect(count('/api/v1/ops/agent/runs')).toBe(0)
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await settle()
    expect(document.querySelector('[data-testid=agent-action-panel]')).toBeNull()
    expect(bodyText()).toContain(EXPLAIN)
    expect(document.querySelector<HTMLTextAreaElement>('#assistant-question')!.value).toBe('未发送的草稿')
    expect(log.filter((e) => e.method !== 'GET' && e.path.startsWith('/api/v1/ops/agent'))).toHaveLength(0)
  })

  it('提问收到 401：清除问答并回到登录，重新登录不带旧答案', async () => {
    await start()
    await openAssistant()
    await pickAndAsk()
    expect(bodyText()).toContain(EXPLAIN)
    session = null
    await typeInto('#assistant-question', '再问一次')
    await sendDraft()
    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(bodyText()).not.toContain(EXPLAIN)
    expect(bodyText()).not.toContain(SEL_A)
    await login()
    expect(currentNav()).toBe('运营助手')
    expect(bodyText()).not.toContain(EXPLAIN)
    expect(bodyText()).toContain('开始与运营助手对话')
  })

  it('主动退出清除问答并回到默认页，重新登录不读取旧目标', async () => {
    await start()
    await openAssistant()
    await pickAndAsk()
    buttonByText('退出登录').click()
    await settle()
    expect(bodyText()).not.toContain(EXPLAIN)
    expect(bodyText()).not.toContain(SEL_A)
    await login()
    expect(currentNav()).toBe('首页')
    expect(count('/api/v1/ops/consultation')).toBe(1)
  })

  it('403 保留会话，清除目标与答复；409 提示重选并只重读目标列表', async () => {
    await start()
    await openAssistant()
    consultStatus = 403
    await pickAndAsk()
    expect(currentNav()).toBe('运营助手')
    expect(document.querySelector('[data-testid=assistant-denied]')).not.toBeNull()
    expect(document.querySelector('#login-account')).toBeNull()
    expect(count('/api/v1/auth/logout')).toBe(0)
    expect(bodyText()).not.toContain(SEL_A)
    consultStatus = 409
    await openPicker()
    buttonByText('重新读取目标').click()
    await settle()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await settle()
    expect(document.querySelector('[data-testid=assistant-target-dialog]')).toBeNull()
    await pickAndAsk()
    expect(document.querySelector('[data-testid=assistant-reselect]')).not.toBeNull()
    expect(count('/api/v1/ops/targets')).toBe(3)
    expect(count('/api/v1/ops/consultation')).toBe(2)
  })

  it('离开页面清除问答，回来后重新读取目标且不自动提问', async () => {
    await start()
    await openAssistant()
    await pickAndAsk()
    buttonByText('首页').click()
    await settle()
    expect(currentNav()).toBe('首页')
    expect(bodyText()).not.toContain(EXPLAIN)
    await openAssistant()
    expect(bodyText()).not.toContain(EXPLAIN)
    expect(bodyText()).toContain('开始与运营助手对话')
    expect(count('/api/v1/ops/targets')).toBe(2)
    expect(count('/api/v1/ops/consultation')).toBe(1)
  })
})
