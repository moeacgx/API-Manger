import { computed, getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { CatalogApiError } from '@/api/catalog'
import {
  createTaxonomyRule,
  fetchTaxonomy,
  fetchTaxonomyHistory,
  updateTaxonomyRule,
  updateTaxonomyTemplate,
  type RuleConfiguration,
  type RuleKind,
  type TaxonomyOverview,
  type TaxonomyRevision,
  type TaxonomyRule,
} from '@/api/taxonomy'

// 分类与标签配置：稳定键和父分类创建后不可改，停用代替删除。
// - 写入都带服务端给的版本；409 保留失败与草案，不自动重读、不自动重试；
// - 写入成功后重读政策与版本历史，以服务端为准；
// - 配置变更不改写任何人工确认的分类，也不改调度或入库资格。

export type TaxonomyApi = {
  fetchTaxonomy: typeof fetchTaxonomy
  createTaxonomyRule: typeof createTaxonomyRule
  updateTaxonomyRule: typeof updateTaxonomyRule
  updateTaxonomyTemplate: typeof updateTaxonomyTemplate
  fetchTaxonomyHistory: typeof fetchTaxonomyHistory
}

export type LoadPhase = 'idle' | 'loading' | 'ready' | 'error'

export interface OverviewState {
  phase: LoadPhase
  data: TaxonomyOverview | null
  error: unknown
}

export interface HistoryState {
  phase: LoadPhase
  items: TaxonomyRevision[]
  nextAfter: number | null
  error: unknown
}

export interface TaxonomyFailure {
  /** create / template / rule:<kind>:<key>，让错误显示在对应的表单旁。 */
  scope: string
  error: unknown
}

export type WriteResult = { ok: true } | { ok: false; error: unknown }

export interface UseTaxonomyOptions {
  api?: TaxonomyApi
  autoLoad?: boolean
}

export function useTaxonomy(options: UseTaxonomyOptions = {}) {
  const api: TaxonomyApi = options.api ?? {
    fetchTaxonomy,
    createTaxonomyRule,
    updateTaxonomyRule,
    updateTaxonomyTemplate,
    fetchTaxonomyHistory,
  }

  const overview = shallowRef<OverviewState>({ phase: 'idle', data: null, error: null })
  const history = shallowRef<HistoryState>({ phase: 'idle', items: [], nextAfter: null, error: null })
  const saving = shallowRef(false)
  const failure = shallowRef<TaxonomyFailure | null>(null)

  let stopped = false
  let overviewController: AbortController | null = null
  let historyController: AbortController | null = null
  let overviewSequence = 0
  let historySequence = 0

  const policyVersion = computed(() => overview.value.data?.policy?.version ?? null)
  const rules = computed<TaxonomyRule[]>(() => overview.value.data?.policy?.rules ?? [])

  async function loadOverview() {
    if (stopped) return
    overviewController?.abort()
    const controller = new AbortController()
    overviewController = controller
    const id = ++overviewSequence
    overview.value = { ...overview.value, phase: 'loading', error: null }
    try {
      const data = await api.fetchTaxonomy({ signal: controller.signal })
      if (id !== overviewSequence) return
      // 响应缺少政策或规则列表时按不符合约定处理，不把半截数据当作已读到的政策版本。
      if (!data || !data.policy || !Array.isArray(data.policy.rules)) {
        throw new CatalogApiError('invalid_response')
      }
      overview.value = { phase: 'ready', data, error: null }
      // 人工重读最新版本后，旧的失败说明不再适用。
      failure.value = null
    } catch (error) {
      if (id !== overviewSequence) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      overview.value = { phase: 'error', data: null, error }
    }
  }

  async function runHistory(after: number) {
    if (stopped) return
    historyController?.abort()
    const controller = new AbortController()
    historyController = controller
    const id = ++historySequence
    const append = after > 0
    const base = history.value
    history.value = append
      ? { ...base, phase: 'loading', error: null }
      : { phase: 'loading', items: [], nextAfter: null, error: null }
    try {
      const page = await api.fetchTaxonomyHistory(after, { signal: controller.signal })
      if (id !== historySequence) return
      history.value = {
        phase: 'ready',
        items: append ? [...base.items, ...page.items] : page.items,
        nextAfter: page.next_after_revision,
        error: null,
      }
    } catch (error) {
      if (id !== historySequence) return
      if (error instanceof CatalogApiError && error.kind === 'cancelled') return
      history.value = { ...history.value, phase: 'error', error }
    }
  }

  function loadHistory() {
    return runHistory(0)
  }

  function loadMoreHistory() {
    const current = history.value
    if (current.nextAfter === null || current.phase === 'loading') return Promise.resolve()
    return runHistory(current.nextAfter)
  }

  async function write(scope: string, action: () => Promise<void>): Promise<WriteResult> {
    if (stopped || saving.value) return { ok: false, error: new CatalogApiError('cancelled') }
    if (policyVersion.value === null) {
      const error = new CatalogApiError('invalid', undefined, '还没有读到分类政策版本，无法安全保存；请先重新读取。')
      failure.value = { scope, error }
      return { ok: false, error }
    }
    saving.value = true
    failure.value = null
    try {
      await action()
      if (stopped) return { ok: false, error: new CatalogApiError('cancelled') }
      await Promise.all([loadOverview(), loadHistory()])
      return { ok: true }
    } catch (error) {
      if (!stopped) failure.value = { scope, error }
      return { ok: false, error }
    } finally {
      saving.value = false
    }
  }

  function createRule(
    kind: RuleKind,
    key: string,
    categoryKey: string | null,
    configuration: RuleConfiguration,
  ) {
    return write('create', () =>
      api.createTaxonomyRule({
        expected_policy_version: policyVersion.value!,
        kind,
        key,
        category_key: categoryKey,
        configuration,
      }),
    )
  }

  /** 编辑只提交配置：请求里没有稳定键和父分类字段（键在 URL 中定位）。 */
  function updateRule(rule: TaxonomyRule, configuration: RuleConfiguration) {
    return write(`rule:${rule.kind}:${rule.key}`, () =>
      api.updateTaxonomyRule(rule.kind, rule.key, {
        expected_version: rule.version,
        configuration,
      }),
    )
  }

  /** 停用代替删除：保留历史确认与旧证据，只是不再参与新分析。 */
  function deactivate(rule: TaxonomyRule) {
    return updateRule(rule, { ...rule.configuration, active: false })
  }

  function updateTemplate(template: string) {
    return write('template', () =>
      api.updateTaxonomyTemplate({ expected_version: policyVersion.value!, template }),
    )
  }

  function dismissFailure() {
    failure.value = null
  }

  function stop() {
    stopped = true
    overviewController?.abort()
    historyController?.abort()
    overviewSequence++
    historySequence++
  }

  if (getCurrentScope()) onScopeDispose(stop)

  if (options.autoLoad !== false) {
    void loadOverview()
    void loadHistory()
  }

  return {
    overview,
    history,
    saving,
    failure,
    policyVersion,
    rules,
    loadOverview,
    loadHistory,
    loadMoreHistory,
    createRule,
    updateRule,
    deactivate,
    updateTemplate,
    dismissFailure,
    stop,
  }
}
