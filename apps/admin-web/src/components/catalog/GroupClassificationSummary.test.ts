import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import type { GroupInfo, TagItem, TagSuggestion, TagVerdict } from '@/api/catalog'
import GroupClassificationSummary from './GroupClassificationSummary.vue'

const tags: TagItem[] = [
  { key: 'codex_plus', name: 'Codex Plus', category_key: 'codex', active: true },
  { key: 'codex_pro', name: 'Codex Pro', category_key: 'codex', active: true },
  { key: 'codex_max', name: 'Codex Max', category_key: 'codex', active: true },
]

function suggestion(
  key: string,
  verdict: TagVerdict,
  confidence: number,
  reason: string,
  evidence: string,
): TagSuggestion {
  return {
    key,
    verdict,
    confidence,
    reason,
    evidence,
    created_at: '2026-12-01T08:00:00Z',
  }
}

const suggestions: TagSuggestion[] = [
  suggestion(
    'codex_pro',
    'match',
    93,
    '模型列表包含 gpt-5-codex',
    '{"group_name":"Plus","model_names":["gpt-5-codex"]}',
  ),
  suggestion('codex_plus', 'no_match', 88, '分组描述没有 Plus 声明', '{"description":"Plus 分组"}'),
  suggestion('codex_max', 'insufficient', 55, '可见模型不足以判断', '{"source":"未提供"}'),
]

function group(overrides: Partial<GroupInfo> = {}): GroupInfo {
  return {
    id: 'g1',
    name: 'Plus',
    description: 'Codex Plus 分组',
    category_key: 'codex',
    confirmed_tag_keys: ['codex_plus'],
    suggested_tag_keys: suggestions,
    lines: [],
    ...overrides,
  }
}

describe('GroupClassificationSummary', () => {
  it('分别呈现 match、no_match、insufficient 的置信度、理由与原始证据', () => {
    const wrapper = mount(GroupClassificationSummary, { props: { group: group(), tags } })
    const text = wrapper.text()

    expect(text).toContain('已确认')
    expect(wrapper.find('[data-confirmed-tags]').text()).toContain('Codex Plus')

    expect(text).toContain('建议匹配')
    expect(text).toContain('建议不匹配')
    expect(text).toContain('证据不足')

    expect(text).toContain('置信度 93%')
    expect(text).toContain('置信度 88%')
    expect(text).toContain('置信度 55%')

    expect(text).toContain('模型列表包含 gpt-5-codex')
    expect(text).toContain('分组描述没有 Plus 声明')
    expect(text).toContain('可见模型不足以判断')

    expect(text).toContain('"group_name":"Plus"')
    expect(text).toContain('"description":"Plus 分组"')
  })

  it('差异只基于 positive match：建议新增与确认独有分开列出', () => {
    const wrapper = mount(GroupClassificationSummary, { props: { group: group(), tags } })
    const text = wrapper.text()

    expect(text).toContain('建议新增 Codex Pro')
    expect(text).toContain('确认独有 Codex Plus')
  })

  it('建议刷新不改变 confirmed_tag_keys，确认值不会被新建议顶替', async () => {
    const current = group()
    const wrapper = mount(GroupClassificationSummary, { props: { group: current, tags } })

    expect(wrapper.find('[data-confirmed-tags]').text()).toContain('Codex Plus')

    await wrapper.setProps({
      group: {
        ...current,
        suggested_tag_keys: [
          suggestion('codex_max', 'match', 99, '新建议命中 Max', '{"group_name":"Max"}'),
        ],
      },
    })

    const confirmed = wrapper.find('[data-confirmed-tags]')
    expect(confirmed.text()).toContain('Codex Plus')
    expect(confirmed.text()).not.toContain('Codex Max')
    expect(current.confirmed_tag_keys).toEqual(['codex_plus'])
    expect(wrapper.text()).toContain('建议新增 Codex Max')
    expect(wrapper.text()).toContain('确认独有 Codex Plus')
  })

  it('没有建议时说明没写声明不等于不匹配', () => {
    const wrapper = mount(GroupClassificationSummary, {
      props: { group: group({ confirmed_tag_keys: [], suggested_tag_keys: [] }), tags },
    })
    expect(wrapper.text()).toContain('暂无建议')
    expect(wrapper.text()).toContain('没写声明不等于不匹配')
  })
})
