import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import SourceLink from './SourceLink.vue'

describe('SourceLink 来源地址防御', () => {
  it('绝对 http/https 且无凭据时渲染可点击外链', () => {
    const wrapper = mount(SourceLink, {
      props: { name: 'PriceAI', url: 'https://priceai.cc/api-transit' },
    })

    const link = wrapper.find('a')
    expect(link.exists()).toBe(true)
    expect(link.attributes('href')).toBe('https://priceai.cc/api-transit')
    expect(link.attributes('target')).toBe('_blank')
    expect(link.attributes('rel')).toContain('noopener')
    expect(link.attributes('rel')).toContain('noreferrer')
  })

  it.each([
    ['javascript:', 'javascript:alert(1)'],
    ['data:', 'data:text/html,<script>alert(1)</script>'],
    ['带账号密码', 'https://user:secret@example.com/x'],
    ['只有用户名', 'https://user@example.com/x'],
    ['相对路径', '/api/transit'],
  ])('%s 只显示文本，不生成外链', (_label, url) => {
    const wrapper = mount(SourceLink, { props: { name: 'Unknown', url } })

    expect(wrapper.find('a').exists()).toBe(false)
    expect(wrapper.find('[data-unsafe-link]').exists()).toBe(true)
    expect(wrapper.text()).toContain('Unknown')
    expect(wrapper.text()).toContain('来源地址不是可安全打开的链接')
  })
})
