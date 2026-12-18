import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import App from '@/App.vue'
import { homePayload, json, line, linesPage } from '@/api/operations-fixtures'

// 受控 fetch + 真实 App：系统一览只在已登录外壳里按导航进入，汇总授权数据，
// 401 与退出会移除敏感视图数据，403 保留会话。
// 没有真实后端、浏览器或网络；服务端行为全部由下面的假服务给出。

interface Logged {
  method: string
  path: string
  headers: Headers
  credentials: RequestCredentials | undefined
}

const ADMIN = { id: 1, login: 'admin', role: 'administrator' }
const SECRET = 'correct horse battery staple'

let log: Logged[] = []
let session: typeof ADMIN | null = null
let homeStatus = 200
let wrappers: VueWrapper[] = []

function count(prefix: string): number {
  return log.filter((entry) => entry.path.startsWith(prefix)).length
}

const handler = (async (input: RequestInfo | URL, init?: RequestInit) => {
  const path = String(input)
  const method = init?.method ?? 'GET'
  log.push({ method, path, headers: new Headers(init?.headers), credentials: init?.credentials })

  if (path === '/api/v1/health/ready') return json({ status: 'ready' })
  if (path === '/api/v1/auth/session') {
    return session ? json(session) : json({ status: 'unauthenticated' }, 401)
  }
  if (path === '/api/v1/auth/login' && method === 'POST') {
    const body = JSON.parse(String(init?.body)) as { login: string }
    if (body.login === ADMIN.login) {
      session = ADMIN
      return json({ status: 'authenticated' })
    }
    return json({ status: 'unauthenticated' }, 401)
  }
  if (path === '/api/v1/auth/logout' && method === 'POST') {
    session = null
    return new Response(null, { status: 204 })
  }

  const protectedPrefixes = ['/api/v1/catalog', '/api/v1/operations', '/api/v1/finance', '/api/v1/traffic']
  if (protectedPrefixes.some((prefix) => path.startsWith(prefix)) && !session) {
    return json({ error: { code: 'unauthenticated', message: 'x' } }, 401)
  }
  if (path.startsWith('/api/v1/catalog/lines')) {
    return json(linesPage([line('codex', 'fixture-model'), line(null, 'orphan-model')]))
  }
  if (path.startsWith('/api/v1/operations/home')) {
    if (homeStatus !== 200) return json({ error: { code: 'x', message: 'x' } }, homeStatus)
    return json(homePayload())
  }
  if (path.startsWith('/api/v1/finance/targets')) return json({ items: [], next_cursor: null })
  return json({ error: { code: 'not_found', message: 'x' } }, 404)
}) as typeof fetch

async function settle() {
  for (let i = 0; i < 6; i++) await flushPromises()
}

async function mountApp() {
  const wrapper = mount(App, { attachTo: document.body })
  wrappers.push(wrapper)
  await settle()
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

async function submitLogin() {
  await typeInto('#login-account', ADMIN.login)
  await typeInto('#login-secret', SECRET)
  document.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await settle()
}

function currentNav(): string | null {
  return document.querySelector('[aria-current=page]')?.textContent?.trim() ?? null
}

async function openOperations() {
  buttonByText('首页').click()
  await settle()
}

async function pickScope() {
  document.querySelector<HTMLButtonElement>('button[data-model=fixture-model]')!.click()
  await settle()
}

function bodyText(): string {
  return document.body.textContent ?? ''
}

beforeEach(() => {
  document.body.innerHTML = ''
  log = []
  session = null
  homeStatus = 200
  vi.stubGlobal('fetch', vi.fn(handler))
})

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  document.body.innerHTML = ''
})

