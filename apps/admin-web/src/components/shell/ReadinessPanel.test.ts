import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import type { ReadinessView } from '@/composables/useReadiness'
import ReadinessPanel from './ReadinessPanel.vue'

const checkedAt = new Date('2026-12-02T08:00:00Z')

function render(view: ReadinessView) {
  return mount(ReadinessPanel, { props: { view } })
}

describe('ReadinessPanel', () => {
  it('检查中：显示文字状态，标记忙碌，且不能重复触发检查', async () => {
    const wrapper = render({ phase: 'loading' })
    expect(wrapper.text()).toContain('检查中')
    expect(wrapper.find('section').attributes('aria-busy')).toBe('true')

    // 操作按钮保持挂载（焦点不丢），但检查中的激活被忽略。
    const action = wrapper.find('button')
    expect(action.text()).toBe('检查中')
    expect(action.attributes('aria-disabled')).toBe('true')
    await action.trigger('click')
    expect(wrapper.emitted('retry')).toBeUndefined()
  })

  it('三种状态共用同一个操作按钮，标签随状态变化', async () => {
    const wrapper = render({ phase: 'loading' })
    const action = wrapper.find('button')
    expect(action.text()).toBe('检查中')

    await wrapper.setProps({ view: { phase: 'unavailable', reason: 'not_ready', httpStatus: 503, checkedAt } })
    expect(wrapper.find('button').element).toBe(action.element)
    expect(wrapper.find('button').text()).toBe('重试')

    await wrapper.setProps({ view: { phase: 'connected', checkedAt } })
    expect(wrapper.find('button').element).toBe(action.element)
    expect(wrapper.find('button').text()).toBe('重新检查')
  })

  it('已连接：显示“已连接”，提供重新检查', async () => {
    const wrapper = render({ phase: 'connected', checkedAt })
    expect(wrapper.text()).toContain('已连接')
    expect(wrapper.text()).toContain('HTTP 200')
    expect(wrapper.find('section').attributes('aria-busy')).toBe('false')

    await wrapper.find('button').trigger('click')
    expect(wrapper.emitted('retry')).toHaveLength(1)
  })

  it('503 未就绪：以文字说明原因，并提供重试', async () => {
    const wrapper = render({ phase: 'unavailable', reason: 'not_ready', httpStatus: 503, checkedAt })
    expect(wrapper.text()).toContain('不可用')
    expect(wrapper.text()).toContain('尚未就绪')
    expect(wrapper.text()).toContain('HTTP 503')
    expect(wrapper.find('[role="alert"]').exists()).toBe(true)

    const retry = wrapper.find('button')
    expect(retry.text()).toContain('重试')
    await retry.trigger('click')
    expect(wrapper.emitted('retry')).toHaveLength(1)
  })

  it.each([
    ['timeout', undefined, '响应超时', '未收到响应'],
    ['network', undefined, '无法连接后端', '未收到响应'],
    ['invalid_response', 200, '不符合约定', 'HTTP 200'],
    ['unexpected_status', 502, 'HTTP 502', 'HTTP 502'],
  ] as const)('不可用原因 %s 有对应的说明', (reason, httpStatus, copy, statusText) => {
    const wrapper = render({ phase: 'unavailable', reason, httpStatus, checkedAt })
    expect(wrapper.text()).toContain(copy)
    expect(wrapper.text()).toContain(statusText)
    expect(wrapper.find('button').text()).toContain('重试')
  })
})
