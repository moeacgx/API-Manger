import { computed, getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import {
  CatalogApiError,
  catalogApi,
  isUsableVersion,
  type CatalogApi,
  type ClassificationInput,
  type CreateSiteInput,
  type CreateTagInput,
  type GroupInfo,
  type LineItem,
  type SiteDetail,
  type SiteSummary,
  type TagItem,
} from '@/api/catalog'
import { describeCatalogError } from '@/lib/catalog-error'

export type CatalogTab = 'models' | 'collected' | 'uncollected'

export interface CatalogView {
  tab: CatalogTab
  /** 已应用的搜索词（提交后才会发请求）。 */
  q: string
  /** 用途分类键；null 表示不筛选。 */
  categoryKey: string | null
  /** 细标签键；契约只有单个 tag_key，因此一次只筛一个标签。 */
  tagKey: string | null
  /** 从站点详情跳到模型线路时带的模型稳定键。 */
  modelKey: string | null
  page: number
}

export type LoadPhase = 'needs_token' | 'loading' | 'ready' | 'error'

export interface ListState<T> {
  phase: LoadPhase
  items: T[]
  total: number
  page: number
  limit: number
  error: unknown
}

export interface TagState {
  phase: 'idle' | 'loading' | 'ready' | 'error'
  items: TagItem[]
  error: unknown
}

export type DetailState =
  | { phase: 'closed' }
  | { phase: 'loading'; id: string }
  | { phase: 'ready'; id: string; detail: SiteDetail }
  | { phase: 'error'; id: string; error: unknown }

export interface Notice {
  tone: 'success' | 'error'
  text: string
}

/** 静默重新读取详情的状态：不替换已显示的详情，避免正在编辑的草稿被换掉。 */
export type DetailRefreshState =
  | { phase: 'idle' }
  | { phase: 'loading'; id: string }
  | { phase: 'error'; id: string; error: unknown }

/** 最近一次保存分类失败的原因，留在对应分组的编辑器里原地展示。 */
export interface ClassificationFailure {
  groupId: string
  error: unknown
}

export type ActionResult<T> = { ok: true; value: T } | { ok: false; error: unknown }

export interface UseCatalogOptions {
  api?: CatalogApi
  limit?: number
  /** 初始令牌仅供测试或已持有令牌的调用方使用；界面输入走 setToken。 */
  initialToken?: string
  /** 默认创建后立即载入列表。 */
  autoLoad?: boolean
}

const DEFAULT_VIEW: CatalogView = {
  tab: 'models',
  q: '',
  categoryKey: null,
  tagKey: null,
  modelKey: null,
  page: 1,
}

function emptyList<T>(limit: number): ListState<T> {
  return { phase: 'needs_token', items: [], total: 0, page: 1, limit, error: null }
}

function targetState(tab: CatalogTab): 'collected' | 'uncollected' {
  return tab === 'collected' ? 'collected' : 'uncollected'
}

export function useCatalog(options: UseCatalogOptions = {}) {
  const api = options.api ?? catalogApi
  const limit = options.limit ?? 25

  const view = shallowRef<CatalogView>({ ...DEFAULT_VIEW })
  const token = shallowRef('')
  const lines = shallowRef<ListState<LineItem>>(emptyList<LineItem>(limit))
  const sites = shallowRef<ListState<SiteSummary>>(emptyList<SiteSummary>(limit))
  const tags = shallowRef<TagState>({ phase: 'idle', items: [], error: null })
  const detail = shallowRef<DetailState>({ phase: 'closed' })
  const notice = shallowRef<Notice | null>(null)
  const mutating = shallowRef(false)
  const collectingId = shallowRef<string | null>(null)
  const lastSavedGroupId = shallowRef<string | null>(null)
  const detailRefresh = shallowRef<DetailRefreshState>({ phase: 'idle' })
  const classificationFailure = shallowRef<ClassificationFailure | null>(null)

  let listController: AbortController | null = null
  let tagController: AbortController | null = null
  let detailController: AbortController | null = null
  let listSequence = 0
  let tagSequence = 0
  let detailSequence = 0

  /** 从详情跳到模型线路后，“返回站点”要恢复的站点与标签页。 */
  const returnSiteId = shallowRef<string | null>(null)
  const returnTab = shallowRef<CatalogTab>('collected')

  const canReturnToSite = computed(
    () => returnSiteId.value !== null && view.value.tab === 'models',
  )

  const categories = computed(() => {
    const seen = new Set<string>()
    const result: string[] = []
    for (const tag of tags.value.items) {
      if (!tag.category_key || seen.has(tag.category_key)) continue
      seen.add(tag.category_key)
      result.push(tag.category_key)
    }
    return result
  })

  const activeTags = computed(() => tags.value.items.filter((tag) => tag.active))

  const hasFilters = computed(
    () =>
      view.value.q !== '' ||
      view.value.categoryKey !== null ||
      view.value.tagKey !== null ||
      view.value.modelKey !== null,
  )

  function setNeedsToken() {
    listController?.abort()
    detailController?.abort()
    detailSequence++
    detailRefresh.value = { phase: 'idle' }
    detail.value = { phase: 'closed' }
    if (view.value.tab === 'models') {
      lines.value = { ...emptyList<LineItem>(limit), page: view.value.page }
    } else {
      sites.value = { ...emptyList<SiteSummary>(limit), page: view.value.page }
    }
  }

  async function loadLines() {
    const controller = new AbortController()
    listController?.abort()
    listController = controller
    const id = ++listSequence
    lines.value = { ...lines.value, phase: 'loading', error: null }

    try {
      const result = await api.fetchLines(
        {
          model_key: view.value.modelKey ?? undefined,
          category_key: view.value.categoryKey ?? undefined,
          tag_key: view.value.tagKey ?? undefined,
          q: view.value.q || undefined,
          sort: 'multiplier',
          page: view.value.page,
          limit,
        },
        token.value,
        { signal: controller.signal },
      )
      if (id !== listSequence) return
      lines.value = {
        phase: 'ready',
        items: result.items,
        total: result.total,
        page: result.page,
        limit: result.limit || limit,
        error: null,
      }
    } catch (error) {
      if (id !== listSequence) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      lines.value = {
        phase: 'error',
        items: [],
        total: 0,
        page: view.value.page,
        limit,
        error,
      }
    }
  }

  async function loadSites() {
    const controller = new AbortController()
    listController?.abort()
    listController = controller
    const id = ++listSequence
    const expected = targetState(view.value.tab)
    sites.value = { ...sites.value, phase: 'loading', error: null }

    try {
      const result = await api.fetchSites(
        {
          q: view.value.q || undefined,
          page: view.value.page,
          limit,
          collection_state: expected,
        },
        token.value,
        { signal: controller.signal },
      )
      if (id !== listSequence) return
      // 收录状态由服务端按 collection_state 过滤并分页：
      // items 与 total 都是当前页签的事实，这里原样采用，不再本地筛选。
      sites.value = {
        phase: 'ready',
        items: result.items,
        total: result.total,
        page: result.page,
        limit: result.limit || limit,
        error: null,
      }
    } catch (error) {
      if (id !== listSequence) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      sites.value = {
        phase: 'error',
        items: [],
        total: 0,
        page: view.value.page,
        limit,
        error,
      }
    }
  }

  async function reload() {
    if (!token.value.trim()) {
      setNeedsToken()
      return
    }
    if (view.value.tab === 'models') await loadLines()
    else await loadSites()
  }

  async function loadTags() {
    if (!token.value.trim()) {
      tags.value = { phase: 'idle', items: [], error: null }
      return
    }
    const controller = new AbortController()
    tagController?.abort()
    tagController = controller
    const id = ++tagSequence
    tags.value = { ...tags.value, phase: 'loading', error: null }

    try {
      const result = await api.fetchTags(token.value, { signal: controller.signal })
      if (id !== tagSequence) return
      tags.value = { phase: 'ready', items: result.items, error: null }
    } catch (error) {
      if (id !== tagSequence) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      tags.value = { phase: 'error', items: [], error }
    }
  }

  function setToken(value: string) {
    const next = value.trim()
    token.value = next
    notice.value = null
    if (!next) {
      setNeedsToken()
      tags.value = { phase: 'idle', items: [], error: null }
      return
    }
    void loadTags()
    void reload()
  }

  function clearToken() {
    setToken('')
  }

  function setTab(tab: CatalogTab) {
    if (view.value.tab === tab) return
    view.value = { ...view.value, tab, page: 1, modelKey: null }
    notice.value = null
    void reload()
  }

  function submitSearch(q: string) {
    view.value = { ...view.value, q: q.trim(), page: 1, modelKey: null }
    void reload()
  }

  function setCategory(categoryKey: string | null) {
    if (view.value.categoryKey === categoryKey) return
    view.value = { ...view.value, categoryKey, page: 1 }
    void reload()
  }

  function toggleTag(tagKey: string) {
    view.value = {
      ...view.value,
      tagKey: view.value.tagKey === tagKey ? null : tagKey,
      page: 1,
    }
    void reload()
  }

  function clearFilters() {
    view.value = { ...view.value, q: '', categoryKey: null, tagKey: null, modelKey: null, page: 1 }
    void reload()
  }

  /** 取消“只看某个模型”的条件，保留其它筛选。 */
  function clearModelFilter() {
    if (view.value.modelKey === null) return
    view.value = { ...view.value, modelKey: null, page: 1 }
    void reload()
  }

  /** 从模型对比表进入“只看这个模型的所有线路”。 */
  function focusModel(modelKey: string) {
    view.value = {
      ...view.value,
      tab: 'models',
      q: '',
      categoryKey: null,
      tagKey: null,
      modelKey,
      page: 1,
    }
    void reload()
  }

  function setPage(page: number) {
    if (page < 1 || page === view.value.page) return
    view.value = { ...view.value, page }
    void reload()
  }

  async function loadDetail(id: string) {
    const controller = new AbortController()
    detailController?.abort()
    detailController = controller
    const seq = ++detailSequence
    detailRefresh.value = { phase: 'idle' }
    classificationFailure.value = null
    detail.value = { phase: 'loading', id }

    try {
      const result = await api.fetchSite(id, token.value, { signal: controller.signal })
      if (seq !== detailSequence) return
      detail.value = { phase: 'ready', id, detail: result }
    } catch (error) {
      if (seq !== detailSequence) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      detail.value = { phase: 'error', id, error }
    }
  }

  /**
   * 静默重新读取已打开的详情：读取期间保留当前详情，成功后才整体替换，
   * 失败时保留旧详情并给出原因。用于冲突后的显式重新读取、收录后的刷新。
   * 编辑器持有自己的草稿快照，详情被替换也不会把旧草稿改成新版本。
   */
  async function refreshDetail(id: string) {
    if (detail.value.phase !== 'ready' || detail.value.id !== id) {
      await loadDetail(id)
      return
    }
    const controller = new AbortController()
    detailController?.abort()
    detailController = controller
    const seq = ++detailSequence
    detailRefresh.value = { phase: 'loading', id }

    try {
      const result = await api.fetchSite(id, token.value, { signal: controller.signal })
      if (seq !== detailSequence) return
      detail.value = { phase: 'ready', id, detail: result }
      detailRefresh.value = { phase: 'idle' }
    } catch (error) {
      if (seq !== detailSequence) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') {
        detailRefresh.value = { phase: 'idle' }
        return
      }
      detailRefresh.value = { phase: 'error', id, error }
    }
  }

  /** 把服务端返回的分组并入已打开的详情（分类与版本以服务端为准）。 */
  function applyGroup(updated: GroupInfo) {
    const current = detail.value
    if (current.phase !== 'ready') return
    let touched = false
    const groups = current.detail.groups.map((group) => {
      if (group.id !== updated.id) return group
      touched = true
      return { ...group, ...updated }
    })
    if (!touched) return
    detail.value = { ...current, detail: { ...current.detail, groups } }
  }

  function openSite(id: string) {
    returnSiteId.value = id
    returnTab.value = view.value.tab === 'models' ? 'collected' : view.value.tab
    void loadDetail(id)
  }

  function closeDetail() {
    detailController?.abort()
    detailSequence++
    detailRefresh.value = { phase: 'idle' }
    classificationFailure.value = null
    detail.value = { phase: 'closed' }
  }

  /** 从分组里的模型线路跳到模型对比：保留返回站点所需的条件。 */
  function showModel(modelKey: string) {
    if (detail.value.phase === 'ready') {
      returnSiteId.value = detail.value.id
      if (returnTab.value === 'models') returnTab.value = 'collected'
    }
    detailController?.abort()
    detailSequence++
    detailRefresh.value = { phase: 'idle' }
    classificationFailure.value = null
    detail.value = { phase: 'closed' }
    view.value = {
      ...view.value,
      tab: 'models',
      q: '',
      categoryKey: null,
      tagKey: null,
      modelKey,
      page: 1,
    }
    void reload()
  }

  function backToSite() {
    const siteId = returnSiteId.value
    if (!siteId) return
    view.value = {
      ...view.value,
      tab: returnTab.value,
      q: '',
      categoryKey: null,
      tagKey: null,
      modelKey: null,
      page: 1,
    }
    void reload()
    void loadDetail(siteId)
  }

  function dismissClassificationFailure() {
    classificationFailure.value = null
  }

  function dismissNotice() {
    notice.value = null
  }

  async function mutate<T>(action: () => Promise<T>, successText: string): Promise<ActionResult<T>> {
    mutating.value = true
    try {
      const value = await action()
      notice.value = { tone: 'success', text: successText }
      return { ok: true, value }
    } catch (error) {
      notice.value = { tone: 'error', text: describeCatalogError(error).title }
      return { ok: false, error }
    } finally {
      mutating.value = false
    }
  }

  async function collectSite(id: string): Promise<ActionResult<SiteSummary>> {
    collectingId.value = id
    try {
      const result = await mutate(
        () => api.collectSite(id, token.value),
        '已收录该站点；授权接入仍需单独配置。',
      )
      if (result.ok) {
        await reload()
        if (detail.value.phase !== 'closed' && detail.value.id === id) await refreshDetail(id)
      }
      return result
    } finally {
      collectingId.value = null
    }
  }

  async function addSite(input: CreateSiteInput): Promise<ActionResult<SiteSummary>> {
    const result = await mutate(() => api.createSite(input, token.value), '已添加站点；重复入口会复用原收录记录。')
    if (result.ok) {
      view.value = { ...view.value, tab: 'collected', page: 1, modelKey: null }
      await reload()
      await loadDetail(result.value.id)
    }
    return result
  }

  async function createTag(input: CreateTagInput): Promise<ActionResult<TagItem>> {
    const result = await mutate(() => api.createTag(input, token.value), '已创建稳定标签。')
    if (result.ok) await loadTags()
    return result
  }

  /**
   * 保存分组分类。expected_version 缺失或不是正整数时不发请求；
   * 409 等失败只记录在 classificationFailure，由对应编辑器原地展示，
   * 绝不自动重新读取、重试或改写草稿。
   */
  async function saveClassification(
    groupId: string,
    input: ClassificationInput,
  ): Promise<ActionResult<GroupInfo>> {
    lastSavedGroupId.value = null
    classificationFailure.value = null
    if (!isUsableVersion(input.expected_version)) {
      const error = new CatalogApiError(
        'invalid',
        undefined,
        '缺少可用的分组版本，已阻止保存；请重新读取后再试。',
      )
      classificationFailure.value = { groupId, error }
      return { ok: false, error }
    }
    mutating.value = true
    try {
      const value = await api.saveClassification(groupId, input, token.value)
      applyGroup(value)
      notice.value = { tone: 'success', text: '已保存分组分类；建议值不会被这次确认覆盖。' }
      lastSavedGroupId.value = groupId
      // 以服务端详情为准做一次静默对账；失败也不影响已应用的保存结果。
      if (detail.value.phase === 'ready') void refreshDetail(detail.value.id)
      return { ok: true, value }
    } catch (error) {
      classificationFailure.value = { groupId, error }
      return { ok: false, error }
    } finally {
      mutating.value = false
    }
  }

  function stop() {
    listController?.abort()
    tagController?.abort()
    detailController?.abort()
    listSequence++
    tagSequence++
    detailSequence++
  }

  if (getCurrentScope()) onScopeDispose(stop)

  if (options.initialToken) {
    token.value = options.initialToken.trim()
  }

  if (options.autoLoad !== false) {
    if (options.initialToken?.trim()) {
      void loadTags()
      void reload()
    } else {
      setNeedsToken()
    }
  }

  return {
    view,
    token,
    hasToken: computed(() => token.value.trim() !== ''),
    lines,
    sites,
    tags,
    detail,
    notice,
    mutating,
    collectingId,
    lastSavedGroupId,
    detailRefresh,
    classificationFailure,
    canReturnToSite,
    categories,
    activeTags,
    hasFilters,
    setToken,
    clearToken,
    setTab,
    submitSearch,
    setCategory,
    toggleTag,
    clearFilters,
    clearModelFilter,
    focusModel,
    setPage,
    openSite,
    closeDetail,
    showModel,
    backToSite,
    refreshDetail,
    dismissClassificationFailure,
    collectSite,
    addSite,
    createTag,
    saveClassification,
    reload,
    retryTags: loadTags,
    dismissNotice,
    stop,
  }
}

export type CatalogController = ReturnType<typeof useCatalog>
