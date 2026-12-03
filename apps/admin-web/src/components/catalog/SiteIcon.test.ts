import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import SiteIcon from './SiteIcon.vue'

describe('站点图标', () => {
  it('使用服务端同源图标地址，图标本身是装饰，站名由旁边的文字提供', () => {
    const wrapper = mount(SiteIcon, { props: { siteId: 's 1', name: 'DragonAPI' } })
    const img = wrapper.get('img')
    expect(img.attributes('src')).toBe('/api/v1/catalog/sites/s%201/icon')
    expect(img.attributes('alt')).toBe('')
    expect(wrapper.text()).toBe('')
  })

  it('图标取不到（404、未获许可）时回退站名首字', async () => {
    const wrapper = mount(SiteIcon, { props: { siteId: 's1', name: 'dragonAPI' } })
    await wrapper.get('img').trigger('error')
    expect(wrapper.find('img').exists()).toBe(false)
    expect(wrapper.text()).toBe('D')
  })

  it('换站点后重新尝试加载图标，不沿用上一个站点的失败', async () => {
    const wrapper = mount(SiteIcon, { props: { siteId: 's1', name: 'Alpha' } })
    await wrapper.get('img').trigger('error')
    expect(wrapper.find('img').exists()).toBe(false)
    await wrapper.setProps({ siteId: 's2', name: 'Beta' })
    expect(wrapper.get('img').attributes('src')).toContain('/sites/s2/icon')
  })

  it('空站名回退为问号', async () => {
    const wrapper = mount(SiteIcon, { props: { siteId: 's1', name: '  ' } })
    await wrapper.get('img').trigger('error')
    expect(wrapper.text()).toBe('?')
  })
})
