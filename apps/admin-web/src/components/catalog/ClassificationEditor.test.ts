import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import { CatalogApiError } from '@/api/catalog'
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
    version: 3,
    lines: [],
    ...overrides,
  }
}

type Wrapper = ReturnType<typeof mount>

function mountEditor(g: GroupInfo = group(), extra: Record<string, unknown> = {}) {
  return mount(ClassificationEditor, {
    props: { group: g, categories: ['codex', 'claude'], tags, ...extra },
  })
}

function buttonByText(wrapper: Wrapper, text: string) {
  return wrapper.findAll('button').find((button) => button.text().includes(text))
}

function saveButton(wrapper: Wrapper) {
  return buttonByText(wrapper, '保存分类')!
}

function radioFor(wrapper: Wrapper, label: string) {
  const found = wrapper
    .findAll('label')
    .find((item) => item.text().trim() === label && item.find('input[type="radio"]').exists())
  return found!.find('input[type="radio"]')
}

function checkboxFor(wrapper: Wrapper, key: string) {
  return wrapper.find(`[data-tag-key="${key}"] [role="checkbox"]`)
}

function tagCard(wrapper: Wrapper, key: string) {
  return wrapper.find(`[data-tag-key="${key}"]`)
}

describe('ClassificationEditor：用途与细标签', () => {
  it('当前用途下所有启用的稳定标签都可选；建议不自动勾选，停用且未确认的标签不出现', async () => {
    const wrapper = mountEditor()

    await radioFor(wrapper, 'codex').setValue(true)

    const keys = wrapper.findAll('[data-tag-key]').map((card) => card.attributes('data-tag-key'))
    expect(keys).toEqual(['codex_plus', 'codex_pro', 'codex_misc'])
    expect(
      wrapper.findAll('[role="checkbox"]').map((item) => item.attributes('aria-checked')),
    ).toEqual(['false', 'false', 'false'])
  })

  it('每个选项单独标出 Agent 建议；否定、证据不足与无建议都用文字写明', async () => {
    const wrapper = mountEditor(group({ suggested_tag_keys: mixedSuggestions }))
    await radioFor(wrapper, 'codex').setValue(true)

    expect(tagCard(wrapper, 'codex_plus').text()).toContain('Agent 建议：匹配 · 置信度 92%')
    expect(tagCard(wrapper, 'codex_pro').text()).toContain('Agent 建议：不匹配 · 置信度 81%')
    expect(tagCard(wrapper, 'codex_misc').text()).toContain('无 Agent 建议')
    expect(tagCard(wrapper, 'codex_plus').text()).toContain('未采纳 Agent 匹配建议')

    await radioFor(wrapper, 'claude').setValue(true)
    expect(tagCard(wrapper, 'claude_max').text()).toContain('Agent 建议：证据不足 · 置信度 55%')
  })

  it('无建议的分组：手动加同用途标签，并标明是手动添加', async () => {
    const wrapper = mountEditor(group({ suggested_tag_keys: [] }))
    await radioFor(wrapper, 'codex').setValue(true)

    await checkboxFor(wrapper, 'codex_misc').trigger('click')

    expect(tagCard(wrapper, 'codex_misc').text()).toContain('手动添加：没有 Agent 建议')
    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')).toEqual([
      [{ categoryKey: 'codex', tagKeys: ['codex_misc'], expectedVersion: 3 }],
    ])
  })

  it('管理员可以主动覆盖相反建议，并写明覆盖了哪种建议', async () => {
    const wrapper = mountEditor()
    await radioFor(wrapper, 'codex').setValue(true)

    await checkboxFor(wrapper, 'codex_pro').trigger('click')
    expect(tagCard(wrapper, 'codex_pro').text()).toContain('已覆盖 Agent 建议（不匹配）')

    await checkboxFor(wrapper, 'codex_plus').trigger('click')
    expect(tagCard(wrapper, 'codex_plus').text()).toContain('已采纳 Agent 建议')

    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')).toEqual([
      [{ categoryKey: 'codex', tagKeys: ['codex_pro', 'codex_plus'], expectedVersion: 3 }],
    ])
  })

  it('证据不足的建议同样可覆盖，不会因为建议而被拦住或自动勾选', async () => {
    const wrapper = mountEditor(group({ category_key: 'claude' }))
    expect(checkboxFor(wrapper, 'claude_max').attributes('aria-checked')).toBe('false')

    await checkboxFor(wrapper, 'claude_max').trigger('click')
    expect(tagCard(wrapper, 'claude_max').text()).toContain('已覆盖 Agent 建议（证据不足）')
  })

  it('已确认且停用的标签：显示在列表里，可保持提交', async () => {
    const wrapper = mountEditor(
      group({ category_key: 'codex', confirmed_tag_keys: ['codex_old', 'codex_plus'] }),
    )

    expect(wrapper.findAll('[data-tag-key]').map((card) => card.attributes('data-tag-key'))).toEqual([
      'codex_plus',
      'codex_pro',
      'codex_old',
      'codex_misc',
    ])
    expect(checkboxFor(wrapper, 'codex_old').attributes('aria-checked')).toBe('true')
    expect(tagCard(wrapper, 'codex_old').text()).toContain('已停用')
    expect(tagCard(wrapper, 'codex_old').text()).toContain('可保持，也可移除；移除后不能重新加入')

    await checkboxFor(wrapper, 'codex_pro').trigger('click')
    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')![0]![0]).toMatchObject({
      tagKeys: ['codex_old', 'codex_plus', 'codex_pro'],
    })
  })

  it('已确认且停用的标签移除后不能重新加入', async () => {
    const wrapper = mountEditor(group({ category_key: 'codex', confirmed_tag_keys: ['codex_old'] }))

    await checkboxFor(wrapper, 'codex_old').trigger('click')
    expect(checkboxFor(wrapper, 'codex_old').attributes('aria-checked')).toBe('false')
    expect(checkboxFor(wrapper, 'codex_old').attributes('disabled')).toBeDefined()
    expect(tagCard(wrapper, 'codex_old').text()).toContain('停用标签不能重新加入')

    await checkboxFor(wrapper, 'codex_old').trigger('click')
    expect(checkboxFor(wrapper, 'codex_old').attributes('aria-checked')).toBe('false')

    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')).toEqual([
      [{ categoryKey: 'codex', tagKeys: [], expectedVersion: 3 }],
    ])
  })

  it('切换用途去掉不属于新用途的标签；切回后停用标签也不能重新加入', async () => {
    const wrapper = mountEditor(
      group({ category_key: 'codex', confirmed_tag_keys: ['codex_plus', 'codex_old'] }),
    )

    await radioFor(wrapper, 'claude').setValue(true)
    expect(wrapper.findAll('[data-tag-key]').map((card) => card.attributes('data-tag-key'))).toEqual([
      'claude_max',
    ])
    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')).toEqual([
      [{ categoryKey: 'claude', tagKeys: [], expectedVersion: 3 }],
    ])

    await radioFor(wrapper, 'codex').setValue(true)
    expect(checkboxFor(wrapper, 'codex_plus').attributes('aria-checked')).toBe('false')
    expect(checkboxFor(wrapper, 'codex_old').attributes('aria-checked')).toBe('false')
    expect(checkboxFor(wrapper, 'codex_old').attributes('disabled')).toBeDefined()
  })

  it('“待判断”：提交显式 null，清空细标签，不改建议与分组描述', async () => {
    const g = group({ category_key: 'codex', confirmed_tag_keys: ['codex_plus', 'codex_old'] })
    const before = JSON.stringify(g)
    const wrapper = mountEditor(g)

    await radioFor(wrapper, '待判断').setValue(true)
    expect(wrapper.findAll('[role="checkbox"]')).toHaveLength(0)
    expect(wrapper.find('[data-testid="category-state"]').text()).toContain('待判断')
    expect(wrapper.find('[data-testid="category-state"]').text()).toContain('提交 null')

    await wrapper.find('form').trigger('submit')
    const payload = wrapper.emitted('save')![0]![0] as { categoryKey: unknown; tagKeys: string[] }
    expect(payload).toEqual({ categoryKey: null, tagKeys: [], expectedVersion: 3 })
    expect(payload.categoryKey).toBeNull()
    expect(JSON.stringify(g)).toBe(before)
  })

  it('未分类分组默认就在“待判断”，没有改动时不能保存；选了用途才可保存', async () => {
    const wrapper = mountEditor()

    expect((radioFor(wrapper, '待判断').element as HTMLInputElement).checked).toBe(true)
    expect(saveButton(wrapper).attributes('disabled')).toBeDefined()
    expect(wrapper.find('[data-testid="save-blocker"]').text()).toContain('没有改动')

    await radioFor(wrapper, 'codex').setValue(true)
    expect(saveButton(wrapper).attributes('disabled')).toBeUndefined()
  })

  it('没有任何用途分类时提示先去创建标签', () => {
    const wrapper = mount(ClassificationEditor, {
      props: { group: group({ suggested_tag_keys: [] }), categories: [], tags: [] },
    })
    expect(wrapper.text()).toContain('还没有可用的用途分类')
  })

  it('键盘与非颜色状态：单选用原生 radio 组，复选框有名称，状态都带文字', async () => {
    const wrapper = mountEditor(group({ category_key: 'codex', confirmed_tag_keys: ['codex_old'] }))

    const radios = wrapper.findAll('input[type="radio"]')
    expect(radios.every((radio) => radio.attributes('name') === 'group-category')).toBe(true)
    expect(
      wrapper.findAll('[role="checkbox"]').every((box) => Boolean(box.attributes('aria-label'))),
    ).toBe(true)
    expect(checkboxFor(wrapper, 'codex_old').attributes('aria-label')).toBe('Codex Old（codex_old）')

    // 复选框是原生 button（可 Tab 聚焦、空格切换），单选是原生 radio（方向键切换）。
    expect(checkboxFor(wrapper, 'codex_plus').element.tagName).toBe('BUTTON')

    expect(wrapper.text()).toContain('已停用')
    expect(wrapper.text()).toContain('Agent 建议：匹配')
    expect(wrapper.text()).toContain('当前选择：')
  })
})

