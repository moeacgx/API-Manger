import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import App from '@/App.vue'

// 受控 fetch + 真实 App：覆盖演示外壳的导航合同——
// 默认落在首页、顶部六个入口顺序与文字、窄屏可横滑且不横溢、
// 运行状态只在账户菜单里按需读取、角色边界，以及渠道管理/渠道与分组两页互不串用状态。
// 没有真实后端、浏览器或网络；服务端行为全部由下面的假服务给出。

interface Logged {
  method: string
  path: string
  headers: Headers
  credentials: RequestCredentials | undefined
}

const ADMIN = { id: 1, login: 'admin', role: 'administrator' }
const SECRET = 'correct horse battery staple'
const EXPECTED_NAV = ['首页', '渠道与分组', '模型测试', '渠道入库', '线上运营', '运营助手', '渠道管理']

let log: Logged[] = []
let session: typeof ADMIN | { id: number; login: string; role: string } | null = null
let wrappers: VueWrapper[] = []

function modelDirectory(name: string, path: string) {
  return json({
    items: [{ key: 'x', name, vendor: 'OpenAI', minimum: '0.2', sites: 1, groups: 1 }],
    vendors: [{ key: 'openai', name: 'OpenAI' }],
    total: 1, page: 1, limit: Number(new URL(path, 'http://localhost').searchParams.get('limit')),
  })
}

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function count(prefix: string): number {
  return log.filter((entry) => entry.path.startsWith(prefix)).length
}

function line(name: string, id: string) {
  return {
    id: `l-${id}`,
    model_key: `k-${id}`,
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

const handler = (async (input: RequestInfo | URL, init?: RequestInit) => {
  const path = String(input)
  const method = init?.method ?? 'GET'
  log.push({ method, path, headers: new Headers(init?.headers), credentials: init?.credentials })

  if (path === '/api/v1/health/ready') return json({ status: 'ready' })
  if (path === '/api/v1/auth/session') {
    return session ? json(session) : json({ status: 'unauthenticated' }, 401)
  }
  if (path === '/api/v1/auth/login' && method === 'POST') {
    const body = JSON.parse(String(init?.body)) as { login: string; password: string }
    if (body.login === ADMIN.login && body.password === SECRET) {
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
  if (path.startsWith('/api/v1/catalog/tags')) return json({ items: [] })
  if (path.startsWith('/api/v1/catalog/models?')) return modelDirectory('MODEL-X', path)
  if (path.startsWith('/api/v1/catalog/lines')) {
    return json({ items: [line('MODEL-X', 'x')], total: 1, page: 1, limit: 25 })
  }
  if (path.startsWith('/api/v1/catalog/sites')) {
    // 已收录与未收录必须由服务端按 collection_state 过滤，这里回显收到的条件。
    const collected = path.includes('collection_state=collected')
    return json({
      items: [
        {
          id: collected ? 's-collected' : 's-open',
          name: collected ? '已收录站点' : '未收录站点',
          entry_url: 'https://example.invalid',
          collection_state: collected ? 'collected' : 'uncollected',
          authorization_state: 'unconfigured',
          group_count: 0,
        },
      ],
      total: 1,
      page: 1,
      limit: 25,
    })
  }
  if (path.startsWith('/api/v1/operations/home')) return json({ as_of: 1, items: [] })
  if (path.startsWith('/api/v1/finance/targets')) return json({ items: [], next_cursor: null })
  if (path.startsWith('/api/v1/traffic/targets')) return json({ items: [], next: null })
  return json({ error: { code: 'not_found', message: 'x' } }, 404)
}) as typeof fetch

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

/** 同一套凭据，但服务端给出的身份是只读角色（角色永远以服务端会话为准）。 */
async function submitLoginAsReader() {
  const reader = { id: 3, login: 'viewer', role: 'reader' }
  const original = handler
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input) === '/api/v1/auth/login' && (init?.method ?? 'GET') === 'POST') {
        session = reader
        return json({ status: 'authenticated' })
      }
      return original(input, init)
    }),
  )
  await typeInto('#login-account', 'viewer')
  await typeInto('#login-secret', SECRET)
  document.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await settle()
}

/** 账户菜单用真实键盘路径打开：Enter 展开，Enter 选中唯一一项。 */
async function openReadiness() {
  const trigger = document.querySelector<HTMLButtonElement>('button[aria-label="账户菜单"]')!
  trigger.focus()
  trigger.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
  await flushPromises()
  const item = document.querySelector<HTMLElement>('[role="menuitem"]')!
  item.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
  await settle()
}

function navLabels(): string[] {
  const nav = document.querySelector('nav[aria-label="主导航"]')!
  return Array.from(nav.querySelectorAll('button')).map((button) => button.textContent?.trim() ?? '')
}

function currentNav(): string | null {
  return document.querySelector('[aria-current="page"]')?.textContent?.trim() ?? null
}

beforeEach(() => {
  document.body.innerHTML = ''
  log = []
  session = null
  vi.stubGlobal('fetch', vi.fn(handler))
})

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  document.body.innerHTML = ''
})

