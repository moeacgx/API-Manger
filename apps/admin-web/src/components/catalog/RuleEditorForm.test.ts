import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import type { RuleConfiguration, TaxonomyRule } from '@/api/taxonomy'
import RuleEditorForm from './RuleEditorForm.vue'

const rule: TaxonomyRule = {
  kind: 'tag',
  key: 'codex_plus',
  category_key: 'codex',
  version: 2,
  configuration: {
    name: 'Codex Plus',
    description: '带 Plus 的线路',
    include_keywords: ['plus'],
    exclude_keywords: ['free'],
    match_prompt: '名称写明 Plus',
    exclude_prompt: '排除免费线路',
    positive_examples: ['Codex Plus 分组'],
    negative_examples: ['Codex Free'],
    active: false,
  },
}

function create(props: Record<string, unknown> = {}) {
  return mount(RuleEditorForm, { props: { mode: 'create', categories: ['codex', 'claude'], ...props } })
}

describe('标签表单的逐步填写', () => {
  it('先选择范围，开始时只展示范围名称', async () => {
    const wrapper = create()
    expect(wrapper.find('#rule-key').exists()).toBe(false)
    expect(wrapper.find('#rule-name').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('稳定键')
    expect(wrapper.text()).not.toContain('细标签')
    await wrapper.get('[data-category="codex"]').trigger('click')
    expect(wrapper.find('#rule-name').exists()).toBe(true)
    expect(wrapper.text()).toContain('Codex')
  })

  it('名称和匹配词必填，确认前不提交', async () => {
    const wrapper = create({ initialCategory: 'codex' })
    await wrapper.get('form').trigger('submit')
    expect(wrapper.text()).toContain('请填写标签名称')
    expect(wrapper.text()).toContain('请填写至少一个匹配词')
    expect(wrapper.emitted('submit')).toBeUndefined()
  })

  it('只匹配范围内的词，内部 ID 在同一草稿重试时保持不变', async () => {
    const wrapper = create({ initialCategory: 'codex' })
    await wrapper.get('#rule-name').setValue('Pro')
    await wrapper.get('#rule-include-keywords').setValue('pro,专业')
    await wrapper.get('#rule-positive').setValue('甲\n\n 乙 \n')
    await wrapper.get('form').trigger('submit')
    expect(wrapper.emitted('submit')).toBeUndefined()
    await wrapper.get('form').trigger('submit')
    await wrapper.get('form').trigger('submit')
    const payload = wrapper.emitted('submit')![0]![0] as {
      key: string
      configuration: RuleConfiguration
    }
    expect(payload.key).toMatch(/^r_[0-9a-f]{32}$/)
    expect(wrapper.text()).not.toContain(payload.key)
    expect(payload).toMatchObject({ kind: 'tag', categoryKey: 'codex' })
    expect(payload.configuration.positive_examples).toEqual(['甲', '乙'])
    expect(payload.configuration.include_keywords).toEqual(['pro', '专业'])
    expect(payload.configuration.group_match).toEqual({ scope: [], field: 'both', mode: 'any', priority: 50 })
    expect(wrapper.emitted('submit')![1]![0]).toEqual(payload)
  })

  it('同名草稿使用不同 ID，范围名称也可独立创建', async () => {
    const first = create({ createKind: 'category' })
    const second = create({ createKind: 'category' })
    for (const wrapper of [first, second]) {
      await wrapper.get('#rule-name').setValue('DeepSeek')
      await wrapper.get('form').trigger('submit')
      await wrapper.get('form').trigger('submit')
    }
    const payload = first.emitted('submit')![0]![0] as { key: string }
    expect(payload).toMatchObject({ kind: 'category', categoryKey: null })
    expect(payload.key).not.toEqual((second.emitted('submit')![0]![0] as { key: string }).key)
  })

  it('自定义范围显示名称，内部标识不作为可见文字', async () => {
    const category = { ...rule, kind: 'category' as const, key: 'r_hidden_scope', category_key: null,
      configuration: { ...rule.configuration, name: '我的平台', active: true } }
    const wrapper = create({ rules: [category] })
    expect(wrapper.text()).toContain('我的平台')
    expect(wrapper.text()).not.toContain(category.key)
    await wrapper.get('[data-category="r_hidden_scope"]').trigger('click')
    expect(wrapper.text()).toContain('我的平台')
  })
})

describe('历史标签编辑', () => {
  it('隐藏内部标识，只提交配置并保留旧规则的所有条件', async () => {
    const wrapper = create({ mode: 'edit', rule })
    expect(wrapper.find('#rule-key').exists()).toBe(false)
    expect(wrapper.find('#rule-parent').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('codex_plus')
    await wrapper.get('#rule-name').setValue('Codex Plus 会员')
    await wrapper.get('form').trigger('submit')
    await wrapper.get('form').trigger('submit')
    expect(wrapper.emitted('submit')![0]![0]).toEqual({
      configuration: { ...rule.configuration, name: 'Codex Plus 会员' },
    })
  })

  it('返回修改后重建确认内容，保留输入', async () => {
    const wrapper = create({ mode: 'edit', rule })
    await wrapper.get('form').trigger('submit')
    await wrapper.get('[data-action="previous-step"]').trigger('click')
    expect((wrapper.get('#rule-name').element as HTMLInputElement).value).toBe('Codex Plus')
    expect((wrapper.get('#rule-exclude-keywords').element as HTMLTextAreaElement).value).toBe('free')
  })

  it('保存中禁用提交，错误原地显示', () => {
    const wrapper = create({ mode: 'edit', rule, saving: true, errorText: '版本已变化' })
    expect(wrapper.get('button[type=submit]').attributes('disabled')).toBeDefined()
    expect(wrapper.text()).toContain('版本已变化')
  })
})
