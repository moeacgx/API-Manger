import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import App from '@/App.vue'

// 受控 fetch + 真实 App：证明财务核对与流量历史只能在已登录外壳里按导航进入，
// 各自在进入时只读取自己的同源已授权目标，互不查询对方范围，也不预取详情/历史；
// 401 与主动退出会移除敏感视图数据，重新登录仍回到已登记的位置或默认页。
// 没有真实后端、浏览器或网络；服务端行为全部由下面的假服务给出。

interface User {
  id: number
  login: string
  role: string
}

interface Logged {
  method: string
  path: string
  headers: Headers
  credentials: RequestCredentials | undefined
}

type Mode = 'ok' | 'forbidden' | 'unavailable'

interface FakeServer {
  log: Logged[]
  /** 服务端当前是否存在有效会话。 */
  session: User | null
  financeMode: Mode
  trafficMode: Mode
  count: (method: string, prefix: string) => number
  handler: typeof fetch
}

const ADMIN: User = { id: 1, login: 'admin', role: 'administrator' }
const SECRET = 'correct horse battery staple'

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function financeChoice(selector: string) {
  return {
    selector,
    instance_label: '财务实例',
    group_label: 'group-fin',
    requested_model_label: `model-${selector}`,
    purpose: 'chat',
    billing_unit: 'million_tokens',
    currency: 'CNY',
    comparison_window: { start: 100, end: 200 },
  }
}

function makeServer(): FakeServer {
  const server: FakeServer = {
    log: [],
    session: null,
    financeMode: 'ok',
    trafficMode: 'ok',
    count(method, prefix) {
      return server.log.filter((entry) => entry.method === method && entry.path.startsWith(prefix)).length
    },
    handler: (async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input)
      const method = init?.method ?? 'GET'
      server.log.push({
        method,
        path,
        headers: new Headers(init?.headers),
        credentials: init?.credentials,
      })

      if (path === '/api/v1/health/ready') return json({ status: 'ready' })
      if (path === '/api/v1/auth/session') {
        return server.session ? json(server.session) : json({ status: 'unauthenticated' }, 401)
      }
      if (path === '/api/v1/auth/login' && method === 'POST') {
        const body = JSON.parse(String(init?.body)) as { login: string; password: string }
        if (body.login === ADMIN.login && body.password === SECRET) {
          server.session = ADMIN
          return json({ status: 'authenticated' })
        }
        return json({ status: 'unauthenticated' }, 401)
      }
      if (path === '/api/v1/auth/logout' && method === 'POST') {
        server.session = null
        return new Response(null, { status: 204 })
      }

      // 财务只读接口：只认同源会话；403 保留会话，503 可重试。
      if (path.startsWith('/api/v1/finance/targets')) {
        if (!server.session) return json({ error: { code: 'unauthenticated', message: 'x' } }, 401)
        if (server.financeMode === 'forbidden') return json({ error: { code: 'forbidden', message: 'x' } }, 403)
        if (server.financeMode === 'unavailable') {
          return json({ error: { code: 'disabled', message: 'x' } }, 503)
        }
        // 单目标详情：这些用例不应预取，返回 404 以便调用数一旦出现就暴露。
        if (path.startsWith('/api/v1/finance/targets/')) {
          return json({ error: { code: 'not_found', message: 'x' } }, 404)
        }
        return json({ items: [financeChoice('fin-1')], next_cursor: null })
      }
      if (path.startsWith('/api/v1/finance/home')) {
        if (!server.session) return json({ error: { code: 'unauthenticated', message: 'x' } }, 401)
        return json({ as_of: 1, items: [] })
      }

      // 流量历史页在手动选择后读取详情，报表页自动汇总。
      if (path.startsWith('/api/v1/traffic/targets')) {
        if (!server.session) return json({ error: { code: 'unauthenticated', message: 'x' } }, 401)
        if (server.trafficMode === 'forbidden') return json({ error: { code: 'forbidden', message: 'x' } }, 403)
        if (server.trafficMode === 'unavailable') {
          return json({ error: { code: 'traffic_history_disabled', message: 'x' } }, 503)
        }
        if (path.includes('/history')) {
          return json({ error: { code: 'not_found', message: 'x' } }, 404)
        }
        return json({
          items: [
            {
              target: 'traffic-1',
              instance: { id: '1', label: '流量实例' },
              group: 'group-tr',
              requested_model: 'traffic-model',
            },
          ],
          next: null,
        })
      }

      return json({ error: { code: 'not_found', message: 'x' } }, 404)
    }) as typeof fetch,
  }
  return server
}

