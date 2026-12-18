import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import App from '@/App.vue'
import { resolveLandingPage } from '@/lib/app-pages'

// 受控 fetch + 真实 App：覆盖首次查询、登录后读会话、目录与入库请求不带开发令牌、
// 401 清理、403 保持、503 重试、退出与旧响应，以及登录字段焦点。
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
  body: string | null
  credentials: RequestCredentials | undefined
}

const ADMIN: User = { id: 1, login: 'admin', role: 'administrator' }
const SECRET = 'correct horse battery staple'

function modelDirectory(name: string, path: string) {
  return json({
    items: [{ key: 'x', name, vendor: 'OpenAI', minimum: '0.2', sites: 1, groups: 1 }],
    vendors: [{ key: 'openai', name: 'OpenAI' }],
    total: 1, page: 1, limit: Number(new URL(path, 'http://localhost').searchParams.get('limit')),
  })
}

function json(body: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json', ...headers },
  })
}

function line(name: string) {
  return {
    id: `l-${name}`,
    model_key: `k-${name}`,
    model_name: name,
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
    group_name: 'Plus',
    category_key: 'codex',
    confirmed_tag_keys: [],
  }
}

interface Held {
  path: string
  release: (response: Response) => void
}

interface FakeServer {
  log: Logged[]
  held: Held[]
  /** 服务端当前是否存在有效会话。 */
  session: User | null
  sessionMode: 'normal' | '503'
  loginMode: 'normal' | '429' | '503' | 'network' | 'no_cookie'
  logoutMode: 'ok' | 'network' | '503'
  catalogMode: 'ok' | '403' | 'hold'
  lineName: string
  count: (method: string, prefix: string) => number
  handler: typeof fetch
}

