import { describe, expect, it, vi } from 'vitest'
import { CatalogApiError } from '@/api/catalog'
import type {
  HistoryPage,
  RuleConfiguration,
  TaxonomyOverview,
  TaxonomyRule,
} from '@/api/taxonomy'
import { useTaxonomy, type TaxonomyApi } from './useTaxonomy'

const configuration: RuleConfiguration = {
  name: 'Codex Plus',
  description: '带 Plus 的 Codex 线路',
  include_keywords: [],
  exclude_keywords: [],
  match_prompt: '名称写明 Plus',
  exclude_prompt: '',
  positive_examples: ['Codex Plus 分组'],
  negative_examples: [],
  active: true,
}

function rule(over: Partial<TaxonomyRule> = {}): TaxonomyRule {
  return { kind: 'tag', key: 'codex_plus', category_key: 'codex', version: 2, configuration, ...over }
}

function overview(version = 5, rules: TaxonomyRule[] = [rule()]): TaxonomyOverview {
  return {
    policy: { version, template: '公共模板', rules },
    public_variables: ['tag_key'],
    own_variable: '每项规则仅可引用自己的稳定键',
    provider: 'deterministic_fixture',
    schema: 'catalog.taxonomy.v1',
  }
}

function page(revisions: number[], next: number | null): HistoryPage {
  return {
    items: revisions.map((revision) => ({
      revision,
      kind: 'tag',
      rule_key: 'codex_plus',
      configuration: {},
      actor: 'user:1',
      source: 'installation:cookie:taxonomy.v1',
      recorded_at: '2026-12-01T00:00:00Z',
    })),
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
    fetchTaxonomyHistory: vi.fn().mockResolvedValue(page([1, 2], null)),
  }
  const taxonomy = useTaxonomy({ api: api as unknown as TaxonomyApi, autoLoad: false })
  await taxonomy.loadOverview()
  return { api, taxonomy }
}

describe('分类配置状态', () => {
  it('读取政策后按种类整理规则，停用的规则也保留', async () => {
    const { taxonomy } = await setup()
    expect(taxonomy.policyVersion.value).toBe(5)
    expect(taxonomy.overview.value.phase).toBe('ready')
    expect(taxonomy.rules.value.map((entry) => entry.key)).toEqual(['codex_plus'])
  })

  it('创建规则：带当前政策版本，成功后重读政策与历史', async () => {
    const { api, taxonomy } = await setup()
    const result = await taxonomy.createRule('tag', 'codex_pro', 'codex', configuration)
    expect(result.ok).toBe(true)
    expect(api.createTaxonomyRule.mock.calls[0]![0]).toEqual({
      expected_policy_version: 5,
      kind: 'tag',
      key: 'codex_pro',
      category_key: 'codex',
      configuration,
    })
    expect(api.fetchTaxonomy).toHaveBeenCalledTimes(2)
    expect(api.fetchTaxonomyHistory).toHaveBeenCalledTimes(1)
  })

  it('编辑规则：带规则版本；请求里没有稳定键或父分类', async () => {
    const { api, taxonomy } = await setup()
    await taxonomy.updateRule(rule(), { ...configuration, name: 'Codex Plus 会员' })
    expect(api.updateTaxonomyRule.mock.calls[0]!.slice(0, 3)).toEqual([
      'tag',
      'codex_plus',
      { expected_version: 2, configuration: { ...configuration, name: 'Codex Plus 会员' } },
    ])
  })

  it('停用：只把 active 改为 false，其余配置原样保留，不删除', async () => {
    const { api, taxonomy } = await setup()
    await taxonomy.deactivate(rule())
    expect(api.updateTaxonomyRule.mock.calls[0]![2]).toEqual({
      expected_version: 2,
      configuration: { ...configuration, active: false },
    })
  })

  it('修改公共模板：带政策版本', async () => {
    const { api, taxonomy } = await setup()
    await taxonomy.updateTemplate('新的公共模板')
    expect(api.updateTaxonomyTemplate.mock.calls[0]![0]).toEqual({
      expected_version: 5,
      template: '新的公共模板',
    })
  })

  it('409：保留失败原因，不自动重读也不自动重试，人工重读后才清除', async () => {
    const { api, taxonomy } = await setup()
    api.updateTaxonomyRule.mockRejectedValueOnce(new CatalogApiError('conflict', 409, '版本已变化', 'conflict'))
    const result = await taxonomy.updateRule(rule(), configuration)
    expect(result.ok).toBe(false)
    expect(taxonomy.failure.value?.scope).toBe('rule:tag:codex_plus')
    expect(api.updateTaxonomyRule).toHaveBeenCalledTimes(1)
    expect(api.fetchTaxonomy).toHaveBeenCalledTimes(1)
    api.fetchTaxonomy.mockResolvedValueOnce(overview(6))
    await taxonomy.loadOverview()
    expect(taxonomy.policyVersion.value).toBe(6)
    expect(taxonomy.failure.value).toBeNull()
  })

  it('422 模板或字段错误：原样保留失败，不改变政策版本', async () => {
    const { api, taxonomy } = await setup()
    api.createTaxonomyRule.mockRejectedValueOnce(new CatalogApiError('invalid', 422, '未知变量 {{x}}'))
    await taxonomy.createRule('tag', 'bad_tag', 'codex', configuration)
    expect(taxonomy.failure.value?.scope).toBe('create')
    expect(taxonomy.policyVersion.value).toBe(5)
  })

  it('写入进行中不发第二个写请求', async () => {
    const { api, taxonomy } = await setup()
    let release: () => void = () => {}
    api.updateTaxonomyTemplate.mockReturnValue(new Promise<void>((resolve) => (release = resolve)))
    const first = taxonomy.updateTemplate('甲')
    const second = await taxonomy.updateTemplate('乙')
    expect(second.ok).toBe(false)
    release()
    await first
    expect(api.updateTaxonomyTemplate).toHaveBeenCalledTimes(1)
  })

  it('没有政策版本时不发写请求', async () => {
    const { api, taxonomy } = await setup()
    api.fetchTaxonomy.mockRejectedValueOnce(new CatalogApiError('network'))
    await taxonomy.loadOverview()
    const result = await taxonomy.updateTemplate('x')
    expect(result.ok).toBe(false)
    expect(api.updateTaxonomyTemplate).not.toHaveBeenCalled()
  })

  it('版本历史按 after_revision 游标翻页并追加', async () => {
    const { api, taxonomy } = await setup()
    api.fetchTaxonomyHistory.mockResolvedValueOnce(page([1, 2], 2))
    await taxonomy.loadHistory()
    api.fetchTaxonomyHistory.mockResolvedValueOnce(page([3], null))
    await taxonomy.loadMoreHistory()
    expect(api.fetchTaxonomyHistory.mock.calls[1]![0]).toBe(2)
    expect(taxonomy.history.value.items.map((entry) => entry.revision)).toEqual([1, 2, 3])
    await taxonomy.loadMoreHistory()
    expect(api.fetchTaxonomyHistory).toHaveBeenCalledTimes(2)
  })
})
