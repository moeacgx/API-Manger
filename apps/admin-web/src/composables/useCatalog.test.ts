import { flushPromises } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import {
  CatalogApiError,
  type CatalogApi,
  type CatalogRequestOptions,
  type ClassificationInput,
  type CreateSiteInput,
  type CreateTagInput,
  type GroupInfo,
  type LineItem,
  type LineQuery,
  type PageResult,
  type SiteDetail,
  type SiteQuery,
  type SiteSummary,
  type TagItem,
  type TagSuggestion,
  type TagVerdict,
} from '@/api/catalog'
import { useCatalog } from './useCatalog'

function site(overrides: Partial<SiteSummary> = {}): SiteSummary {
  return {
    id: 's1',
    name: 'DragonAPI',
    entry_url: 'https://dragon.example',
    collection_state: 'collected',
    authorization_state: 'unconfigured',
    group_count: 2,
    ...overrides,
  }
}

function line(id: string, value: string | null, listed = true): LineItem {
  return {
    id,
    model_key: 'gpt-5',
    model_name: 'GPT-5',
    listed,
    quote: {
      state: value === null ? 'unverified' : 'comparable',
      nominal_multiplier: '2.00',
      effective_multiplier: value,
      currency: 'CNY',
      billing_unit: '1M tokens',
      checked_at: '2026-12-01T08:00:00Z',
    },
    site_id: 's1',
    site_name: 'DragonAPI',
    group_id: 'g1',
    group_name: 'Plus',
    category_key: 'codex',
    confirmed_tag_keys: ['codex_plus'],
  }
}

function suggestion(
  key: string,
  verdict: TagVerdict = 'match',
  confidence = 92,
): TagSuggestion {
  return {
    key,
    verdict,
    confidence,
    reason: `${key} 的判定理由`,
    evidence: JSON.stringify({ tag_key: key, group_name: 'Plus' }),
    created_at: '2026-12-01T08:00:00Z',
  }
}

function group(overrides: Partial<GroupInfo> = {}): GroupInfo {
  return {
    id: 'g1',
    name: 'Plus',
    description: 'Codex Plus 分组',
    category_key: 'codex',
    confirmed_tag_keys: ['codex_plus'],
    suggested_tag_keys: [suggestion('codex_plus')],
    version: 3,
    lines: [line('l1', '0.20')],
    ...overrides,
  }
}

function detail(overrides: Partial<SiteDetail> = {}): SiteDetail {
  return {
    site: site(),
    groups: [group()],
    sources: [{ name: 'PriceAI', url: 'https://priceai.cc/x', captured_at: '2026-12-01T00:00:00Z' }],
    ...overrides,
  }
}

function tag(key: string, active = true, category = 'codex'): TagItem {
  return { key, name: key.toUpperCase(), category_key: category, active }
}

function makeApi() {
  return {
    fetchLines: vi.fn<(q: LineQuery, t: string, o?: CatalogRequestOptions) => Promise<PageResult<LineItem>>>(),
    fetchSites: vi.fn<(q: SiteQuery, t: string, o?: CatalogRequestOptions) => Promise<PageResult<SiteSummary>>>(),
    fetchSite: vi.fn<(id: string, t: string, o?: CatalogRequestOptions) => Promise<SiteDetail>>(),
    fetchTags: vi.fn<(t: string, o?: CatalogRequestOptions) => Promise<{ items: TagItem[] }>>(),
    createSite: vi.fn<(i: CreateSiteInput, t: string, o?: CatalogRequestOptions) => Promise<SiteSummary>>(),
    collectSite: vi.fn<(id: string, t: string, o?: CatalogRequestOptions) => Promise<SiteSummary>>(),
    createTag: vi.fn<(i: CreateTagInput, t: string, o?: CatalogRequestOptions) => Promise<TagItem>>(),
    saveClassification: vi.fn<
      (id: string, i: ClassificationInput, t: string, o?: CatalogRequestOptions) => Promise<GroupInfo>
    >(),
  }
}