let wrappers: VueWrapper[] = []
let server: FakeServer

async function settle() {
  for (let i = 0; i < 6; i++) await flushPromises()
}

async function mountApp() {
  const wrapper = mount(App, { attachTo: document.body })
  wrappers.push(wrapper)
  await settle()
  return wrapper
}

function buttonByText(text: string): HTMLButtonElement {
  const found = Array.from(document.body.querySelectorAll('button')).find(
    (button) => button.textContent?.trim() === text,
  )
  if (!found) throw new Error(`找不到按钮：${text}`)
  return found as HTMLButtonElement
}

function accountInput() {
  return document.querySelector<HTMLInputElement>('#login-account')!
}

function secretInput() {
  return document.querySelector<HTMLInputElement>('#login-secret')!
}

async function typeInto(input: HTMLInputElement, value: string) {
  input.value = value
  input.dispatchEvent(new Event('input', { bubbles: true }))
  await flushPromises()
}

async function submitLogin() {
  await typeInto(accountInput(), ADMIN.login)
  await typeInto(secretInput(), SECRET)
  document.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await settle()
}

async function loginAndOpenHistory() {
  await mountApp()
  await submitLogin()
  buttonByText('线上运营').click()
  await settle()
  expect(currentNav()).toBe('线上运营')
  expect(document.body.textContent).toContain('模型用量')
  expect(document.body.textContent).toContain('渠道表现')
  expect(server.count('GET', '/api/v1/finance/targets?limit=20')).toBe(2)
  expect(server.count('GET', '/api/v1/traffic/targets?limit=20')).toBe(2)
  for (const read of server.log.filter(entry => /^\/api\/v1\/(finance|traffic)\//.test(entry.path))) {
    expect(read.credentials).toBe('same-origin')
    expect(read.headers.has('authorization')).toBe(false)
  }
  // 以下逐项核对从流量历史开始的独立页面请求。
  server.log.splice(0, server.log.length)
  buttonByText('流量历史').click()
  await settle()
}

function currentNav(): string | null {
  return document.querySelector('[aria-current="page"]')?.textContent?.trim() ?? null
}

beforeEach(() => {
  document.body.innerHTML = ''
  server = makeServer()
  vi.stubGlobal('fetch', vi.fn(server.handler))
})

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  document.body.innerHTML = ''
})

