import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import type { GroupInfo, TagItem } from '@/api/catalog'
import ClassificationEditor from './ClassificationEditor.vue'

const tags: TagItem[] = [
  { key: 'codex_plus', name: 'Codex Plus', category_key: 'codex', active: true },
  { key: 'codex_pro', name: 'Codex Pro', category_key: 'codex', active: true },
  { key: 'claude_max', name: 'Claude Max', category_key: 'claude', active: true },
]

function group(overrides: Partial<GroupInfo> = {}): GroupInfo {
  return {
    id: 'g1',
    name: 'Plus',
    description: 'Codex Plus 分组',
    category_key: null,
    confirmed_tag_keys: [],
    suggested_tag_keys: [],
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

  it('选择分类后只显示该分类的标签，提交使用稳定键', async () => {
    const wrapper = mount(ClassificationEditor, {
      props: { group: group(), categories: ['codex', 'claude'], tags },
    })

    await wrapper.findAll('input[type="radio"]')[0]!.setValue(true)

    const checkboxes = wrapper.findAll('[role="checkbox"]')
    expect(checkboxes).toHaveLength(2)

    await checkboxes[0]!.trigger('click')
    await wrapper.find('form').trigger('submit')

    expect(wrapper.emitted('save')).toEqual([
      [{ categoryKey: 'codex', tagKeys: ['codex_plus'] }],
    ])
  })

  it('已确认标签默认选中；切换分类会去掉不属于新分类的标签', async () => {
    const wrapper = mount(ClassificationEditor, {
      props: {
        group: group({ category_key: 'codex', confirmed_tag_keys: ['codex_plus'] }),
        categories: ['codex', 'claude'],
        tags,
      },
    })

    const checkboxes = wrapper.findAll('[role="checkbox"]')
    expect(checkboxes[0]!.attributes('aria-checked')).toBe('true')

    await wrapper.findAll('input[type="radio"]')[1]!.setValue(true)
    expect(wrapper.findAll('[role="checkbox"]')).toHaveLength(1)
    expect(wrapper.find('[role="checkbox"]').attributes('aria-checked')).toBe('false')
  })

  it('没有可用分类时提示先去创建标签', () => {
    const wrapper = mount(ClassificationEditor, {
      props: { group: group(), categories: [], tags: [] },
    })
    expect(wrapper.text()).toContain('还没有可用的用途分类')
  })
})
