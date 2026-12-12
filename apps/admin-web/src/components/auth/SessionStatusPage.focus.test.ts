import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import type { SessionState } from '@/composables/useSession'
import SessionStatusPage from './SessionStatusPage.vue'

// 回归：unavailable / logout_unconfirmed 的重试按钮放在 failure 分支里，
// 发起重试后状态同步进入 checking / signing_out，整个失败分支被卸载：
// 用键盘启动的操作按钮消失、焦点掉回文档，再失败也无法从原控件继续。
// 这里用真实渲染的按钮与 document.activeElement，只声明组件级证据。

type StatusState = Extract<
  SessionState,
  { phase: 'checking' | 'unavailable' | 'signing_out' | 'logout_unconfirmed' }
>

const UNAVAILABLE: StatusState = { phase: 'unavailable', reason: 'network' }
const LOGOUT_UNCONFIRMED: StatusState = { phase: 'logout_unconfirmed', reason: 'network' }
const CHECKING: StatusState = { phase: 'checking' }
const SIGNING_OUT: StatusState = { phase: 'signing_out' }

let wrappers: VueWrapper[] = []

async function mountStatus(state: StatusState) {
  const wrapper = mount(SessionStatusPage, {
    props: { state },
    attachTo: document.body,
  })
  wrappers.push(wrapper)
  await nextTick()
  return wrapper
}

async function setState(wrapper: VueWrapper, state: StatusState) {
  await wrapper.setProps({ state })
  await flushPromises()
}

/** 通过真实文本找按钮：不使用内部选择器，保证断言的是用户看到的控件。 */
function buttons(): HTMLButtonElement[] {
  return Array.from(document.body.querySelectorAll<HTMLButtonElement>('button'))
}

function buttonByText(text: string): HTMLButtonElement {
  const found = buttons().find((item) => item.textContent?.trim() === text)
  if (!found) throw new Error(`找不到按钮：${text}；当前有：${buttons().map((b) => b.textContent?.trim()).join(' / ')}`)
  return found
}

function hasButton(text: string): boolean {
  return buttons().some((item) => item.textContent?.trim() === text)
}

/** 键盘激活：真实聚焦后按 Enter 的等价路径（button.click() 在聚焦元素上触发 click）。 */
function keyboardActivate(button: HTMLButtonElement) {
  button.focus()
  expect(document.activeElement).toBe(button)
  button.click()
}

beforeEach(() => {
  document.body.innerHTML = ''
})

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  document.body.innerHTML = ''
})

describe('首次状态：不凭空出现重试按钮、不抢焦点', () => {
  it('首次自动 checking 只有状态公告，没有任何操作按钮', async () => {
    await mountStatus(CHECKING)

    expect(document.querySelector('[role="status"]')?.textContent).toContain('正在确认登录状态')
    expect(buttons()).toHaveLength(0)
    expect(document.activeElement).toBe(document.body)
  })

  it('首次正常 signing_out 同样没有重试或重新检查按钮', async () => {
    await mountStatus(SIGNING_OUT)

    expect(document.querySelector('[role="status"]')?.textContent).toContain('正在退出，等待服务端确认')
    expect(buttons()).toHaveLength(0)
    expect(document.activeElement).toBe(document.body)
  })
})

describe('会话重试：保留键盘启动的按钮与焦点', () => {
  it('从可见的“重试”发起：等待期间同一按钮不卸载、仍持有焦点、重复触发被拒', async () => {
    const wrapper = await mountStatus(UNAVAILABLE)
    const retry = buttonByText('重试')
    keyboardActivate(retry)
    expect(wrapper.emitted('retry')).toHaveLength(1)

    await setState(wrapper, CHECKING)

    // 元素身份不变：不是新按钮，也没有被卸载。
    expect(hasButton('重试')).toBe(true)
    expect(buttonByText('重试')).toBe(retry)
    expect(retry.isConnected).toBe(true)
    // 焦点仍在原控件上（没有靠原生 disabled）。
    expect(document.activeElement).toBe(retry)
    expect(retry.disabled).toBe(false)
    expect(retry.getAttribute('aria-disabled')).toBe('true')

    // 等待中重复触发被处理函数拒绝，不会发第二个请求。
    retry.click()
    await flushPromises()
    expect(wrapper.emitted('retry')).toHaveLength(1)
  })

  it('仍失败：同一按钮继续可用，可再次用键盘重试', async () => {
    const wrapper = await mountStatus(UNAVAILABLE)
    const retry = buttonByText('重试')
    keyboardActivate(retry)
    await setState(wrapper, CHECKING)
    await setState(wrapper, UNAVAILABLE)

    expect(buttonByText('重试')).toBe(retry)
    expect(document.activeElement).toBe(retry)
    expect(retry.getAttribute('aria-disabled')).toBeNull()
    expect(document.body.textContent).toContain('无法连接后端')

    keyboardActivate(retry)
    expect(wrapper.emitted('retry')).toHaveLength(2)
  })

  it('等待中用户自己移开焦点：迟到的结果不强抢回按钮', async () => {
    const wrapper = await mountStatus(UNAVAILABLE)
    const retry = buttonByText('重试')
    keyboardActivate(retry)
    await setState(wrapper, CHECKING)

    const elsewhere = document.createElement('button')
    elsewhere.textContent = '别处'
    document.body.appendChild(elsewhere)
    elsewhere.focus()
    expect(document.activeElement).toBe(elsewhere)

    await setState(wrapper, UNAVAILABLE)
    await flushPromises()

    expect(document.activeElement).toBe(elsewhere)
    expect(buttonByText('重试')).toBe(retry)
  })
})

