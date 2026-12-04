import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GroupTaxonomyPreview from './GroupTaxonomyPreview.vue'
import type { PreviewState } from '@/composables/useTaxonomyPreview'

function state(over: Partial<PreviewState> = {}): PreviewState {
  return { phase: 'idle', groupId: null, view: null, error: null, ...over }
}

const readyView = {
  groupName: '同一上游分组',
  groupVersion: 3,
  policyVersion: 5,
  instructions: [
    { kind: 'tag' as const, key: 'm2_fixture', ruleVersion: 2, text: '已填充模板：{{group_name}} 与同一上游分组' },
    { kind: 'category' as const, key: 'codex', ruleVersion: 1, text: '<script>不该执行</script>' },
  ],
}

describe('分类变量预览区域', () => {
  it('等待、无数据、权限拒绝、版本不匹配、暂时失败各有固定文字', () => {
    for (const [phase, text] of [
      ['loading', '正在读取分类预览'],
      ['empty', '没有返回可展示'],
      ['forbidden', '没有读取分类预览的权限'],
      ['stale', '分组或政策版本已变化'],
      ['error', '暂时无法读取'],
    ] as const) {
      const wrapper = mount(GroupTaxonomyPreview, { props: { state: state({ phase }) } })
      expect(wrapper.text()).toContain(text)
      wrapper.unmount()
    }
  })

  it('只显示当前分组、版本、已填充规则文字与“仅预览、不是实测”，不输出原始 DTO 或链接', () => {
    const wrapper = mount(GroupTaxonomyPreview, { props: { state: state({ phase: 'ready', groupId: 'g1', view: readyView }) } })
    const text = wrapper.text()
    expect(text).toContain('同一上游分组')
    expect(text).toContain('分组版本 v3')
    expect(text).toContain('政策 v5')
    expect(text).toContain('仅预览、不是实测')
    expect(text).toContain('m2_fixture')
    expect(text).toContain('已填充模板：{{group_name}} 与同一上游分组')
    expect(text).toContain('<script>不该执行</script>')
    expect(wrapper.find('script').exists()).toBe(false)
    expect(wrapper.find('a').exists()).toBe(false)
    expect(text).not.toContain('context_digest')
    expect(text).not.toContain('evidence')
    wrapper.unmount()
  })
})
