import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import FavoriteButton from './FavoriteButton.vue'

function mountButton(props: Record<string, unknown>) {
  return mount(FavoriteButton, { props: { siteName: 'DragonAPI', status: 'not_favorited', ...props } })
}

describe('收藏按钮', () => {
  it('未收藏：文字与可访问名称都说明操作，点击发出收藏', async () => {
    const wrapper = mountButton({ status: 'not_favorited' })
    const button = wrapper.get('button')
    expect(button.text()).toContain('收藏')
    expect(button.attributes('aria-label')).toBe('收藏站点 DragonAPI')
    expect(button.attributes('aria-pressed')).toBe('false')
    expect(button.attributes('title')).toBeTruthy()
    await button.trigger('click')
    expect(wrapper.emitted('add')).toHaveLength(1)
    expect(wrapper.emitted('remove')).toBeUndefined()
  })

  it('已收藏：用文字“已收藏”表达，不靠颜色；点击发出取消收藏', async () => {
    const wrapper = mountButton({ status: 'favorited' })
    const button = wrapper.get('button')
    expect(button.text()).toContain('已收藏')
    expect(button.attributes('aria-label')).toBe('取消收藏站点 DragonAPI')
    expect(button.attributes('aria-pressed')).toBe('true')
    await button.trigger('click')
    expect(wrapper.emitted('remove')).toHaveLength(1)
    expect(wrapper.emitted('add')).toBeUndefined()
  })

  it('收藏状态尚未读完：不假装是未收藏，提示里写明状态未确认，仍可幂等收藏', async () => {
    const wrapper = mountButton({ status: 'unknown' })
    const button = wrapper.get('button')
    expect(button.attributes('title')).toContain('未确认')
    await button.trigger('click')
    expect(wrapper.emitted('add')).toHaveLength(1)
  })

  it('操作进行中禁用，不能重复提交', async () => {
    const wrapper = mountButton({ pending: true })
    const button = wrapper.get('button')
    expect(button.attributes('disabled')).toBeDefined()
    expect(button.attributes('aria-busy')).toBe('true')
    await button.trigger('click')
    expect(wrapper.emitted('add')).toBeUndefined()
  })
})