describe('退出重试：两个动作互不串线', () => {
  it('从“重试退出”发起：等待期间两个按钮都保留，重新检查按钮不会发出 retry', async () => {
    const wrapper = await mountStatus(LOGOUT_UNCONFIRMED)
    const retryLogout = buttonByText('重试退出')
    const recheck = buttonByText('重新检查登录状态')

    keyboardActivate(retryLogout)
    expect(wrapper.emitted('retry-logout')).toHaveLength(1)

    await setState(wrapper, SIGNING_OUT)

    expect(buttonByText('重试退出')).toBe(retryLogout)
    expect(buttonByText('重新检查登录状态')).toBe(recheck)
    expect(document.activeElement).toBe(retryLogout)
    expect(retryLogout.getAttribute('aria-disabled')).toBe('true')
    expect(recheck.getAttribute('aria-disabled')).toBe('true')
    // 标题与文案不来回跳：仍是退出未确认。
    expect(document.querySelector('h1')?.textContent).toBe('退出未确认')
    expect(document.querySelector('[role="status"]')?.textContent).toContain('正在退出')

    recheck.click()
    retryLogout.click()
    await flushPromises()
    expect(wrapper.emitted('retry')).toBeUndefined()
    expect(wrapper.emitted('retry-logout')).toHaveLength(1)
  })

  it('退出重试仍失败：两个按钮继续可用，重试退出可再次发起', async () => {
    const wrapper = await mountStatus(LOGOUT_UNCONFIRMED)
    const retryLogout = buttonByText('重试退出')
    keyboardActivate(retryLogout)
    await setState(wrapper, SIGNING_OUT)
    await setState(wrapper, LOGOUT_UNCONFIRMED)

    expect(buttonByText('重试退出')).toBe(retryLogout)
    expect(document.activeElement).toBe(retryLogout)
    expect(retryLogout.getAttribute('aria-disabled')).toBeNull()

    keyboardActivate(retryLogout)
    expect(wrapper.emitted('retry-logout')).toHaveLength(2)
  })

  it('从“重新检查登录状态”发起：等待期间保留该按钮，退回读取失败后仍可用', async () => {
    const wrapper = await mountStatus(LOGOUT_UNCONFIRMED)
    const recheck = buttonByText('重新检查登录状态')
    keyboardActivate(recheck)
    expect(wrapper.emitted('retry')).toHaveLength(1)

    await setState(wrapper, CHECKING)

    expect(buttonByText('重新检查登录状态')).toBe(recheck)
    expect(document.activeElement).toBe(recheck)
    expect(recheck.getAttribute('aria-disabled')).toBe('true')

    await setState(wrapper, UNAVAILABLE)
    expect(buttonByText('重试')).toBe(recheck)
    expect(document.activeElement).toBe(recheck)
    expect(document.body.textContent).toContain('无法连接后端')
  })
})

describe('既有边界保持不变', () => {
  it('失败态仍显示错误说明与另查健康状态的入口', async () => {
    await mountStatus(UNAVAILABLE)

    expect(document.querySelector('[role="alert"]')?.textContent).toContain('无法连接后端')
    expect(hasButton('查看服务运行状态')).toBe(true)
  })

  it('等待期间不提供另查健康状态的按钮，也不抢焦点', async () => {
    const wrapper = await mountStatus(UNAVAILABLE)
    keyboardActivate(buttonByText('重试'))
    await setState(wrapper, CHECKING)

    expect(hasButton('查看服务运行状态')).toBe(false)
  })

  it('转入成功后的页面由父级接管：本组件卸载，不在卸载后强设焦点', async () => {
    const wrapper = await mountStatus(UNAVAILABLE)
    const retry = buttonByText('重试')
    keyboardActivate(retry)
    await setState(wrapper, CHECKING)

    // 父级在成功时不再渲染本组件（这里直接卸载模拟）。
    wrapper.unmount()
    expect(retry.isConnected).toBe(false)
    expect(document.activeElement).toBe(document.body)
  })
})
