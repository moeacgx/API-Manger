import { mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { VueWrapper } from '@vue/test-utils'
import HelpTip from './HelpTip.vue'

// 帮助入口必须三种方式都能用：鼠标悬停、键盘聚焦、触屏点按；
// 也要能用同样的方式收起，且全程不发请求。这里逐条验证，不依赖实现细节。

let wrappers: VueWrapper[] = []

function panel() {
  return document.body.querySelector('[role="dialog"]') as HTMLElement | null
}

function trigger(wrapper: VueWrapper) {
  return wrapper.get('button')
}

function mountTip() {
  const wrapper = mount(HelpTip, {
    props: { label: '待办口径' },
    slots: { default: '只检查前 50 条候选，返回条数不是待办总数。' },
    attachTo: document.body,
  })
  wrappers.push(wrapper)
  return wrapper
}

/** jsdom 有 PointerEvent；VTU 的 trigger 不转发 pointerType，这里直接派发真实事件。 */
function pointer(el: Element, type: string, pointerType: string) {
  el.dispatchEvent(new PointerEvent(type, { pointerType, bubbles: true }))
}

const wait = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms))

let fetchSpy: ReturnType<typeof vi.fn>

beforeEach(() => {
  fetchSpy = vi.fn()
  vi.stubGlobal('fetch', fetchSpy)
})

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

describe('HelpTip：帮助入口的三种触发与关闭', () => {
  it('默认只显示图标按钮，解释文字不占首屏', () => {
    const wrapper = mountTip()
    const button = trigger(wrapper)

    expect(button.attributes('aria-label')).toBe('待办口径：说明')
    expect(button.attributes('aria-expanded')).toBe('false')
    expect(button.attributes('aria-controls')).toBeUndefined()
    expect(panel()).toBeNull()
  })

  it('鼠标悬停展开、移开收起，并可移入弹出层继续阅读', async () => {
    const wrapper = mountTip()
    const button = trigger(wrapper)

    pointer(button.element, 'pointerenter', 'mouse')
    await wait()
    const box = panel()
    expect(box).not.toBeNull()
    expect(box!.textContent).toContain('返回条数不是待办总数')
    expect(button.attributes('aria-expanded')).toBe('true')
    expect(button.attributes('aria-controls')).toBe(box!.id)
    expect(button.attributes('aria-describedby')).toBe(box!.id)

    // 移入弹出层不会被当成离开而收起。
    pointer(button.element, 'pointerleave', 'mouse')
    pointer(box!, 'pointerenter', 'mouse')
    await wait(200)
    expect(panel()).not.toBeNull()

    pointer(box!, 'pointerleave', 'mouse')
    await wait(200)
    expect(panel()).toBeNull()
  })

  it('键盘聚焦展开、失去焦点收起，Esc 也能关闭', async () => {
    const wrapper = mountTip()
    const button = trigger(wrapper)

    await button.trigger('focus')
    expect(panel()).not.toBeNull()

    await button.trigger('blur')
    await wait(200)
    expect(panel()).toBeNull()

    await button.trigger('focus')
    expect(panel()).not.toBeNull()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await wait()
    expect(panel()).toBeNull()
  })

  it('触屏点按展开并固定，再次点按或点空白处收起', async () => {
    const wrapper = mountTip()
    const button = trigger(wrapper)

    // 触屏的 pointerenter 不自行展开，交给点按决定。
    pointer(button.element, 'pointerenter', 'touch')
    await wait()
    expect(panel()).toBeNull()

    await button.trigger('click')
    expect(panel()).not.toBeNull()
    expect(button.attributes('aria-expanded')).toBe('true')

    // 固定展开后，触屏移开不会自动收起。
    pointer(button.element, 'pointerleave', 'touch')
    await wait(200)
    expect(panel()).not.toBeNull()

    await button.trigger('click')
    expect(panel()).toBeNull()

    await button.trigger('click')
    expect(panel()).not.toBeNull()
    // Reka 在打开后用一个宏任务才挂上 document 上的外部点按监听，先让出一拍。
    await wait()
    // 点空白处收起，不依赖再次点到图标。
    pointer(document.body, 'pointerdown', 'mouse')
    await wait()
    expect(panel()).toBeNull()
  })

  it('弹出层有可访问名称，且帮助入口不发起任何请求', async () => {
    const wrapper = mountTip()
    const button = trigger(wrapper)

    await button.trigger('click')
    expect(panel()!.getAttribute('aria-label')).toBe('待办口径')
    expect(fetchSpy).not.toHaveBeenCalled()
  })
})
