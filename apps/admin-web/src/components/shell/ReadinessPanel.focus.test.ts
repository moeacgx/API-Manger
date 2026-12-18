import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import App from '@/App.vue'
import { READINESS_ENDPOINT } from '@/api/health'

// 回归：不可用与已连接分支曾各自渲染操作按钮，check() 同步进入 loading 时
// 当前按钮被卸载，键盘焦点掉回 body；结果返回后新按钮也不是原来的元素。
// 这里挂载真实 App，用桩掉的 fetch 驱动 App → useReadiness → fetchReadiness
// 全链路。每个请求由用例显式应答，因此可以稳定停在“检查中”这一帧，
// 断言真实去聚焦的元素及其身份。

interface PendingCall {
  promise: Promise<Response>
  respond: (status: number, status_: string) => void
}

/** 每个健康检查请求都先挂起，由测试决定何时、以什么结果返回。 */
function controlledFetch() {
  const calls = vi.fn<typeof fetch>()
  const pending: PendingCall[] = []
  calls.mockImplementation(() => {
    let settle!: (response: Response) => void
    const promise = new Promise<Response>((resolve) => {
      settle = resolve
    })
    const call: PendingCall = {
      promise,
      respond: (status, status_) =>
        settle(new Response(JSON.stringify({ status: status_ }), { status, headers: { 'Content-Type': 'application/json' } })),
    }
    pending.push(call)
    return promise
  })
  const json = (body: unknown): Response =>
    new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })
  // 身份校验先于受保护外壳；首页自己的只读请求直接返回空结果，只有健康检查走受控队列。
  const routed = vi.fn<typeof fetch>((input, init) => {
    const path = String(input)
    if (path === '/api/v1/auth/session') {
      return Promise.resolve(json({ id: 1, login: 'admin', role: 'administrator' }))
    }
    if (path === READINESS_ENDPOINT) return calls(input, init)
    if (path.startsWith('/api/v1/finance/targets?') || path.startsWith('/api/v1/traffic/targets?')) {
      return Promise.resolve(json({ items: [], next_cursor: null }))
    }
    if (path.startsWith('/api/v1/catalog/')) {
      return Promise.resolve(json({ items: [], total: 0, page: 1, limit: 1, vendors: [] }))
    }
    return Promise.resolve(new Response(null, { status: 404 }))
  })
  vi.stubGlobal('fetch', routed)
  return { calls, pending }
}

function actionButton() {
  return document.querySelector<HTMLButtonElement>('section[aria-labelledby="readiness-title"] button')
}

function badgeText() {
  return document.querySelector('[role="status"]')?.textContent?.replace(/\s+/g, ' ').trim()
}

/**
 * 运行状态不再占主导航、也不是默认页：从账户菜单里按键盘打开。
 * 这里始终走真实的键盘路径（Enter 展开 → ArrowDown 聚焦 → Enter 选择），
 * 顺带证明菜单可以用键盘触发。
 */
async function openReadinessFromAccountMenu() {
  const trigger = document.querySelector<HTMLButtonElement>('button[aria-label="账户菜单"]')!
  trigger.focus()
  trigger.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
  for (let i = 0; i < 3; i++) await flushPromises()
  const item = document.querySelector<HTMLElement>('[role="menuitem"]')!
  item.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
  for (let i = 0; i < 3; i++) await flushPromises()
}

describe('ReadinessPanel 键盘焦点（真实 App 与真实 fetch）', () => {
  beforeEach(() => {
    document.body.innerHTML = ''
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('启动不预取运行状态；从账户菜单打开后才检查一次，且不抢焦点', async () => {
    const { calls, pending } = controlledFetch()
    const wrapper = mount(App, { attachTo: document.body })
    await flushPromises()

    // 登录后默认落在首页，启动阶段不请求健康检查。
    expect(calls).not.toHaveBeenCalled()
    expect(document.querySelector('h1')?.textContent).toBe('系统一览')

    await openReadinessFromAccountMenu()
    expect(calls).toHaveBeenCalledTimes(1)
    expect(calls.mock.calls[0]?.[0]).toBe(READINESS_ENDPOINT)
    pending[0]!.respond(200, 'ready')
    await flushPromises()

    // 焦点回到触发菜单的账户按钮，而不是掉到 body；面板本身不抢焦点。
    expect(document.activeElement).toBe(document.querySelector('button[aria-label="账户菜单"]'))
    expect(badgeText()).toContain('已连接')

    wrapper.unmount()
  })

  it('503 重试到 200：检查中同一元素保持焦点，结果返回后可继续操作', async () => {
    const { calls, pending } = controlledFetch()
    const wrapper = mount(App, { attachTo: document.body })
    await flushPromises()
    await openReadinessFromAccountMenu()

    pending[0]!.respond(503, 'not_ready')
    await flushPromises()

    // 首次检查得到 503，进入不可用。
    expect(badgeText()).toContain('不可用')
    const button = actionButton()
    expect(button?.textContent?.trim()).toBe('重试')

    // 模拟键盘操作：焦点在按钮上，按 Enter/Space 等价于激活。
    button!.focus()
    expect(document.activeElement).toBe(button)

    // 激活触发 check()，同步进入 loading；先不应答，停在加载态。
    button!.click()
    await flushPromises()

    // 检查中：按钮没有被卸载或替换，焦点仍在同一个元素上。
    expect(calls).toHaveBeenCalledTimes(2)
    expect(actionButton()).toBe(button)
    expect(document.activeElement).toBe(button)
    expect(button!.textContent?.trim()).toBe('检查中')
    expect(button!.getAttribute('aria-disabled')).toBe('true')

    // 检查中重复激活被忽略：不发第三个请求，焦点不变。
    button!.click()
    await flushPromises()
    expect(calls).toHaveBeenCalledTimes(2)
    expect(document.activeElement).toBe(button)

    // 结果返回 200：仍是同一个元素持有焦点，标签变为“重新检查”，可继续操作。
    pending[1]!.respond(200, 'ready')
    await flushPromises()

    expect(badgeText()).toContain('已连接')
    expect(actionButton()).toBe(button)
    expect(document.activeElement).toBe(button)
    expect(button!.textContent?.trim()).toBe('重新检查')
    expect(button!.getAttribute('aria-disabled')).toBeNull()

    // 继续操作有效：再激活发起第三次检查。
    button!.click()
    await flushPromises()
    expect(calls).toHaveBeenCalledTimes(3)

    wrapper.unmount()
  })

  it('503 重试后仍是 503：焦点与按钮保持不变，可反复重试', async () => {
    const { calls, pending } = controlledFetch()
    const wrapper = mount(App, { attachTo: document.body })
    await flushPromises()
    await openReadinessFromAccountMenu()

    pending[0]!.respond(503, 'not_ready')
    await flushPromises()

    const button = actionButton()
    button!.focus()

    button!.click()
    await flushPromises()
    pending[1]!.respond(503, 'not_ready')
    await flushPromises()

    expect(badgeText()).toContain('不可用')
    expect(actionButton()).toBe(button)
    expect(document.activeElement).toBe(button)
    expect(button!.textContent?.trim()).toBe('重试')
    expect(button!.getAttribute('aria-disabled')).toBeNull()
    expect(wrapper.find('[role="alert"]').text()).toContain('尚未就绪')

    // 第二次重试同样有效。
    button!.click()
    await flushPromises()
    pending[2]!.respond(503, 'not_ready')
    await flushPromises()
    expect(calls).toHaveBeenCalledTimes(3)
    expect(document.activeElement).toBe(button)
    expect(actionButton()).toBe(button)

    wrapper.unmount()
  })
})