function makeServer(): FakeServer {
  const log: Logged[] = []
  const held: Held[] = []
  const server: FakeServer = {
    log,
    held,
    session: null,
    sessionMode: 'normal',
    loginMode: 'normal',
    logoutMode: 'ok',
    catalogMode: 'ok',
    lineName: 'OLD-MODEL',
    count(method: string, prefix: string) {
      return log.filter((entry) => entry.method === method && entry.path.startsWith(prefix)).length
    },
    handler: (async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input)
      const method = init?.method ?? 'GET'
      log.push({
        method,
        path,
        headers: new Headers(init?.headers),
        body: typeof init?.body === 'string' ? init.body : null,
        credentials: init?.credentials,
      })

      if (path === '/api/v1/health/ready') return json({ status: 'ready' })
      if (path === '/api/v1/auth/session') {
        if (server.sessionMode === '503') return json({ status: 'unavailable' }, 503)
        return server.session ? json(server.session) : json({ status: 'unauthenticated' }, 401)
      }
      if (path === '/api/v1/auth/login' && method === 'POST') {
        const body = JSON.parse(String(init?.body)) as { login: string; password: string }
        if (server.loginMode === 'network') throw new TypeError('failed to fetch')
        if (server.loginMode === '429') return json({ status: 'try_later' }, 429, { 'Retry-After': '60' })
        if (server.loginMode === '503') return json({ status: 'unavailable' }, 503)
        if (body.login !== 'admin' || body.password !== SECRET) {
          return json({ status: 'unauthenticated' }, 401)
        }
        // no_cookie：登录被接受，但浏览器没有带上会话。
        if (server.loginMode !== 'no_cookie') server.session = ADMIN
        return json({ status: 'authenticated' })
      }
      if (path === '/api/v1/auth/logout' && method === 'POST') {
        if (server.logoutMode === 'network') throw new TypeError('failed to fetch')
        if (server.logoutMode === '503') return json({ status: 'unavailable' }, 503)
        server.session = null
        return new Response(null, { status: 204 })
      }

      // 受保护接口：只认会话，没有会话就是 401（这个假服务不接受任何 Bearer）。
      if (path.startsWith('/api/v1/catalog') || path.startsWith('/api/v1/intake')) {
        if (!server.session) return json({ error: { code: 'unauthenticated', message: 'x' } }, 401)
        if (server.catalogMode === '403') return json({ error: { code: 'forbidden', message: 'x' } }, 403)
        if (server.catalogMode === 'hold' && (path.startsWith('/api/v1/catalog/lines') || path.startsWith('/api/v1/catalog/models?'))) {
          return new Promise<Response>((resolve, reject) => {
            held.push({ path, release: resolve })
            init?.signal?.addEventListener('abort', () =>
              reject(new DOMException('aborted', 'AbortError')),
            )
          })
        }
        if (path.startsWith('/api/v1/catalog/tags')) return json({ items: [] })
        if (path.startsWith('/api/v1/catalog/models?')) return modelDirectory(server.lineName, path)
        if (path.startsWith('/api/v1/catalog/lines')) {
          return json({ items: [line(server.lineName)], total: 1, page: 1, limit: 25 })
        }
        if (path.startsWith('/api/v1/catalog/sites')) return json({ items: [], total: 0, page: 1, limit: 25 })
        if (path.startsWith('/api/v1/intake/rules')) return json({ items: [] })
        if (path.startsWith('/api/v1/intake/jobs')) return json({ items: [], total: 0, page: 1, limit: 25 })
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

function hasButton(text: string): boolean {
  return Array.from(document.body.querySelectorAll('button')).some(
    (button) => button.textContent?.trim() === text,
  )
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

async function submitLogin(login = 'admin', secret = SECRET) {
  await typeInto(accountInput(), login)
  await typeInto(secretInput(), secret)
  document.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await settle()
}

async function loginAndOpen(page?: string) {
  await mountApp()
  await submitLogin()
  if (page) {
    buttonByText(page).click()
    await settle()
  }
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

describe('首次查询与受保护页面门禁', () => {
  it('没有会话：显示登录入口，不请求任何目录或入库接口，账号框获得焦点', async () => {
    await mountApp()

    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(server.count('GET', '/api/v1/auth/session')).toBe(1)
    expect(server.count('GET', '/api/v1/catalog')).toBe(0)
    expect(server.count('GET', '/api/v1/intake')).toBe(0)
    expect(document.activeElement).toBe(accountInput())
    // 受保护外壳与导航都没有挂载。
    expect(document.querySelector('nav[aria-label="主导航"]')).toBeNull()
  })

  it('身份校验未完成时不挂载受保护页面；完成后才出现工作台', async () => {
    let answer!: (response: Response) => void
    vi.stubGlobal(
      'fetch',
      vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
        if (String(input) === '/api/v1/auth/session') {
          return new Promise<Response>((resolve) => {
            answer = resolve
          })
        }
        return server.handler(input, init)
      }),
    )
    server.session = ADMIN
    const wrapper = mount(App, { attachTo: document.body })
    wrappers.push(wrapper)
    await flushPromises()

    expect(document.body.textContent).toContain('正在确认登录状态')
    expect(document.querySelector('nav[aria-label="主导航"]')).toBeNull()
    expect(document.querySelector('form')).toBeNull()

    answer(json(ADMIN))
    await settle()
    expect(document.querySelector('nav[aria-label="主导航"]')).not.toBeNull()
    expect(document.body.textContent).toContain('admin')
  })

  it('503：既不显示登录也不显示工作台，提供重试；重试后进入登录入口', async () => {
    server.sessionMode = '503'
    await mountApp()

    expect(document.body.textContent).toContain('服务暂时不可用，无法确认登录状态')
    expect(document.querySelector('nav[aria-label="主导航"]')).toBeNull()
    expect(document.querySelector('form')).toBeNull()
    expect(server.count('GET', '/api/v1/catalog')).toBe(0)

    server.sessionMode = 'normal'
    buttonByText('重试').click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(server.count('GET', '/api/v1/auth/session')).toBe(2)
  })

  it('已有有效会话：直接进入工作台并读取服务端身份，不出现登录框', async () => {
    server.session = { id: 9, login: 'ops', role: 'reader' }
    await mountApp()

    expect(document.querySelector('form')).toBeNull()
    expect(document.body.textContent).toContain('ops')
    expect(document.body.textContent).toContain('只读')
  })

  it('健康页在登录前可见，且不请求任何受保护接口', async () => {
    await mountApp()

    buttonByText('查看服务运行状态').click()
    await settle()

    expect(document.querySelector('h1')?.textContent).toBe('服务运行状态')
    expect(document.body.textContent).toContain('已连接')
    expect(server.count('GET', '/api/v1/catalog')).toBe(0)
    expect(server.count('GET', '/api/v1/intake')).toBe(0)

    buttonByText('返回登录').click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
  })
})

describe('登录与正式会话', () => {
  it('提交后立即清空密码框；POST 到固定路径，随后重读会话，再用 cookie 取目录数据', async () => {
    await mountApp()
    await typeInto(accountInput(), 'admin')
    await typeInto(secretInput(), SECRET)

    document.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    // 下一次渲染（请求尚未完成）密码框就已清空。
    await nextTick()
    expect(secretInput().value).toBe('')
    await settle()

    const loginCall = server.log.find((entry) => entry.path === '/api/v1/auth/login')!
    expect(loginCall.method).toBe('POST')
    expect(JSON.parse(loginCall.body!)).toEqual({ login: 'admin', password: SECRET })
    expect(loginCall.path).not.toContain(SECRET)
    expect(loginCall.headers.has('Authorization')).toBe(false)

    // 登录之后又读了一次会话，工作台里的身份来自会话接口。
    const order = server.log.map((entry) => `${entry.method} ${entry.path}`)
    const loginAt = order.indexOf('POST /api/v1/auth/login')
    expect(order.slice(loginAt + 1)).toContain('GET /api/v1/auth/session')
    expect(document.body.textContent).toContain('admin')
    expect(document.body.textContent).toContain('管理员')
    // 界面上没有任何密码框残留。
    expect(document.querySelector('input[type=password]')).toBeNull()
    expect(document.body.textContent).not.toContain(SECRET)
  })

  it('登录后目录与入库请求只靠 cookie：同源、无 Authorization，页面上没有令牌输入', async () => {
    await loginAndOpen('渠道与分组')
    expect(document.body.textContent).toContain('OLD-MODEL')
    buttonByText('渠道入库').click()
    await settle()

    const protectedCalls = server.log.filter(
      (entry) => entry.path.startsWith('/api/v1/catalog') || entry.path.startsWith('/api/v1/intake'),
    )
    expect(protectedCalls.length).toBeGreaterThanOrEqual(4)
    expect(server.count('GET', '/api/v1/intake/rules')).toBe(1)
    for (const entry of protectedCalls) {
      expect(entry.headers.has('Authorization')).toBe(false)
      expect(entry.credentials).toBe('same-origin')
    }
    expect(document.body.textContent).not.toContain('访问令牌')
    expect(document.body.textContent).not.toContain('载入令牌')
    expect(document.querySelector('input[type=password]')).toBeNull()
  })

  it('登录成功但读不到会话：不进入工作台，提示登录未生效', async () => {
    server.loginMode = 'no_cookie'
    await mountApp()
    await submitLogin()

    expect(document.body.textContent).toContain('登录未生效')
    expect(document.querySelector('nav[aria-label="主导航"]')).toBeNull()
    expect(server.count('GET', '/api/v1/catalog')).toBe(0)
  })

  it('整个流程不写浏览器存储、不碰 cookie、不向控制台输出密码', async () => {
    const setItem = vi.spyOn(Storage.prototype, 'setItem')
    const cookieSet = vi.spyOn(document, 'cookie', 'set')
    const logs = [
      vi.spyOn(console, 'log'),
      vi.spyOn(console, 'info'),
      vi.spyOn(console, 'warn'),
      vi.spyOn(console, 'error'),
      vi.spyOn(console, 'debug'),
    ]

    await loginAndOpen('渠道与分组')
    buttonByText('退出登录').click()
    await settle()
    await submitLogin('admin', 'wrong-password')

    expect(setItem).not.toHaveBeenCalled()
    expect(cookieSet).not.toHaveBeenCalled()
    expect(localStorage.length).toBe(0)
    expect(sessionStorage.length).toBe(0)
    for (const spy of logs) {
      expect(JSON.stringify(spy.mock.calls)).not.toContain(SECRET)
      expect(JSON.stringify(spy.mock.calls)).not.toContain('wrong-password')
    }
  })
})

describe('登录失败与字段焦点', () => {
  it('凭据错误：回到密码框重输，密码已清空、账号保留，提示不泄露账号是否存在', async () => {
    await mountApp()
    await submitLogin('admin', 'wrong-password')

    expect(document.body.textContent).toContain('账号或密码不正确')
    expect(document.activeElement).toBe(secretInput())
    expect(secretInput().value).toBe('')
    expect(accountInput().value).toBe('admin')
    expect(secretInput().getAttribute('aria-invalid')).toBe('true')
    expect(secretInput().getAttribute('aria-describedby')).toBe('login-error')
    const alert = document.querySelector('#login-error')!
    expect(alert.getAttribute('role')).toBe('alert')
  })

  it.each([
    ['429', '尝试次数过多', '60 秒'],
    ['503', '服务暂时不可用', ''],
    ['network', '无法连接后端', ''],
  ] as const)('登录 %s：与凭据错误分开提示，焦点落到错误提示', async (mode, title, extra) => {
    server.loginMode = mode
    await mountApp()
    await submitLogin()

    const alert = document.querySelector<HTMLElement>('#login-error')!
    expect(alert.textContent).toContain(title)
    if (extra) expect(alert.textContent).toContain(extra)
    expect(alert.textContent).not.toContain('账号或密码不正确')
    expect(document.activeElement).toBe(alert)
    expect(secretInput().value).toBe('')
    expect(document.querySelector('nav[aria-label="主导航"]')).toBeNull()
  })

  it('字段为空：不发请求，焦点回到第一个空字段', async () => {
    await mountApp()
    await typeInto(accountInput(), 'admin')
    document.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle()

    expect(document.body.textContent).toContain('请输入密码')
    expect(document.activeElement).toBe(secretInput())
    expect(server.count('POST', '/api/v1/auth/login')).toBe(0)

    await typeInto(accountInput(), '')
    document.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle()
    expect(document.body.textContent).toContain('请输入账号')
    expect(document.activeElement).toBe(accountInput())
  })

  it('字段使用标准标签与自动填充属性，允许密码管理器和粘贴', async () => {
    await mountApp()

    const account = accountInput()
    const secret = secretInput()
    expect(document.querySelector('label[for="login-account"]')?.textContent).toBe('账号')
    expect(document.querySelector('label[for="login-secret"]')?.textContent).toBe('密码')
    expect(account.getAttribute('autocomplete')).toBe('username')
    expect(account.getAttribute('name')).toBe('username')
    expect(secret.getAttribute('autocomplete')).toBe('current-password')
    expect(secret.getAttribute('name')).toBe('password')
    expect(secret.getAttribute('type')).toBe('password')
    // 没有任何阻止粘贴的处理。
    for (const input of [account, secret]) {
      expect(input.getAttribute('onpaste')).toBeNull()
      const paste = new Event('paste', { bubbles: true, cancelable: true })
      input.dispatchEvent(paste)
      expect(paste.defaultPrevented).toBe(false)
    }
    const form = document.querySelector('form')!
    expect(form.getAttribute('method')).toBe('post')
  })

  it('Tab 顺序：账号 → 密码 → 显示密码 → 登录；显示密码可切换且提交后恢复隐藏', async () => {
    await mountApp()

    const focusable = Array.from(
      document.querySelectorAll<HTMLElement>('main input, main button, main a[href]'),
    ).map((el) => el.id || el.getAttribute('aria-label') || el.textContent?.trim())
    expect(focusable.slice(0, 4)).toEqual(['login-account', 'login-secret', '显示密码', '登录'])

    const toggle = document.querySelector<HTMLButtonElement>('button[aria-label="显示密码"]')!
    toggle.click()
    await flushPromises()
    expect(secretInput().getAttribute('type')).toBe('text')
    expect(document.querySelector('button[aria-label="隐藏密码"]')?.getAttribute('aria-pressed')).toBe('true')

    await submitLogin('admin', 'wrong-password')
    expect(secretInput().getAttribute('type')).toBe('password')
  })

  it('登录中重复提交只发一个请求', async () => {
    let answer!: (response: Response) => void
    vi.stubGlobal(
      'fetch',
      vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
        if (String(input) === '/api/v1/auth/login') {
          server.log.push({
            method: 'POST',
            path: String(input),
            headers: new Headers(),
            body: null,
            credentials: init?.credentials,
          })
          return new Promise<Response>((resolve) => {
            answer = resolve
          })
        }
        return server.handler(input, init)
      }),
    )
    await mountApp()
    await typeInto(accountInput(), 'admin')
    await typeInto(secretInput(), SECRET)
    const form = document.querySelector('form')!
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle()
    await typeInto(secretInput(), SECRET)
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle()

    expect(server.count('POST', '/api/v1/auth/login')).toBe(1)
    expect(document.querySelector('button[type=submit]')?.getAttribute('aria-disabled')).toBe('true')
    answer(json({ status: 'unauthenticated' }, 401))
    await settle()
  })
})

describe('401 清理与 403 保持', () => {
  it('401：取消在途请求、清掉旧数据并返回登录；重新登录后回到原页面并重新取数据', async () => {
    await loginAndOpen('渠道与分组')
    expect(document.body.textContent).toContain('OLD-MODEL')
    const modelsBefore = server.count('GET', '/api/v1/catalog/models?')

    // 服务端撤销了会话；下一次受保护请求得到 401。
    server.session = null
    server.lineName = 'NEW-MODEL'
    const tab = Array.from(document.querySelectorAll<HTMLElement>('[role=tab]')).find(
      (el) => el.textContent?.trim() === '已收录站点',
    )!
    tab.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, button: 0 }))
    await settle()

    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(document.body.textContent).toContain('登录已失效')
    // 旧会话的数据一个字也不留在页面上。
    expect(document.body.textContent).not.toContain('OLD-MODEL')
    expect(document.querySelector('nav[aria-label="主导航"]')).toBeNull()
    expect(document.querySelector('table')).toBeNull()
    expect(server.count('GET', '/api/v1/catalog/models?')).toBe(modelsBefore)

    await submitLogin()
    // 回到失效前所在的已登记页面，并且是新会话重新取数据。
    expect(document.querySelector('nav[aria-label="主导航"]')).not.toBeNull()
    expect(document.querySelector('[aria-current="page"]')?.textContent?.trim()).toBe('渠道与分组')
    expect(server.count('GET', '/api/v1/catalog/models?')).toBeGreaterThan(modelsBefore)
    expect(document.body.textContent).toContain('NEW-MODEL')
    expect(document.body.textContent).not.toContain('OLD-MODEL')
  })

  it('入库页的 401 同样返回登录，不显示空规则表', async () => {
    await mountApp()
    await submitLogin()
    server.session = null
    buttonByText('渠道入库').click()
    await settle()

    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(document.body.textContent).toContain('登录已失效')
    expect(document.body.textContent).not.toContain('还没有规则')
  })

  it('403：保留会话，显示权限不足，不返回登录，也不重读会话', async () => {
    await mountApp()
    await submitLogin()
    const sessionReads = server.count('GET', '/api/v1/auth/session')
    server.catalogMode = '403'

    buttonByText('渠道与分组').click()
    await settle()

    expect(document.body.textContent).toContain('没有执行这个操作的权限')
    expect(document.querySelector('h1')?.textContent).toBe('渠道与分组')
    expect(document.querySelector('nav[aria-label="主导航"]')).not.toBeNull()
    expect(hasButton('退出登录')).toBe(true)
    expect(document.body.textContent).not.toContain('登录已失效')
    expect(server.count('GET', '/api/v1/auth/session')).toBe(sessionReads)
    // 403 不提供无意义的重试。
    expect(hasButton('重试')).toBe(false)
  })

  it('浏览器展示的角色不改变授权：只读角色仍照常向服务端发起请求，由服务端判定', async () => {
    server.session = { id: 3, login: 'viewer', role: 'reader' }
    await mountApp()
    buttonByText('渠道入库').click()
    await settle()

    // 页面没有因为角色而在本地隐藏或放行任何操作；请求照常发出，由服务端回应。
    expect(server.count('GET', '/api/v1/intake/rules')).toBe(1)
    expect(buttonByText('新建规则').disabled).toBe(false)
  })
})