describe('系统一览在真实外壳中的导航与读取边界', () => {
  it('未登录访客不挂载系统一览，也不读取目录或运营接口', async () => {
    await mountApp()
    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(document.querySelector('nav[aria-label=主导航]')).toBeNull()
    expect(bodyText()).not.toContain('系统一览（只读）')
    expect(count('/api/v1/catalog')).toBe(0)
    expect(count('/api/v1/operations')).toBe(0)
  })

  it('登录后默认落点是首页；进入首页自动读取首个已授权范围', async () => {
    await mountApp()
    await submitLogin()
    // 首页就是默认落点：登录后直接读取自己的目录范围与系统一览数据。
    expect(currentNav()).toBe('首页')
    expect(document.querySelector('h1')?.textContent).toBe('系统一览')
    expect(currentNav()).toBe('首页')

    await openOperations()
    expect(currentNav()).toBe('首页')
    const reads = log.filter((entry) => entry.path.startsWith('/api/v1/catalog'))
    expect(reads.length).toBeGreaterThanOrEqual(1)
    expect(reads.map(read => read.path)).toContain('/api/v1/catalog/lines?sort=name&page=1&limit=100')
    expect(reads.some(read => read.path.startsWith('/api/v1/catalog/models?') && read.path.includes('limit=1'))).toBe(true)
    for (const read of reads) {
      expect(read.credentials).toBe('same-origin')
      expect(read.headers.get('authorization')).toBeNull()
    }
    expect(bodyText()).toContain('fixture-model')
    expect(bodyText()).not.toContain('orphan-model')

    // 只读取唯一的默认已授权范围，不遍历其它用途/模型组合。
    const homeReads = log.filter((entry) => entry.path.startsWith('/api/v1/operations'))
    expect(homeReads.length).toBeGreaterThanOrEqual(1)
    for (const read of homeReads) {
      expect(read.path).toBe('/api/v1/operations/home?category_key=codex&model_key=fixture-model')
      expect(read.credentials).toBe('same-origin')
      expect(read.headers.get('authorization')).toBeNull()
    }
    expect(document.querySelector('[data-testid=ops-pending]')).not.toBeNull()
    expect(bodyText()).toContain('待处理事项')
    expect(bodyText()).toContain('ready-job')
    expect(bodyText()).toContain('最近上新')
    expect(bodyText()).toContain('暂不可用')
    // 空目标列表无需继续读明细。
    expect(count('/api/v1/finance/targets?limit=20')).toBe(1)
    expect(count('/api/v1/traffic/targets?limit=20')).toBe(1)
    expect(count('/api/v1/traffic/targets/')).toBe(0)
    expect(count('/api/v1/finance/home')).toBe(0)
  })

  it('内部链接只回到已登记页面：财务核对只读自己的目标列表', async () => {
    await mountApp()
    await submitLogin()
    await openOperations()
    document.querySelector<HTMLButtonElement>('[data-testid=ops-open-finance]')!.click()
    await settle()
    expect(currentNav()).toBe('财务核对')
    expect(count('/api/v1/finance/targets')).toBe(2)
    expect(count('/api/v1/finance/home')).toBe(0)
    expect(count('/api/v1/traffic')).toBe(1)
  })

  it('首页读取 401 清除视图并回到登录，重新登录回到系统一览但不带旧数据', async () => {
    await mountApp()
    await submitLogin()
    await openOperations()
    expect(document.querySelector('[data-testid=ops-pending]')).not.toBeNull()
    expect(bodyText()).toContain('ready-job')

    session = null
    buttonByText('重新读取').click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(document.querySelector('nav[aria-label=主导航]')).toBeNull()
    expect(bodyText()).not.toContain('ready-job')
    expect(bodyText()).not.toContain('fixture-model')

    await submitLogin()
    expect(currentNav()).toBe('首页')
    // 重新登录后重新读取目录与默认范围：旧会话的待办不沿用。
    expect(count('/api/v1/catalog/lines')).toBe(2)
    expect(count('/api/v1/operations')).toBe(3)
  })

  it('主动退出清空运营数据并回到默认页，重新登录不读取旧范围', async () => {
    await mountApp()
    await submitLogin()
    await openOperations()

    buttonByText('退出登录').click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(bodyText()).not.toContain('ready-job')
    expect(bodyText()).not.toContain('fixture-model')

    await submitLogin()
    expect(currentNav()).toBe('首页')
    // 重新登录只读取默认首页（首页自身一次 + 重新激活后的一次），不重放退出前的范围与待办。
    expect(count('/api/v1/operations')).toBe(2)
  })

  it('首页 403 保留会话并明确拒绝，不触发退出', async () => {
    homeStatus = 403
    await mountApp()
    await submitLogin()
    await openOperations()
    expect(currentNav()).toBe('首页')
    expect(document.querySelector('[data-testid=ops-denied]')).not.toBeNull()
    // 待办在无授权/读取失败时显示“暂不可核对”，不等于没有待办。
    expect(document.querySelector('[data-testid=ops-pending]')).not.toBeNull()
    expect(bodyText()).toContain('暂不可核对待办')
    expect(document.querySelector('#login-account')).toBeNull()
    expect(count('/api/v1/auth/logout')).toBe(0)
    expect(bodyText()).toContain('fixture-model')
  })
})
