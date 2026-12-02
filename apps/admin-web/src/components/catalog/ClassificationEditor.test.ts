import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import type { GroupInfo, TagItem, TagSuggestion, TagVerdict } from '@/api/catalog'
import ClassificationEditor from './ClassificationEditor.vue'

const tags: TagItem[] = [
  { key: 'codex_plus', name: 'Codex Plus', category_key: 'codex', active: true },
  { key: 'codex_pro', name: 'Codex Pro', category_key: 'codex', active: true },
  { key: 'codex_old', name: 'Codex Old', category_key: 'codex', active: false },
  { key: 'codex_misc', name: 'Codex Misc', category_key: 'codex', active: true },
  { key: 'claude_max', name: 'Claude Max', category_key: 'claude', active: true },
]

function suggestion(key: string, verdict: TagVerdict, confidence = 90): TagSuggestion {
  return {
    key,
    verdict,
    confidence,
    reason: `${key} 的判定理由`,
    evidence: JSON.stringify({ tag_key: key }),
    created_at: '2026-12-01T08:00:00Z',
  }
}

const mixedSuggestions: TagSuggestion[] = [
  suggestion('codex_plus', 'match', 92),
  suggestion('codex_pro', 'no_match', 81),
  suggestion('codex_old', 'match', 70),
  suggestion('claude_max', 'insufficient', 55),
]

function group(overrides: Partial<GroupInfo> = {}): GroupInfo {
  return {
    id: 'g1',
    name: 'Plus',
    description: 'Codex Plus 分组',
    category_key: null,
    confirmed_tag_keys: [],
    suggested_tag_keys: mixedSuggestions,
    lines: [],
    ...overrides,
  }
}

function saveButton(wrapper: ReturnType<typeof mount>) {
  return wrapper.findAll('button').find((button) => button.text().includes('保存分类'))!
}

describe('ClassificationEditor（未分类分组）', () => {
  it('category_key 为 null 时默认不选分类，选择分类后才可保存', async () => {
    const wrapper = mount(ClassificationEditor, {
      props: { group: group(), categories: ['codex', 'claude'], tags },
    })

    const radios = wrapper.findAll('input[type="radio"]')
    expect(radios).toHaveLength(2)
    expect(radios.some((radio) => (radio.element as HTMLInputElement).checked)).toBe(false)
    expect(saveButton(wrapper).attributes('disabled')).toBeDefined()

    await radios[0]!.setValue(true)
    expect(saveButton(wrapper).attributes('disabled')).toBeUndefined()
  })

  it('只把 active 的 positive match 作为候选，no_match、insufficient 与无建议标签都不出现', async () => {
    const wrapper = mount(ClassificationEditor, {
      props: { group: group(), categories: ['codex', 'claude'], tags },
    })

    await wrapper.findAll('input[type="radio"]')[0]!.setValue(true)

    // codex_plus 是 active + match；codex_old 虽 match 但已停用；
    // codex_pro 是 no_match；codex_misc 没有建议。
    const checkboxes = wrapper.findAll('[role="checkbox"]')
    expect(checkboxes).toHaveLength(1)
    expect(wrapper.text()).toContain('Codex Plus')
    expect(wrapper.text()).not.toContain('Codex Pro')
    expect(wrapper.text()).not.toContain('Codex Old')
    expect(wrapper.text()).not.toContain('Codex Misc')

    await checkboxes[0]!.trigger('click')
    await wrapper.find('form').trigger('submit')

    expect(wrapper.emitted('save')).toEqual([
      [{ categoryKey: 'codex', tagKeys: ['codex_plus'] }],
    ])
  })

  it('已确认标签保留历史：即使最新建议为 no_match，确认值仍显示且不会被当成新建议', async () => {
    const wrapper = mount(ClassificationEditor, {
      props: {
        group: group({
          category_key: 'codex',
          confirmed_tag_keys: ['codex_plus'],
          suggested_tag_keys: [
            suggestion('codex_plus', 'no_match', 88),
            suggestion('codex_pro', 'match', 91),
          ],
        }),
        categories: ['codex'],
        tags,
      },
    })

    const checkboxes = wrapper.findAll('[role="checkbox"]')
    expect(checkboxes.map((item) => item.attributes('aria-checked'))).toEqual(['true', 'false'])
    expect(wrapper.text()).toContain('Codex Plus')
    expect(wrapper.text()).toContain('Codex Pro')
  })

  it('切换分类会去掉不属于新分类的已选标签，且没有匹配建议时不给候选', async () => {
    const wrapper = mount(ClassificationEditor, {
      props: {
        group: group({
          category_key: 'codex',
          confirmed_tag_keys: ['codex_plus'],
          suggested_tag_keys: [suggestion('codex_plus', 'match', 92)],
        }),
        categories: ['codex', 'claude'],
        tags,
      },
    })

    expect(wrapper.findAll('[role="checkbox"]')).toHaveLength(1)

    await wrapper.findAll('input[type="radio"]')[1]!.setValue(true)
    expect(wrapper.findAll('[role="checkbox"]')).toHaveLength(0)
    expect(wrapper.text()).toContain('当前分类没有可确认的匹配建议')

    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')).toEqual([[{ categoryKey: 'claude', tagKeys: [] }]])
  })

  it('没有可用分类时提示先去创建标签', () => {
    const wrapper = mount(ClassificationEditor, {
      props: { group: group({ suggested_tag_keys: [] }), categories: [], tags: [] },
    })
    expect(wrapper.text()).toContain('还没有可用的用途分类')
  })
})