describe('ClassificationEditor：版本快照与冲突', () => {
  it('提交 expected_version 取打开编辑器时的快照', async () => {
    const wrapper = mountEditor(group({ version: 5 }))
    await radioFor(wrapper, 'codex').setValue(true)
    expect(wrapper.find('[data-testid="draft-version"]').text()).toContain('v5')

    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')![0]![0]).toMatchObject({ expectedVersion: 5 })
  })

  it.each([undefined, null, 0, 1.5])('版本缺失或不可用（%s）：禁用保存，提交也不发出', async (version) => {
    const wrapper = mountEditor(group({ version: version as unknown as number }))
    await radioFor(wrapper, 'codex').setValue(true)

    expect(saveButton(wrapper).attributes('disabled')).toBeDefined()
    expect(wrapper.find('[data-testid="missing-version"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="save-blocker"]').text()).toContain('没有可用的版本号')
    expect(buttonByText(wrapper, '重新读取最新版本')).toBeTruthy()

    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')).toBeUndefined()
  })

  it('详情被后台刷新成新版本：草稿与基线版本不变，不偷偷换版本；保存被拦下并提示', async () => {
    const wrapper = mountEditor(group({ category_key: 'codex', confirmed_tag_keys: ['codex_plus'] }))
    await checkboxFor(wrapper, 'codex_pro').trigger('click')

    await wrapper.setProps({
      group: group({
        category_key: 'claude',
        confirmed_tag_keys: ['claude_max'],
        version: 4,
      }),
    })

    expect(wrapper.find('[data-testid="draft-version"]').text()).toContain('v3')
    expect((radioFor(wrapper, 'codex').element as HTMLInputElement).checked).toBe(true)
    expect(checkboxFor(wrapper, 'codex_pro').attributes('aria-checked')).toBe('true')
    expect(checkboxFor(wrapper, 'codex_plus').attributes('aria-checked')).toBe('true')
    expect(wrapper.find('[data-testid="stale-version"]').text()).toContain('v4')
    expect(saveButton(wrapper).attributes('disabled')).toBeDefined()

    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')).toBeUndefined()
  })

  it('409：原地显示冲突说明，保留草稿、禁用保存，不自动重试或重新读取', async () => {
    const wrapper = mountEditor(group({ category_key: 'codex', confirmed_tag_keys: [] }))
    await checkboxFor(wrapper, 'codex_pro').trigger('click')
    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')).toHaveLength(1)

    await wrapper.setProps({ error: new CatalogApiError('conflict', 409, '分类已被修改') })

    const alert = wrapper.find('[data-testid="conflict-alert"]')
    expect(alert.attributes('role')).toBe('alert')
    expect(alert.text()).toContain('版本冲突')
    expect(alert.text()).toContain('分类已被修改')
    expect(alert.text()).toContain('不会自动重试')
    expect(checkboxFor(wrapper, 'codex_pro').attributes('aria-checked')).toBe('true')
    expect(saveButton(wrapper).attributes('disabled')).toBeDefined()

    await wrapper.find('form').trigger('submit')
    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')).toHaveLength(1)
    expect(wrapper.emitted('reload')).toBeUndefined()
  })

  it('冲突后显式重新读取 → 以最新版本重新编辑：旧草稿作参考，新的保存带新版本', async () => {
    const wrapper = mountEditor(group({ category_key: 'codex', confirmed_tag_keys: [] }))
    await checkboxFor(wrapper, 'codex_pro').trigger('click')
    await wrapper.setProps({ error: new CatalogApiError('conflict', 409, '分类已被修改') })

    // 还没读取过：不能直接换基线。
    expect(buttonByText(wrapper, '以最新版本重新编辑')).toBeUndefined()

    await buttonByText(wrapper, '重新读取最新版本')!.trigger('click')
    expect(wrapper.emitted('reload')).toHaveLength(1)

    await wrapper.setProps({ refreshing: true })
    expect(buttonByText(wrapper, '正在重新读取')!.attributes('disabled')).toBeDefined()
    await wrapper.setProps({
      refreshing: false,
      group: group({ category_key: 'codex', confirmed_tag_keys: ['codex_plus'], version: 4 }),
    })

    // 读取完成，但草稿仍是旧的，保存仍被拦住。
    expect(checkboxFor(wrapper, 'codex_pro').attributes('aria-checked')).toBe('true')
    expect(checkboxFor(wrapper, 'codex_plus').attributes('aria-checked')).toBe('false')
    expect(saveButton(wrapper).attributes('disabled')).toBeDefined()

    await buttonByText(wrapper, '以最新版本重新编辑')!.trigger('click')

    expect(wrapper.find('[data-testid="draft-version"]').text()).toContain('v4')
    expect(wrapper.find('[data-testid="conflict-alert"]').exists()).toBe(false)
    expect(checkboxFor(wrapper, 'codex_plus').attributes('aria-checked')).toBe('true')
    expect(checkboxFor(wrapper, 'codex_pro').attributes('aria-checked')).toBe('false')
    const reference = wrapper.find('[data-testid="reference-draft"]')
    expect(reference.text()).toContain('基于 v3')
    expect(reference.text()).toContain('Codex Pro')
    expect(wrapper.emitted('save')).toBeUndefined()

    await checkboxFor(wrapper, 'codex_misc').trigger('click')
    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')).toEqual([
      [{ categoryKey: 'codex', tagKeys: ['codex_plus', 'codex_misc'], expectedVersion: 4 }],
    ])
  })

  it('重新读取后版本没变：仍可显式重新编辑，并说明版本未变化', async () => {
    const wrapper = mountEditor(group({ category_key: 'codex' }))
    await checkboxFor(wrapper, 'codex_pro').trigger('click')
    await wrapper.setProps({ error: new CatalogApiError('conflict', 409, '身份冲突') })
    await buttonByText(wrapper, '重新读取最新版本')!.trigger('click')
    await wrapper.setProps({ group: group({ category_key: 'codex' }) })

    expect(wrapper.text()).toContain('版本没有变化（v3）')
    expect(saveButton(wrapper).attributes('disabled')).toBeDefined()
    expect(buttonByText(wrapper, '以最新版本重新编辑')).toBeTruthy()
  })

  it('重新读取失败：原地显示原因，草稿与冲突状态保留', async () => {
    const wrapper = mountEditor(group({ category_key: 'codex' }))
    await checkboxFor(wrapper, 'codex_pro').trigger('click')
    await wrapper.setProps({ error: new CatalogApiError('conflict', 409, '分类已被修改') })
    await buttonByText(wrapper, '重新读取最新版本')!.trigger('click')
    await wrapper.setProps({ refreshError: new CatalogApiError('network') })

    expect(wrapper.find('[data-testid="refresh-error"]').text()).toContain('无法连接后端')
    expect(wrapper.find('[data-testid="conflict-alert"]').exists()).toBe(true)
    expect(checkboxFor(wrapper, 'codex_pro').attributes('aria-checked')).toBe('true')
    expect(buttonByText(wrapper, '重新读取最新版本')!.attributes('disabled')).toBeUndefined()
  })

  it('非冲突的保存失败（如 422）原地显示原因，不当作冲突', async () => {
    const wrapper = mountEditor(group({ category_key: 'codex' }))
    await wrapper.setProps({ error: new CatalogApiError('invalid', 422, '标签不属于该用途') })

    expect(wrapper.find('[data-testid="save-error"]').text()).toContain('标签不属于该用途')
    expect(wrapper.find('[data-testid="conflict-alert"]').exists()).toBe(false)
  })

  it('保存中禁用保存与取消，避免重复提交', async () => {
    const wrapper = mountEditor(group({ category_key: 'codex' }), { saving: true })
    await checkboxFor(wrapper, 'codex_pro').trigger('click')

    const submit = wrapper.find('button[type="submit"]')
    expect(submit.text()).toContain('保存中')
    expect(submit.attributes('disabled')).toBeDefined()
    await wrapper.find('form').trigger('submit')
    expect(wrapper.emitted('save')).toBeUndefined()
  })
})
