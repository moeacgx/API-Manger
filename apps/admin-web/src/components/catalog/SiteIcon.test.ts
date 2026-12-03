import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { bumpSiteIcon, resetSiteIconRevisions } from '@/lib/site-icon-refresh'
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

  it('管理员保存图标后只换这个站点的同源地址，并重新尝试加载', async () => {
    resetSiteIconRevisions()
    const wrapper = mount(SiteIcon, { props: { siteId: 's1', name: 'Alpha' } })
    await wrapper.get('img').trigger('error')
    expect(wrapper.find('img').exists()).toBe(false)

    bumpSiteIcon('s1')
    await wrapper.vm.$nextTick()

    expect(wrapper.get('img').attributes('src')).toBe('/api/v1/catalog/sites/s1/icon?v=1')
    // 其它站点保持原地址，不受这次保存影响。
    const other = mount(SiteIcon, { props: { siteId: 's2', name: 'Beta' } })
    expect(other.get('img').attributes('src')).toBe('/api/v1/catalog/sites/s2/icon')
  })
})

afterEach(() => {
  resetSiteIconRevisions()
})
