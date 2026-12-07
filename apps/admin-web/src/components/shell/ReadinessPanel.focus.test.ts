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

/** 每个请求都先挂起，由测试决定何时、以什么结果返回。 */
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
  // 身份校验先于受保护外壳：会话查询立即返回已登录，健康检查仍由用例逐个应答。
  const routed = vi.fn<typeof fetch>((input, init) =>
    String(input) === '/api/v1/auth/session'
      ? Promise.resolve(
          new Response(JSON.stringify({ id: 1, login: 'admin', role: 'administrator' }), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          }),
        )
      : calls(input, init),
  )
  vi.stubGlobal('fetch', routed)
  return { calls, pending }
}

function actionButton() {
  return document.querySelector<HTMLButtonElement>('section[aria-labelledby="readiness-title"] button')
}

function badgeText() {
  return document.querySelector('[role="status"]')?.textContent?.replace(/\s+/g, ' ').trim()
}

describe('ReadinessPanel 键盘焦点（真实 App 与真实 fetch）', () => {
  beforeEach(() => {
    document.body.innerHTML = ''
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('首次自动检查不抢焦点，且只请求一次', async () => {
    const { calls, pending } = controlledFetch()
    const wrapper = mount(App, { attachTo: document.body })

    expect(calls).toHaveBeenCalledTimes(1)
    expect(calls.mock.calls[0]?.[0]).toBe(READINESS_ENDPOINT)
    pending[0]!.respond(200, 'ready')
    await flushPromises()

    expect(document.activeElement).toBe(document.body)
    expect(badgeText()).toContain('已连接')

    wrapper.unmount()
  })

  it('503 重试到 200：检查中同一元素保持焦点，结果返回后可继续操作', async () => {
    const { calls, pending } = controlledFetch()
    const wrapper = mount(App, { attachTo: document.body })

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
