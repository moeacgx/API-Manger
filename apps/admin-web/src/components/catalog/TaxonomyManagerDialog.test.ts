import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { CatalogApiError } from '@/api/catalog'
import type { HistoryPage, RuleConfiguration, TaxonomyOverview, TaxonomyRule } from '@/api/taxonomy'
import { useTaxonomy, type TaxonomyApi } from '@/composables/useTaxonomy'
import TaxonomyManagerDialog from './TaxonomyManagerDialog.vue'

function config(name: string, active = true): RuleConfiguration {
  return {
    name,
    description: '',
    include_keywords: [],
    exclude_keywords: [],
    match_prompt: '',
    exclude_prompt: '',
    positive_examples: [],
    negative_examples: [],
    active,
  }
}

const rules: TaxonomyRule[] = [
  { kind: 'category', key: 'codex', category_key: null, version: 1, configuration: config('Codex') },
  { kind: 'tag', key: 'codex_plus', category_key: 'codex', version: 2, configuration: config('Codex Plus') },
  { kind: 'tag', key: 'codex_old', category_key: 'codex', version: 3, configuration: config('Codex 旧版', false) },
]

function overview(): TaxonomyOverview {
  return {
    policy: { version: 5, template: '公共模板正文', rules },
    public_variables: ['tag_key', 'group_name'],
    own_variable: '每项规则仅可引用自己的稳定键',
    provider: 'deterministic_fixture',
    schema: 'catalog.taxonomy.v1',
  }
}

function page(next: number | null): HistoryPage {
  return {
    items: [{ revision: 7, kind: 'tag', rule_key: 'codex_plus', configuration: {}, actor: 'user:1', source: 'installation:cookie:taxonomy.v1', recorded_at: '2026-12-01T00:00:00Z' }],
    next_after_revision: next,
    limit: 100,
  }
}

async function setup() {
  const api = {
    fetchTaxonomy: vi.fn().mockResolvedValue(overview()),
    createTaxonomyRule: vi.fn().mockResolvedValue(undefined),
    updateTaxonomyRule: vi.fn().mockResolvedValue(undefined),
    updateTaxonomyTemplate: vi.fn().mockResolvedValue(undefined),
    fetchTaxonomyHistory: vi.fn().mockResolvedValue(page(null)),
  }
  const taxonomy = useTaxonomy({ api: api as unknown as TaxonomyApi, autoLoad: false })
  await taxonomy.loadOverview()
  await taxonomy.loadHistory()
  const wrapper = mount(TaxonomyManagerDialog, { props: { open: true, taxonomy }, attachTo: document.body })
  await flushPromises()
  return { api, taxonomy, wrapper }
}

const body = () => document.body
const q = <T extends Element>(selector: string) => document.body.querySelector<T>(selector)

afterEach(() => {
  document.body.innerHTML = ''
})

describe('分类配置对话框', () => {
  it('分类下列出细标签，停用的规则标明已停用', async () => {
    const { wrapper } = await setup()
    const text = body().textContent ?? ''
    expect(text).toContain('Codex Plus')
    expect(text).toContain('Codex 旧版')
    expect(text).toContain('已停用')
    wrapper.unmount()
  })

  it('图标按钮都有可访问名称与提示；已停用的规则没有停用按钮', async () => {
    const { wrapper } = await setup()
    const edit = q<HTMLButtonElement>('button[aria-label="编辑 Codex Plus"]')!
    expect(edit.getAttribute('title')).toBeTruthy()
    expect(q('button[aria-label="停用 Codex Plus"]')).not.toBeNull()
    expect(q('button[aria-label="停用 Codex 旧版"]')).toBeNull()
    wrapper.unmount()
  })

  it('停用：只提交 active=false，不删除', async () => {
    const { api, wrapper } = await setup()
    q<HTMLButtonElement>('button[aria-label="停用 Codex Plus"]')!.click()
    await flushPromises()
    expect(api.updateTaxonomyRule).toHaveBeenCalledTimes(1)
    expect(api.updateTaxonomyRule.mock.calls[0]![2].configuration.active).toBe(false)
    wrapper.unmount()
  })

  it('编辑隐藏内部标识，保存带原规则版本', async () => {
    const { api, wrapper } = await setup()
    q<HTMLButtonElement>('button[aria-label="编辑 Codex Plus"]')!.click()
    await flushPromises()
    expect(q('#rule-key')).toBeNull()
    expect(body().textContent).not.toContain('codex_plus')
    const name = q<HTMLInputElement>('#rule-name')!
    name.value = 'Codex Plus 会员'
    name.dispatchEvent(new Event('input'))
    q<HTMLFormElement>('form[aria-label="编辑标签"]')!.dispatchEvent(new Event('submit', { cancelable: true }))
    await flushPromises()
    q<HTMLFormElement>('form[aria-label="编辑标签"]')!.dispatchEvent(new Event('submit', { cancelable: true }))
    await flushPromises()
    expect(api.updateTaxonomyRule.mock.calls[0]![2].expected_version).toBe(2)
    expect(api.updateTaxonomyRule.mock.calls[0]![2].configuration.name).toBe('Codex Plus 会员')
    wrapper.unmount()
  })

  it('新增入口先选择范围，内部标识没有输入框', async () => {
    const { wrapper } = await setup()
    q<HTMLButtonElement>('button[data-action="new-rule"]')!.click()
    await flushPromises()
    expect(q('#rule-key')).toBeNull()
    expect(q('[data-category="codex"]')).not.toBeNull()
    expect(q('#rule-name')).toBeNull()
    wrapper.unmount()
  })

  it('公共模板：保存带政策版本；变量只读列出，说明预览不写入', async () => {
    const { api, wrapper } = await setup()
    expect(body().textContent).toContain('group_name')
    expect(body().textContent).toContain('只读')
    q<HTMLButtonElement>('button[data-action="save-template"]')!.click()
    await flushPromises()
    expect(api.updateTaxonomyTemplate.mock.calls[0]![0]).toEqual({ expected_version: 5, template: '公共模板正文' })
    wrapper.unmount()
  })

  it('409：失败原地说明，不自动重读', async () => {
    const { api, wrapper } = await setup()
    api.updateTaxonomyTemplate.mockRejectedValueOnce(new CatalogApiError('conflict', 409, '政策版本已变化'))
    q<HTMLButtonElement>('button[data-action="save-template"]')!.click()
    await flushPromises()
    expect(body().textContent).toContain('政策版本已变化')
    expect(api.fetchTaxonomy).toHaveBeenCalledTimes(1)
    wrapper.unmount()
  })

  it('版本历史：可加载更多', async () => {
    const { api, taxonomy, wrapper } = await setup()
    api.fetchTaxonomyHistory.mockResolvedValueOnce(page(7))
    await taxonomy.loadHistory()
    await flushPromises()
    api.fetchTaxonomyHistory.mockResolvedValueOnce(page(null))
    q<HTMLButtonElement>('button[data-action="more-revisions"]')!.click()
    await flushPromises()
    expect(api.fetchTaxonomyHistory.mock.calls.at(-1)![0]).toBe(7)
    wrapper.unmount()
  })
})
