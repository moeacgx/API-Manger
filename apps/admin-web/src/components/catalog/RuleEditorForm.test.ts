import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import type { TaxonomyRule } from '@/api/taxonomy'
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
    exclude_prompt: '',
    positive_examples: ['Codex Plus 分组'],
    negative_examples: ['Codex Free'],
    active: false,
  },
}

function create(props: Record<string, unknown> = {}) {
  return mount(RuleEditorForm, { props: { mode: 'create', categories: ['codex', 'claude'], ...props } })
}

describe('规则表单：新增', () => {
  it('稳定键格式不对、缺显示名时不提交，并在字段旁说明', async () => {
    const wrapper = create()
    await wrapper.get('#rule-key').setValue('Bad Key')
    await wrapper.get('form').trigger('submit')
    expect(wrapper.emitted('submit')).toBeUndefined()
    expect(wrapper.text()).toContain('小写字母')
    expect(wrapper.text()).toContain('显示名')
  })

  it('细标签必须选择父分类', async () => {
    const wrapper = create()
    await wrapper.get('#rule-key').setValue('codex_pro')
    await wrapper.get('#rule-name').setValue('Codex Pro')
    await wrapper.get('form').trigger('submit')
    expect(wrapper.emitted('submit')).toBeUndefined()
    expect(wrapper.text()).toContain('父分类')
  })

  it('提交：正反例按行拆分并去掉空行，新建默认启用', async () => {
    const wrapper = create()
    await wrapper.get('#rule-key').setValue('codex_pro')
    await wrapper.get('#rule-name').setValue('Codex Pro')
    await wrapper.get('#rule-parent').setValue('codex')
    await wrapper.get('#rule-include-keywords').setValue('pro,专业')
    await wrapper.get('#rule-positive').setValue('甲\n\n 乙 \n')
    await wrapper.get('form').trigger('submit')
    const payload = wrapper.emitted('submit')![0]![0] as Record<string, any>
    expect(payload).toMatchObject({ kind: 'tag', key: 'codex_pro', categoryKey: 'codex' })
    expect(payload.configuration.positive_examples).toEqual(['甲', '乙'])
    expect(payload.configuration.active).toBe(true)
    expect(payload.configuration.include_keywords).toEqual(['pro', '专业'])
    expect(payload.configuration.group_match).toMatchObject({ field: 'both', mode: 'any', priority: 50 })
  })

  it('一级分类没有父分类字段，提交 categoryKey 为 null', async () => {
    const wrapper = create()
    await wrapper.get('input[value=category]').setValue(true)
    expect(wrapper.find('#rule-parent').exists()).toBe(false)
    await wrapper.get('#rule-key').setValue('deepseek')
    await wrapper.get('#rule-name').setValue('DeepSeek')
    await wrapper.get('form').trigger('submit')
    expect(wrapper.emitted('submit')![0]![0]).toMatchObject({ kind: 'category', categoryKey: null })
  })
})

describe('规则表单：编辑', () => {
  it('稳定键和父分类只读，没有输入框，也说明创建后不可改', () => {
    const wrapper = create({ mode: 'edit', rule })
    expect(wrapper.find('#rule-key').exists()).toBe(false)
    expect(wrapper.find('#rule-parent').exists()).toBe(false)
    expect(wrapper.text()).toContain('codex_plus')
    expect(wrapper.text()).toContain('不可修改')
  })

  it('提交只含配置，保留原有启用状态，不带键或父分类字段', async () => {
    const wrapper = create({ mode: 'edit', rule })
    await wrapper.get('#rule-name').setValue('Codex Plus 会员')
    await wrapper.get('form').trigger('submit')
    const payload = wrapper.emitted('submit')![0]![0] as Record<string, any>
    expect(Object.keys(payload)).toEqual(['configuration'])
    expect(payload.configuration.name).toBe('Codex Plus 会员')
    expect(payload.configuration.active).toBe(false)
    expect(payload.configuration.negative_examples).toEqual(['Codex Free'])
  })

  it('保存中禁用提交，错误原地显示', () => {
    const wrapper = create({ mode: 'edit', rule, saving: true, errorText: '版本已变化' })
    expect(wrapper.get('button[type=submit]').attributes('disabled')).toBeDefined()
    expect(wrapper.text()).toContain('版本已变化')
  })
})