describe('运营页在真实外壳中的导航与读取边界', () => {
  it('未登录访客不挂载运营页面，也不读取财务或流量接口', async () => {
    await mountApp()

    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(document.querySelector('nav[aria-label="主导航"]')).toBeNull()
    expect(document.body.textContent).not.toContain('选择已授权的登记目标')
    expect(document.body.textContent).not.toContain('没有采集或写入控件')
    expect(server.count('GET', '/api/v1/finance')).toBe(0)
    expect(server.count('GET', '/api/v1/traffic')).toBe(0)
  })

  it('登录后导航可进入两页，各自用同源客户端只读自己的授权目标且互不查询', async () => {
    await loginAndOpenHistory()

    // 进入流量历史时只读取目标列表；未显式选择前不读取任何历史。
    expect(currentNav()).toBe('流量历史')
    expect(document.body.textContent).toContain('没有采集或写入控件')
    expect(document.body.textContent).toContain('请求模型 traffic-model')
    const trafficReads = server.log.filter((entry) => entry.path.startsWith('/api/v1/traffic/targets'))
    expect(trafficReads).toHaveLength(1)
    expect(trafficReads[0]!.path).toBe('/api/v1/traffic/targets?limit=20')
    expect(trafficReads[0]!.credentials).toBe('same-origin')
    expect(trafficReads[0]!.headers.get('authorization')).toBeNull()
    expect(server.count('GET', '/api/v1/traffic/targets/traffic-1/history')).toBe(0)
    // 流量页从不读取财务范围。
    expect(server.count('GET', '/api/v1/finance')).toBe(0)

    const trafficBefore = server.count('GET', '/api/v1/traffic')
    buttonByText('财务核对').click()
    await settle()

    // 财务页：进入时只读取目标列表，不带 Authorization，不预取详情或首页。
    expect(currentNav()).toBe('财务核对')
    expect(document.body.textContent).toContain('成本与盈利核对')
    expect(document.body.textContent).toContain('model-fin-1')
    const financeReads = server.log.filter((entry) => entry.path.startsWith('/api/v1/finance/targets'))
    expect(financeReads).toHaveLength(1)
    expect(financeReads[0]!.path).toBe('/api/v1/finance/targets?limit=20')
    expect(financeReads[0]!.credentials).toBe('same-origin')
    expect(financeReads[0]!.headers.get('authorization')).toBeNull()
    expect(server.count('GET', '/api/v1/finance/home')).toBe(0)
    expect(server.count('GET', '/api/v1/finance/targets/fin-1')).toBe(0)
    // 财务页不追加读取流量范围。
    expect(server.count('GET', '/api/v1/traffic')).toBe(trafficBefore)
  })

  it('财务读取 401 会清除视图并结束会话，重新登录回到已登记的财务页', async () => {
    await loginAndOpenHistory()
    buttonByText('财务核对').click()
    await settle()
    expect(document.body.textContent).toContain('model-fin-1')

    // 下一次目标读取返回 401：旧会话失效，受保护外壳整体卸载。
    server.session = null
    buttonByText('刷新').click()
    await settle()

    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(document.querySelector('nav[aria-label="主导航"]')).toBeNull()
    expect(document.body.textContent).not.toContain('选择已授权的登记目标')
    expect(document.body.textContent).not.toContain('model-fin-1')

    await submitLogin()
    expect(currentNav()).toBe('财务核对')
    expect(document.body.textContent).toContain('model-fin-1')
    // 首次进入、被 401 拒绝的那次刷新、重新登录后的新会话各读取一次目标列表。
    expect(server.count('GET', '/api/v1/finance/targets')).toBe(3)
  })

  it('主动退出会清空流量视图并回到默认页，而不是上次的运营页', async () => {
    await loginAndOpenHistory()
    expect(document.body.textContent).toContain('请求模型 traffic-model')

    buttonByText('退出登录').click()
    await settle()

    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(document.body.textContent).not.toContain('没有采集或写入控件')
    expect(document.body.textContent).not.toContain('请求模型 traffic-model')

    await submitLogin()
    expect(currentNav()).toBe('首页')
    expect(document.body.textContent).not.toContain('没有采集或写入控件')
  })

  it('财务 503 只停在该页并可重试，不会当作退出登录', async () => {
    server.financeMode = 'unavailable'
    await loginAndOpenHistory()
    buttonByText('财务核对').click()
    await settle()

    expect(currentNav()).toBe('财务核对')
    expect(document.body.textContent).toContain('财务读取未开启或暂不可用')
    expect(document.querySelector('#login-account')).toBeNull()

    server.financeMode = 'ok'
    buttonByText('重试').click()
    await settle()

    expect(document.body.textContent).toContain('model-fin-1')
    expect(server.count('GET', '/api/v1/finance/targets')).toBe(2)
  })

  it('流量 403 保留会话并明确拒绝，不触发注销也不读取财务范围', async () => {
    server.trafficMode = 'forbidden'
    await loginAndOpenHistory()

    expect(currentNav()).toBe('流量历史')
    expect(document.body.textContent).toContain('没有读取这个目标的权限')
    expect(document.querySelector('#login-account')).toBeNull()
    expect(server.count('GET', '/api/v1/auth/logout')).toBe(0)
    expect(server.count('GET', '/api/v1/finance')).toBe(0)
    expect(server.count('GET', '/api/v1/traffic/targets/traffic-1/history')).toBe(0)
  })
})