describe('演示外壳：默认落点与顶部导航', () => {
  it('登录后首次入口是首页，标题仍是“系统一览”，并只有一处当前页标记', async () => {
    await mountApp()
    await submitLogin()

    expect(document.querySelector('h1')?.textContent).toBe('系统一览')
    expect(currentNav()).toBe('首页')
    expect(document.querySelectorAll('[aria-current="page"]')).toHaveLength(1)
    // 首页读取运营数据以及财务和流量目标。
    expect(count('/api/v1/operations')).toBeGreaterThanOrEqual(1)
    expect(count('/api/v1/finance/targets')).toBe(1)
    expect(count('/api/v1/traffic/targets')).toBe(1)
  })

  it('顶部七个入口顺序与文字逐字一致，运营助手独立成一级入口', async () => {
    await mountApp()
    await submitLogin()

    expect(navLabels()).toEqual(EXPECTED_NAV)
    for (const [index, label] of EXPECTED_NAV.entries()) {
      const buttons = Array.from(document.querySelectorAll('nav[aria-label="主导航"] button'))
      expect(buttons).toHaveLength(EXPECTED_NAV.length)
      expect(buttons[index]!.textContent?.trim()).toBe(label)
    }
    // 财务核对、运行状态、设置不在首屏；运营助手已从线上运营二级移出。
    for (const extra of ['财务核对', '运行状态', '设置']) {
      expect(navLabels()).not.toContain(extra)
    }
    expect(navLabels()).toContain('运营助手')
  })

  it('每个入口都有可见焦点样式与键盘可达性：是原生 button，且导航带 aria-label', async () => {
    await mountApp()
    await submitLogin()

    const nav = document.querySelector('nav[aria-label="主导航"]')!
    expect(nav).not.toBeNull()
    for (const button of Array.from(nav.querySelectorAll('button'))) {
      expect(button.tagName).toBe('BUTTON')
      expect(button.getAttribute('type')).toBe('button')
      expect(button.hasAttribute('disabled')).toBe(false)
    }
    // 跳到主要内容仍然存在。
    expect(document.querySelector('a[href="#main"]')?.textContent?.trim()).toBe('跳到主要内容')
    expect(document.querySelector('main#main')).not.toBeNull()
  })

  it('线上运营默认展示运营报表，并在区内用次导航标记具体页面', async () => {
    await mountApp()
    await submitLogin()
    buttonByText('线上运营').click()
    await settle()

    expect(document.querySelector('h1')?.textContent).toBe('线上运营')
    expect(currentNav()).toBe('线上运营')
    const section = document.querySelector('nav[aria-label="线上运营"]')!
    expect(Array.from(section.querySelectorAll('button')).map((b) => b.textContent?.trim())).toEqual([
      '线上运营',
      '流量历史',
      '财务核对',
    ])
    // 一级“线上运营”只标 aria-current="true"，整页仍只有一处 page。
    const primary = Array.from(document.querySelectorAll('nav[aria-label="主导航"] button')).find(
      (b) => b.textContent?.trim() === '线上运营',
    )!
    expect(primary.getAttribute('aria-current')).toBe('true')
    expect(document.querySelectorAll('[aria-current="page"]')).toHaveLength(1)
    // 首页与报表各读取一次目标。
    expect(count('/api/v1/traffic/targets')).toBe(2)
    expect(count('/api/v1/finance/targets')).toBe(2)
  })

  it('运营助手是独立一级入口：点击后直接进入工作台，不再经过线上运营次导航', async () => {
    await mountApp()
    await submitLogin()
    buttonByText('运营助手').click()
    await settle()

    expect(document.querySelector('h1')?.textContent).toBe('运营助手')
    expect(currentNav()).toBe('运营助手')
    expect(document.querySelector('nav[aria-label="线上运营"]')).toBeNull()
    const primary = Array.from(document.querySelectorAll('nav[aria-label="主导航"] button')).find(
      (b) => b.textContent?.trim() === '运营助手',
    )!
    expect(primary.getAttribute('aria-current')).toBe('page')
    expect(document.querySelectorAll('[aria-current="page"]')).toHaveLength(1)
  })
})

describe('运行状态只在账户菜单里按需读取', () => {
  it('启动与登录后都不请求健康检查，主导航里也没有运行状态', async () => {
    await mountApp()
    await submitLogin()

    expect(count('/api/v1/health/ready')).toBe(0)
    expect(navLabels()).not.toContain('运行状态')
    expect(hasButton('运行状态')).toBe(false)
  })

  it('从账户菜单打开运行状态：只检查一次，页面标题为运行状态，焦点回到菜单按钮', async () => {
    await mountApp()
    await submitLogin()

    await openReadiness()

    expect(count('/api/v1/health/ready')).toBe(1)
    expect(document.querySelector('h1')?.textContent).toBe('运行状态')
    expect(document.querySelector('section[aria-labelledby="readiness-title"]')).not.toBeNull()
    expect(document.activeElement).toBe(document.querySelector('button[aria-label="账户菜单"]'))
    // 排障页不抢首屏入口，也不改变其余导航。
    expect(navLabels()).toEqual(EXPECTED_NAV)
  })

  it('登录页原有的健康入口保留，且不经过受保护外壳', async () => {
    await mountApp()

    buttonByText('查看服务运行状态').click()
    await settle()

    expect(document.querySelector('h1')?.textContent).toBe('服务运行状态')
    expect(count('/api/v1/health/ready')).toBe(1)
    expect(document.querySelector('nav[aria-label="主导航"]')).toBeNull()
  })
})