function apiWithDefaults() {
  const api = makeApi()
  api.fetchLines.mockResolvedValue({ items: [], total: 0, page: 1, limit: 25 })
  api.fetchSites.mockResolvedValue({ items: [], total: 0, page: 1, limit: 25 })
  api.fetchSite.mockResolvedValue(detail())
  api.fetchTags.mockResolvedValue({ items: [tag('codex_plus'), tag('codex_pro', false)] })
  api.collectSite.mockResolvedValue(site())
  api.createSite.mockResolvedValue(site({ id: 's9', name: 'New' }))
  api.createTag.mockResolvedValue(tag('codex_max'))
  api.saveClassification.mockResolvedValue(group())
  return api
}

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((r) => {
    resolve = r
  })
  return { promise, resolve }
}

describe('useCatalog', () => {
  it('autoLoad 关闭时保持 idle，不发任何请求', () => {
    const api = apiWithDefaults()
    const catalog = useCatalog({ api: api as unknown as CatalogApi, autoLoad: false })

    expect(catalog.lines.value.phase).toBe('idle')
    expect(api.fetchLines).not.toHaveBeenCalled()
    expect(api.fetchTags).not.toHaveBeenCalled()
  })

  it('initialTab 默认按模型浏览；传入 collected 时初始就停在已收录并只取站点', async () => {
    const modelApi = apiWithDefaults()
    modelApi.fetchLines.mockResolvedValue({ items: [], total: 0, page: 1, limit: 25 })
    const model = useCatalog({ api: modelApi as unknown as CatalogApi })
    await flushPromises()
    expect(model.view.value.tab).toBe('models')
    expect(modelApi.fetchLines).toHaveBeenCalledTimes(1)
    expect(modelApi.fetchSites).not.toHaveBeenCalled()

    const siteApi = apiWithDefaults()
    siteApi.fetchSites.mockResolvedValue({ items: [], total: 0, page: 1, limit: 25 })
    const sites = useCatalog({ api: siteApi as unknown as CatalogApi, initialTab: 'collected' })
    await flushPromises()
    expect(sites.view.value.tab).toBe('collected')
    expect(siteApi.fetchLines).not.toHaveBeenCalled()
    expect(siteApi.fetchSites).toHaveBeenCalledTimes(1)
    expect(siteApi.fetchSites.mock.calls[0]![0]).toMatchObject({ collection_state: 'collected' })
  })

  it('创建后同时取标签与模型线路；请求只带查询与取消信号，不带任何令牌参数', async () => {
    const api = apiWithDefaults()
    api.fetchLines.mockResolvedValue({ items: [line('l1', '0.20')], total: 1, page: 1, limit: 25 })
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()

    expect(api.fetchTags).toHaveBeenCalledTimes(1)
    expect(api.fetchTags.mock.calls[0]).toHaveLength(1)
    expect(api.fetchLines).toHaveBeenCalledTimes(1)
    const call = api.fetchLines.mock.calls[0]!
    expect(call).toHaveLength(2)
    expect(call[0]).toMatchObject({ sort: 'multiplier', page: 1, limit: 25 })
    expect(call[0].model_key).toBeUndefined()
    expect(catalog.lines.value.phase).toBe('ready')
    expect(catalog.lines.value.items).toHaveLength(1)
  })

  it('stop 之后不再发起任何读取，旧会话的组合式函数不会在新会话里取数据', async () => {
    const api = apiWithDefaults()
    const catalog = useCatalog({ api: api as unknown as CatalogApi, autoLoad: false })
    catalog.stop()

    await catalog.reload()
    await catalog.retryTags()
    catalog.openSite('s1')
    await flushPromises()

    expect(api.fetchLines).not.toHaveBeenCalled()
    expect(api.fetchTags).not.toHaveBeenCalled()
    expect(api.fetchSite).not.toHaveBeenCalled()
  })

  it('stop 会取消在途读取，晚到的响应不写入状态', async () => {
    const api = apiWithDefaults()
    const pending = deferred<PageResult<LineItem>>()
    api.fetchLines.mockReturnValue(pending.promise)
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()
    expect(catalog.lines.value.phase).toBe('loading')

    catalog.stop()
    pending.resolve({ items: [line('old', '0.10')], total: 1, page: 1, limit: 25 })
    await flushPromises()

    expect(catalog.lines.value.phase).toBe('loading')
    expect(catalog.lines.value.items).toEqual([])
  })

  it('搜索、分类、标签与分页都会重置页码并带进请求', async () => {
    const api = apiWithDefaults()
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()

    catalog.setCategory('codex')
    await flushPromises()
    expect(api.fetchLines.mock.calls.at(-1)![0]).toMatchObject({ category_key: 'codex', page: 1 })

    catalog.toggleTag('codex_plus')
    await flushPromises()
    expect(api.fetchLines.mock.calls.at(-1)![0]).toMatchObject({ tag_key: 'codex_plus', page: 1 })

    catalog.submitSearch('  plus  ')
    await flushPromises()
    expect(api.fetchLines.mock.calls.at(-1)![0]).toMatchObject({ q: 'plus', page: 1 })

    catalog.setPage(3)
    await flushPromises()
    expect(api.fetchLines.mock.calls.at(-1)![0]).toMatchObject({ page: 3 })

    catalog.setPage(0)
    await flushPromises()
    expect(catalog.view.value.page).toBe(3)

    catalog.clearFilters()
    await flushPromises()
    expect(api.fetchLines.mock.calls.at(-1)![0]).toMatchObject({
      q: undefined,
      category_key: undefined,
      tag_key: undefined,
      page: 1,
    })
  })

  it('已收录页签：直接采用服务端过滤后的 items 与 total', async () => {
    const api = apiWithDefaults()
    api.fetchSites.mockResolvedValue({
      items: [site({ id: 's1' }), site({ id: 's3' })],
      total: 2,
      page: 1,
      limit: 25,
    })
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()

    catalog.setTab('collected')
    await flushPromises()

    expect(api.fetchSites.mock.calls.at(-1)![0]).toMatchObject({
      collection_state: 'collected',
      page: 1,
    })
    expect(catalog.sites.value).toMatchObject({
      phase: 'ready',
      total: 2,
      page: 1,
      limit: 25,
    })
    expect(catalog.sites.value.items.map((item) => item.id)).toEqual(['s1', 's3'])
  })

  it('未收录页签与分页：total 使用服务端过滤后的总数，翻页不改写它', async () => {
    const api = apiWithDefaults()
    api.fetchSites.mockResolvedValue({
      items: [site({ id: 'u1', collection_state: 'uncollected' })],
      total: 40,
      page: 1,
      limit: 25,
    })
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()

    catalog.setTab('uncollected')
    await flushPromises()

    expect(api.fetchSites.mock.calls.at(-1)![0]).toMatchObject({
      collection_state: 'uncollected',
      page: 1,
    })
    expect(catalog.sites.value).toMatchObject({ phase: 'ready', total: 40, page: 1 })
    expect(catalog.sites.value.items.map((item) => item.id)).toEqual(['u1'])

    api.fetchSites.mockResolvedValue({
      items: [site({ id: 'u26', collection_state: 'uncollected' })],
      total: 40,
      page: 2,
      limit: 25,
    })
    catalog.setPage(2)
    await flushPromises()

    expect(api.fetchSites.mock.calls.at(-1)![0]).toMatchObject({
      collection_state: 'uncollected',
      page: 2,
    })
    expect(catalog.sites.value).toMatchObject({ phase: 'ready', total: 40, page: 2 })
    expect(catalog.sites.value.items.map((item) => item.id)).toEqual(['u26'])
  })

  it('未分类分组：category_key 为 null 时详情照常载入', async () => {
    const api = apiWithDefaults()
    api.fetchSite.mockResolvedValue(detail({ groups: [group({ category_key: null })] }))
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()

    catalog.openSite('s1')
    await flushPromises()

    expect(catalog.detail.value.phase).toBe('ready')
    if (catalog.detail.value.phase !== 'ready') throw new Error('详情应当已载入')
    expect(catalog.detail.value.detail.groups[0]!.category_key).toBeNull()
  })

  it('打开站点详情与关闭详情都不改变当前筛选条件', async () => {
    const api = apiWithDefaults()
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()

    catalog.submitSearch('plus')
    await flushPromises()
    const before = { ...catalog.view.value }

    catalog.openSite('s1')
    expect(catalog.detail.value.phase).toBe('loading')
    await flushPromises()
    expect(catalog.detail.value.phase).toBe('ready')
    expect(api.fetchSite).toHaveBeenCalledWith('s1', expect.anything())

    catalog.closeDetail()
    expect(catalog.detail.value.phase).toBe('closed')
    expect(catalog.view.value).toEqual(before)
  })

  it('从分组跳到模型线路再返回站点：恢复原来的标签页与详情', async () => {
    const api = apiWithDefaults()
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()

    catalog.setTab('collected')
    await flushPromises()
    catalog.openSite('s1')
    await flushPromises()

    catalog.showModel('gpt-5')
    await flushPromises()
    expect(catalog.view.value.tab).toBe('models')
    expect(catalog.view.value.modelKey).toBe('gpt-5')
    expect(catalog.detail.value.phase).toBe('closed')
    expect(catalog.canReturnToSite.value).toBe(true)
    expect(api.fetchLines.mock.calls.at(-1)![0]).toMatchObject({ model_key: 'gpt-5' })

    catalog.backToSite()
    await flushPromises()
    expect(catalog.view.value.tab).toBe('collected')
    expect(catalog.view.value.modelKey).toBeNull()
    expect(api.fetchSite).toHaveBeenLastCalledWith('s1', expect.anything())
    expect(catalog.detail.value.phase).toBe('ready')
  })

  it('收录候选：POST 后刷新列表并给出成功提示', async () => {
    const api = apiWithDefaults()
    api.fetchSites.mockResolvedValue({
      items: [site({ id: 's2', collection_state: 'uncollected' })],
      total: 1,
      page: 1,
      limit: 25,
    })
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()
    catalog.setTab('uncollected')
    await flushPromises()
    const before = api.fetchSites.mock.calls.length

    const result = await catalog.collectSite('s2')

    expect(result.ok).toBe(true)
    expect(api.collectSite).toHaveBeenCalledWith('s2')
    expect(api.fetchSites.mock.calls.length).toBe(before + 1)
    expect(catalog.notice.value).toMatchObject({ tone: 'success' })
  })

  it('新增站点后切到已收录并打开新站点详情', async () => {
    const api = apiWithDefaults()
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()

    const result = await catalog.addSite({ name: 'New', entry_url: 'https://new.example' })
    await flushPromises()

    expect(result.ok).toBe(true)
    expect(api.createSite).toHaveBeenCalledWith(
      { name: 'New', entry_url: 'https://new.example' },
    )
    expect(catalog.view.value.tab).toBe('collected')
    expect(catalog.detail.value).toMatchObject({ id: 's9' })
  })

  it('保存分类：按契约发 PUT，用服务端返回的分类与版本更新详情并标记已保存分组', async () => {
    const api = apiWithDefaults()
    const saved = group({ category_key: 'codex', confirmed_tag_keys: ['codex_pro'], version: 4 })
    api.saveClassification.mockResolvedValue(saved)
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()
    catalog.openSite('s1')
    await flushPromises()
    const view = catalog.view.value
    api.fetchSite.mockResolvedValue(detail({ groups: [saved] }))

    const result = await catalog.saveClassification('g1', {
      category_key: 'codex',
      tag_keys: ['codex_pro'],
      expected_version: 3,
    })
    await flushPromises()

    expect(result.ok).toBe(true)
    expect(api.saveClassification).toHaveBeenCalledWith(
      'g1',
      { category_key: 'codex', tag_keys: ['codex_pro'], expected_version: 3 },
    )
    expect(catalog.lastSavedGroupId.value).toBe('g1')
    expect(catalog.notice.value).toMatchObject({ tone: 'success' })
    // 详情当场采用服务端返回的分类与版本，列表筛选与页码不变。
    const ready = catalog.detail.value
    expect(ready.phase).toBe('ready')
    if (ready.phase === 'ready') {
      expect(ready.detail.groups[0]).toMatchObject({
        confirmed_tag_keys: ['codex_pro'],
        version: 4,
        name: 'Plus',
        description: 'Codex Plus 分组',
      })
    }
    expect(catalog.view.value).toEqual(view)
  })

  it('保存分类：待判断提交显式 null 与空标签', async () => {
    const api = apiWithDefaults()
    api.saveClassification.mockResolvedValue(
      group({ category_key: null, confirmed_tag_keys: [], version: 4 }),
    )
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()
    catalog.openSite('s1')
    await flushPromises()

    await catalog.saveClassification('g1', { category_key: null, tag_keys: [], expected_version: 3 })

    expect(api.saveClassification.mock.calls[0]![1]).toEqual({
      category_key: null,
      tag_keys: [],
      expected_version: 3,
    })
  })

  it('保存分类：缺少或非法版本不发写请求', async () => {
    const api = apiWithDefaults()
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()

    for (const bad of [undefined, null, 0, 2.5]) {
      const result = await catalog.saveClassification('g1', {
        category_key: 'codex',
        tag_keys: [],
        expected_version: bad as unknown as number,
      })
      expect(result.ok).toBe(false)
    }
    expect(api.saveClassification).not.toHaveBeenCalled()
    expect(catalog.mutating.value).toBe(false)
  })

  it('保存分类遇到 409：记录在分组上，不自动重新读取、不重试、不弹全局错误', async () => {
    const api = apiWithDefaults()
    api.saveClassification.mockRejectedValue(new CatalogApiError('conflict', 409, '版本已变化'))
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()
    catalog.openSite('s1')
    await flushPromises()
    const detailCalls = api.fetchSite.mock.calls.length

    const result = await catalog.saveClassification('g1', {
      category_key: 'codex',
      tag_keys: [],
      expected_version: 3,
    })
    await flushPromises()

    expect(result.ok).toBe(false)
    expect(api.saveClassification).toHaveBeenCalledTimes(1)
    expect(api.fetchSite.mock.calls.length).toBe(detailCalls)
    expect(catalog.lastSavedGroupId.value).toBeNull()
    expect(catalog.classificationFailure.value).toMatchObject({ groupId: 'g1' })
    expect((catalog.classificationFailure.value!.error as CatalogApiError).kind).toBe('conflict')
    expect(catalog.notice.value).toBeNull()
  })

  it('refreshDetail：读取期间保留旧详情，成功后整体替换，失败时保留旧详情并给出原因', async () => {
    const api = apiWithDefaults()
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()
    catalog.openSite('s1')
    await flushPromises()

    const pending = deferred<SiteDetail>()
    api.fetchSite.mockReturnValueOnce(pending.promise)
    const running = catalog.refreshDetail('s1')
    expect(catalog.detail.value.phase).toBe('ready')
    expect(catalog.detailRefresh.value).toMatchObject({ phase: 'loading', id: 's1' })

    pending.resolve(detail({ groups: [group({ version: 9 })] }))
    await running
    const ready = catalog.detail.value
    expect(ready.phase === 'ready' && ready.detail.groups[0]!.version).toBe(9)
    expect(catalog.detailRefresh.value.phase).toBe('idle')

    api.fetchSite.mockRejectedValueOnce(new CatalogApiError('network'))
    await catalog.refreshDetail('s1')
    expect(catalog.detail.value.phase).toBe('ready')
    expect(catalog.detailRefresh.value).toMatchObject({ phase: 'error' })
  })

  it('401 与提交冲突都留在对应状态，不替换成成功或空目录', async () => {
    const api = apiWithDefaults()
    api.fetchLines.mockRejectedValue(new CatalogApiError('unauthorized', 401))
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()

    expect(catalog.lines.value.phase).toBe('error')
    expect((catalog.lines.value.error as CatalogApiError).kind).toBe('unauthorized')

    api.createTag.mockRejectedValue(new CatalogApiError('conflict', 409, '稳定键已存在'))
    const result = await catalog.createTag({ key: 'dupe', name: 'Dupe', category_key: 'codex' })
    expect(result.ok).toBe(false)
    expect(catalog.notice.value).toMatchObject({ tone: 'error' })
  })

  it('过期响应不覆盖最新结果', async () => {
    const api = apiWithDefaults()
    const first = deferred<PageResult<LineItem>>()
    const second = deferred<PageResult<LineItem>>()
    api.fetchLines.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    const catalog = useCatalog({ api: api as unknown as CatalogApi, autoLoad: false })

    void catalog.reload()
    void catalog.reload()

    second.resolve({ items: [line('new', '0.30')], total: 1, page: 1, limit: 25 })
    await flushPromises()
    first.resolve({ items: [line('old', '0.10')], total: 1, page: 1, limit: 25 })
    await flushPromises()

    expect(catalog.lines.value.items.map((item) => item.id)).toEqual(['new'])
  })

  it('标签分类去重，停用标签不进入筛选', async () => {
    const api = apiWithDefaults()
    api.fetchTags.mockResolvedValue({
      items: [tag('codex_plus'), tag('codex_pro', false), tag('claude_max', true, 'claude')],
    })
    const catalog = useCatalog({ api: api as unknown as CatalogApi })
    await flushPromises()

    expect(catalog.categories.value).toEqual(['codex', 'claude'])
    expect(catalog.activeTags.value.map((item) => item.key)).toEqual(['codex_plus', 'claude_max'])
  })
})