describe('退出与旧响应', () => {
  it('退出成功：回到登录入口并说明服务端已确认，受保护页面卸载', async () => {
    await loginAndOpen('渠道与分组')
    buttonByText('退出登录').click()
    await settle()

    expect(server.count('POST', '/api/v1/auth/logout')).toBe(1)
    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(document.body.textContent).toContain('已退出登录，服务端已确认清除会话')
    expect(document.body.textContent).not.toContain('OLD-MODEL')
    expect(document.querySelector('nav[aria-label="主导航"]')).toBeNull()
    expect(document.activeElement).toBe(accountInput())
  })

  it('退出的网络失败：明确说服务端退出未确认、可重试，绝不显示已退出；重试成功后才登出', async () => {
    await loginAndOpen('渠道与分组')
    server.logoutMode = 'network'
    buttonByText('退出登录').click()
    await settle()

    const text = document.body.textContent ?? ''
    expect(text).toContain('服务端退出未确认')
    expect(text).toContain('可以重试退出')
    expect(text).not.toContain('已退出登录')
    expect(text).not.toContain('OLD-MODEL')
    expect(document.querySelector('nav[aria-label="主导航"]')).toBeNull()
    expect(document.querySelector('form')).toBeNull()

    server.logoutMode = 'ok'
    buttonByText('重试退出').click()
    await settle()
    expect(server.count('POST', '/api/v1/auth/logout')).toBe(2)
    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(document.body.textContent).toContain('已退出登录')
  })

  it('退出未确认后重新检查：会话仍有效就回到工作台并重新取数据', async () => {
    await loginAndOpen('渠道与分组')
    const before = server.count('GET', '/api/v1/catalog/models?')
    server.logoutMode = '503'
    buttonByText('退出登录').click()
    await settle()
    expect(document.body.textContent).toContain('服务端退出未确认')

    buttonByText('重新检查登录状态').click()
    await settle()

    expect(document.querySelector('nav[aria-label="主导航"]')).not.toBeNull()
    expect(server.count('GET', '/api/v1/catalog/models?')).toBeGreaterThan(before)
  })

  it('退出后迟来的旧响应不会写入页面，新会话看到的是新数据', async () => {
    server.catalogMode = 'hold'
    await mountApp()
    await submitLogin()
    // 首页也会读取模型总数；这里只盯进入“渠道与分组”时挂起的那一次。
    const heldBefore = server.held.length
    buttonByText('渠道与分组').click()
    await settle()
    expect(server.held).toHaveLength(heldBefore + 1)
    expect(document.body.textContent).toContain('正在读取模型')

    buttonByText('退出登录').click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')

    // 旧会话的响应现在才到达（即使 fetch 没有响应取消）。
    server.held[heldBefore]!.release(modelDirectory('STALE-MODEL', server.held[heldBefore]!.path))
    await settle()
    expect(document.body.textContent).not.toContain('STALE-MODEL')

    server.catalogMode = 'ok'
    server.lineName = 'FRESH-MODEL'
    await submitLogin()
    buttonByText('渠道与分组').click()
    await settle()
    expect(document.body.textContent).toContain('FRESH-MODEL')
    expect(document.body.textContent).not.toContain('STALE-MODEL')
  })

  it('退出时在途的旧 401 不会让刚登录的新会话掉线', async () => {
    server.catalogMode = 'hold'
    await mountApp()
    await submitLogin()
    buttonByText('渠道与分组').click()
    await settle()
    const stale = server.held.at(-1)!
    buttonByText('退出登录').click()
    await settle()

    server.catalogMode = 'ok'
    await submitLogin()
    expect(document.querySelector('nav[aria-label="主导航"]')).not.toBeNull()

    stale!.release(json({ error: { code: 'unauthenticated', message: 'old' } }, 401))
    await settle()

    expect(document.querySelector('nav[aria-label="主导航"]')).not.toBeNull()
    expect(document.body.textContent).not.toContain('登录已失效')
  })
})

describe('登录后的跳转目标', () => {
  it('只允许已登记的内部页面；URL、路径或未知值一律回到默认页', () => {
    expect(resolveLandingPage('catalog')).toBe('catalog')
    expect(resolveLandingPage('intake')).toBe('intake')
    expect(resolveLandingPage('channels')).toBe('channels')
    expect(resolveLandingPage('readiness')).toBe('readiness')
    for (const bad of [
      'https://evil.example/',
      '//evil.example',
      '/api/v1/catalog',
      'javascript:alert(1)',
      '../intake',
      '',
      null,
      undefined,
      42,
      { id: 'catalog' },
    ]) {
      expect(resolveLandingPage(bad)).toBe('operations')
    }
  })

  it('页面地址里的跳转参数不会被使用', async () => {
    window.history.replaceState(null, '', '/?next=https://evil.example/&redirect=/intake#/intake')
    try {
      await mountApp()
      await submitLogin()
      expect(window.location.href).not.toContain('evil.example/api')
      expect(document.querySelector('[aria-current="page"]')?.textContent?.trim()).toBe('首页')
      expect(server.log.every((entry) => !entry.path.includes('evil'))).toBe(true)
    } finally {
      window.history.replaceState(null, '', '/')
    }
  })
})