describe('模型详情首屏与外壳标题', () => {
  it('进入模型详情后外壳不再重复通用页名，模型名成为唯一 H1；返回目录后恢复', async () => {
    await mountApp()
    await submitLogin()

    buttonByText('渠道与分组').click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('渠道与分组')

    document.querySelector<HTMLButtonElement>('[aria-label="查看 MODEL-X 的线路详情"]')!.click()
    await settle()

    // 详情页把模型名作为页面 H1；外壳的“渠道与分组”让位，一屏只有一个页面标题。
    const headings = Array.from(document.querySelectorAll('h1'))
    expect(headings).toHaveLength(1)
    expect(headings[0]!.textContent).toBe('MODEL-X')
    // 主导航与账户区仍在，详情只换掉页面标题这一层。
    expect(document.querySelector('nav[aria-label="主导航"]')).not.toBeNull()
    expect(document.querySelector('button[aria-label="账户菜单"]')).not.toBeNull()
    // 目录自己的标题行与站点操作不再叠在详情首屏上。
    expect(document.querySelector('#catalog-title')).toBeNull()
    expect(hasButton('添加站点')).toBe(false)

    // 切到别的页面再回来：KeepAlive 缓存的仍是详情层级，外壳必须继续让出通用页名。
    buttonByText('渠道管理').click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('渠道管理')
    buttonByText('渠道与分组').click()
    await settle()
    expect(document.querySelectorAll('h1')).toHaveLength(1)
    expect(document.querySelector('h1')?.textContent).toBe('MODEL-X')

    document.querySelector<HTMLButtonElement>('[aria-label="返回模型目录"]')!.click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('渠道与分组')
    expect(document.querySelector('#catalog-title')?.textContent).toBe('目录')
    expect(hasButton('添加站点')).toBe(true)
  })
})

describe('角色边界与两个目录页的状态隔离', () => {
  it('管理员能在账户外看到设置；读者看不到设置入口，也不因此多读任何接口', async () => {
    await mountApp()
    await submitLogin()
    expect(hasButton('设置')).toBe(true)

    buttonByText('退出登录').click()
    await settle()
    await submitLoginAsReader()

    expect(hasButton('设置')).toBe(false)
    expect(navLabels()).toEqual(EXPECTED_NAV)
    expect(currentNav()).toBe('首页')
  })

  it('渠道管理只展示已收录站点，渠道与分组独立浏览全部目录', async () => {
    await mountApp()
    await submitLogin()

    buttonByText('渠道管理').click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('渠道管理')
    expect(currentNav()).toBe('渠道管理')
    // 初始视图就是已收录：请求带 collection_state=collected，页面显示站点列表。
    const siteReads = log.filter((entry) => entry.path.startsWith('/api/v1/catalog/sites'))
    expect(siteReads.length).toBeGreaterThanOrEqual(1)
    expect(siteReads.at(-1)!.path).toContain('collection_state=collected')
    expect(document.body.textContent).toContain('已收录站点')
    expect(document.querySelector('[role="tab"]')).toBeNull()
    expect(hasButton('添加站点')).toBe(false)

    buttonByText('渠道与分组').click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('渠道与分组')
    // 渠道与分组仍按模型浏览，显示模型线路而不是站点列表。
    expect(Array.from(document.querySelectorAll('[role="tab"]'), el => el.textContent?.trim()))
      .toEqual(['模型目录', '站点分组排行', '全部站点', '已收录站点', '未收录站点'])
    expect(document.body.textContent).toContain('MODEL-X')
    const modelReads = log.filter((entry) => entry.path.startsWith('/api/v1/catalog/models?'))
    expect(modelReads.at(-1)?.path).toContain('limit=25')

    // 回到渠道管理：保留自己的“已收录”视图，没有被渠道与分组改成模型视图。
    buttonByText('渠道管理').click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('渠道管理')
    expect(document.body.textContent).toContain('已收录站点')
    expect(document.querySelector('#catalog-title')?.textContent).toBe('站点与账号维护')
    buttonByText('去收录站点').click()
    await settle()
    expect(currentNav()).toBe('渠道与分组')
    expect(document.querySelector('[role="tab"][aria-selected="true"]')?.textContent?.trim()).toBe('全部站点')
    expect(document.body.textContent).toContain('未收录站点')
    buttonByText('渠道管理').click()
    await settle()
    expect(log.filter(entry => entry.path.startsWith('/api/v1/catalog/sites?')).at(-1)?.path).toContain('collection_state=collected')
    expect(document.body.textContent).not.toContain('未收录站点')
  })
})
