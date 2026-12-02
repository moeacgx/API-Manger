import { computed, getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import {
  IntakeApiError,
  intakeApi,
  type CreateRuleInput,
  type Execution,
  type ExecutionItem,
  type IntakeApi,
  type IntakeJob,
  type IntakeRule,
  type JobQuery,
  type JobSource,
  type JobStatus,
  type LineEligibility,
  type ManualEnqueueResult,
  type RulePreview,
  type UpdateRuleInput,
} from '@/api/intake'
import { describeIntakeError } from '@/lib/intake-error'
import { groupRules, jobSiteOptions } from '@/lib/intake-format'

export type IntakeTab = 'rules' | 'queue'

export interface IntakeView {
  tab: IntakeTab
  /** 用途浏览筛选：只决定显示哪些规则组，不改变任何规则的匹配与执行范围。 */
  purposeKey: string | null
  /** 队列筛选：由服务端过滤，三者在同一次请求里同时生效。 */
  ruleId: string | null
  siteId: string | null
  status: JobStatus | 'all'
  source: JobSource | 'all'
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

export type PreviewState =
  | { phase: 'closed' }
  | { phase: 'loading'; ruleId: string }
  | { phase: 'ready'; ruleId: string; preview: RulePreview }
  | { phase: 'error'; ruleId: string; error: unknown }

/** 执行状态：入队只创建执行，逐线路结论异步产生。 */
export interface ExecutionView {
  execution: Execution
  replayed: boolean
  items: { phase: LoadPhase; items: ExecutionItem[]; total: number; page: number; limit: number; error: unknown }
  /** 轮询是否仍在进行；completed/blocked、停止或取消后为 false。 */
  polling: boolean
  /** 连续轮询失败的次数；界面用它提示“已暂停刷新”。 */
  failures: number
}

export type EligibilityState =
  | { phase: 'idle' }
  | { phase: 'loading'; lineId: string }
  | { phase: 'ready'; lineId: string; modelName: string; result: LineEligibility }
  | { phase: 'error'; lineId: string; error: unknown }

export interface Notice {
  tone: 'success' | 'warning' | 'error'
  text: string
}

export type ActionResult<T> = { ok: true; value: T } | { ok: false; error: unknown }

export interface UseIntakeOptions {
  api?: IntakeApi
  limit?: number
  initialToken?: string
  autoLoad?: boolean
  /** 标签 → 用途分类；用途只用于展示分组。 */
  categoryOf?: (tagKey: string) => string | null
  /** 执行轮询间隔，默认 3 秒；测试可缩短。 */
  pollIntervalMs?: number
  /** 执行轮询的最大连续失败次数，默认 3。 */
  maxPollFailures?: number
}

const DEFAULT_VIEW: IntakeView = {
  tab: 'rules',
  purposeKey: null,
  ruleId: null,
  siteId: null,
  status: 'all',
  source: 'all',
  page: 1,
}

function emptyList<T>(limit: number): ListState<T> {
  return { phase: 'needs_token', items: [], total: 0, page: 1, limit, error: null }
}

export function useIntake(options: UseIntakeOptions = {}) {
  const api = options.api ?? intakeApi
  const limit = options.limit ?? 25
  const categoryOf = options.categoryOf ?? (() => null)
  const pollIntervalMs = options.pollIntervalMs ?? 3000
  const maxPollFailures = options.maxPollFailures ?? 3

  const view = shallowRef<IntakeView>({ ...DEFAULT_VIEW })
  const token = shallowRef('')
  const rules = shallowRef<ListState<IntakeRule>>(emptyList<IntakeRule>(limit))
  const jobs = shallowRef<ListState<IntakeJob>>(emptyList<IntakeJob>(limit))
  const preview = shallowRef<PreviewState>({ phase: 'closed' })
  const jobDetail = shallowRef<Record<string, IntakeJob>>({})
  const detailLoadingId = shallowRef<string | null>(null)
  const detailError = shallowRef<unknown>(null)
  const eligibility = shallowRef<EligibilityState>({ phase: 'idle' })
  const execution = shallowRef<ExecutionView | null>(null)
  const notice = shallowRef<Notice | null>(null)
  const mutating = shallowRef(false)

  let rulesController: AbortController | null = null
  let jobsController: AbortController | null = null
  let previewController: AbortController | null = null
  let detailController: AbortController | null = null
  let eligibilityController: AbortController | null = null
  let rulesSequence = 0
  let jobsSequence = 0
  let previewSequence = 0
  let detailSequence = 0
  let eligibilitySequence = 0

  let pollTimer: ReturnType<typeof setTimeout> | null = null
  let pollController: AbortController | null = null
  let pollSequence = 0
  let previewPage = 1

  const hasToken = computed(() => token.value.trim() !== '')

  const rulesByPurpose = computed(() => groupRules(rules.value.items, categoryOf))

  const queueSites = computed(() => jobSiteOptions(jobs.value.items))

  const hasQueueFilters = computed(
    () =>
      view.value.ruleId !== null ||
      view.value.siteId !== null ||
      view.value.status !== 'all' ||
      view.value.source !== 'all',
  )

  function setNeedsToken() {
    rulesController?.abort()
    jobsController?.abort()
    detailController?.abort()
    rulesSequence++
    jobsSequence++
    detailSequence++
    rules.value = { ...emptyList<IntakeRule>(limit), page: 1 }
    jobs.value = { ...emptyList<IntakeJob>(limit), page: view.value.page }
    jobDetail.value = {}
    preview.value = { phase: 'closed' }
    eligibility.value = { phase: 'idle' }
  }

  async function loadRules() {
    const controller = new AbortController()
    rulesController?.abort()
    rulesController = controller
    const id = ++rulesSequence
    rules.value = { ...rules.value, phase: 'loading', error: null }

    try {
      const result = await api.fetchRules(token.value, { signal: controller.signal })
      if (id !== rulesSequence) return
      rules.value = {
        phase: 'ready',
        items: result.items,
        total: result.items.length,
        page: 1,
        limit,
        error: null,
      }
    } catch (error) {
      if (id !== rulesSequence) return
      if (error instanceof IntakeApiError && error.kind === 'cancelled') return
      rules.value = { phase: 'error', items: [], total: 0, page: 1, limit, error }
    }
  }

  async function loadJobs() {
    const controller = new AbortController()
    jobsController?.abort()
    jobsController = controller
    const id = ++jobsSequence
    jobs.value = { ...jobs.value, phase: 'loading', error: null }

    const query: JobQuery = {
      rule_id: view.value.ruleId ?? undefined,
      site_id: view.value.siteId ?? undefined,
      status: view.value.status,
      source: view.value.source,
      page: view.value.page,
      limit,
    }

    try {
      const result = await api.fetchJobs(query, token.value, { signal: controller.signal })
      if (id !== jobsSequence) return
      // 过滤与分页由服务端执行：items 与 total 都是当前请求的事实，不再本地二次筛选，
      // 因此改变筛选不会影响规则或执行范围。
      jobs.value = {
        phase: 'ready',
        items: result.items,
        total: result.total,
        page: result.page,
        limit: result.limit || limit,
        error: null,
      }
    } catch (error) {
      if (id !== jobsSequence) return
      if (error instanceof IntakeApiError && error.kind === 'cancelled') return
      jobs.value = { phase: 'error', items: [], total: 0, page: view.value.page, limit, error }
    }
  }

  async function reload() {
    if (!token.value.trim()) {
      setNeedsToken()
      return
    }
    await Promise.all([loadRules(), loadJobs()])
  }

  function setToken(value: string) {
    const next = value.trim()
    token.value = next
    notice.value = null
    if (!next) {
      setNeedsToken()
      return
    }
    void reload()
  }

  function clearToken() {
    setToken('')
  }

  function setTab(tab: IntakeTab) {
    if (view.value.tab === tab) return
    view.value = { ...view.value, tab }
    if (tab === 'queue' && jobs.value.phase === 'needs_token' && hasToken.value) void loadJobs()
  }

  /** 只影响规则列表的显示分组，不触发任何写请求。 */
  function setPurpose(purposeKey: string | null) {
    view.value = { ...view.value, purposeKey }
  }

  function applyQueueFilter(patch: Partial<IntakeView>) {
    view.value = { ...view.value, ...patch, page: 1 }
    void loadJobs()
  }

  function setRuleFilter(ruleId: string | null) {
    applyQueueFilter({ ruleId })
  }

  function setSiteFilter(siteId: string | null) {
    applyQueueFilter({ siteId })
  }

  function setStatusFilter(status: JobStatus | 'all') {
    applyQueueFilter({ status })
  }

  function setSourceFilter(source: JobSource | 'all') {
    applyQueueFilter({ source })
  }

  function clearQueueFilters() {
    applyQueueFilter({ ruleId: null, siteId: null, status: 'all', source: 'all' })
  }

  function setPage(page: number) {
    if (page < 1 || page === view.value.page) return
    view.value = { ...view.value, page }
    void loadJobs()
  }

  function dismissNotice() {
    notice.value = null
  }

  /** 打开规则详情预览：只调用只读的 preview，不改变规则状态。 */
  async function loadPreview(ruleId: string, page: number) {
    const controller = new AbortController()
    previewController?.abort()
    previewController = controller
    const id = ++previewSequence
    previewPage = page
    preview.value = { phase: 'loading', ruleId }

    try {
      const result = await api.previewRule(
        ruleId,
        token.value,
        { page, limit },
        { signal: controller.signal },
      )
      if (id !== previewSequence) return
      previewPage = result.page
      preview.value = { phase: 'ready', ruleId, preview: result }
    } catch (error) {
      if (id !== previewSequence) return
      if (error instanceof IntakeApiError && error.kind === 'cancelled') return
      preview.value = { phase: 'error', ruleId, error }
    }
  }

  function openPreview(ruleId: string) {
    // 目录可能在两次预览之间变化，打开时总是回到第一页。
    return loadPreview(ruleId, 1)
  }

  /** 预览翻页是新的只读快照；统计数字以本次响应为准。 */
  function setPreviewPage(ruleId: string, page: number) {
    if (page < 1 || page === previewPage) return
    return loadPreview(ruleId, page)
  }

  function closePreview() {
    previewController?.abort()
    previewSequence++
    preview.value = { phase: 'closed' }
  }

  /** 载入单模型任务详情；展开/收起之间缓存，不重新拉整张队列。 */
  async function loadJob(id: string) {
    const controller = new AbortController()
    detailController?.abort()
    detailController = controller
    const seq = ++detailSequence
    detailLoadingId.value = id
    detailError.value = null

    try {
      const result = await api.fetchJob(id, token.value, { signal: controller.signal })
      if (seq !== detailSequence) return
      jobDetail.value = { ...jobDetail.value, [id]: result }
    } catch (error) {
      if (seq !== detailSequence) return
      if (error instanceof IntakeApiError && error.kind === 'cancelled') return
      detailError.value = error
    } finally {
      if (seq === detailSequence) detailLoadingId.value = null
    }
  }

  async function createRule(input: CreateRuleInput) {
    mutating.value = true
    try {
      const value = await api.createRule(input, token.value)
      notice.value = {
        tone: 'success',
        text: '已创建规则，默认停用；预览和保存都不会隐式启用。',
      }
      await loadRules()
      return { ok: true as const, value }
    } catch (error) {
      notice.value = { tone: 'error', text: describeIntakeError(error).title }
      return { ok: false as const, error }
    } finally {
      mutating.value = false
    }
  }

  async function saveRule(
    id: string,
    expectedVersion: number,
    input: UpdateRuleInput['rule'],
  ) {
    mutating.value = true
    try {
      const value = await api.updateRule(id, { expected_version: expectedVersion, rule: input }, token.value)
      notice.value = { tone: 'success', text: '已保存规则；版本号已更新。' }
      await loadRules()
      return { ok: true as const, value }
    } catch (error) {
      // 409 不覆盖服务端内容：界面保留草稿，提示刷新后重新核对。
      notice.value = { tone: 'error', text: describeIntakeError(error).title }
      return { ok: false as const, error }
    } finally {
      mutating.value = false
    }
  }

  /** 启停同样走 PUT；停用不会改写已完成任务或下游线路。 */
  async function toggleRule(rule: IntakeRule) {
    return saveRule(rule.id, rule.version, {
      name: rule.name,
      tag_keys: rule.tag_keys,
      match_mode: rule.match_mode,
      allow_suggested_tags: rule.allow_suggested_tags,
      max_multiplier: rule.max_multiplier,
      plan: rule.plan,
      target: rule.target,
      enabled: !rule.enabled,
    })
  }

  function describeEnqueue(result: ManualEnqueueResult): Notice {
    const created = result.items.filter((item) => item.created).length
    const existing = result.items.length - created
    const excluded = result.excluded.length
    if (created === 0 && existing > 0 && excluded === 0) {
      return {
        tone: 'warning',
        text: `没有新建任务：这 ${existing} 条线路已按同一规则版本、线路和方案入队，已跳过重复提交。`,
      }
    }
    if (excluded > 0) {
      return {
        tone: 'warning',
        text: `已入队 ${created} 条；另有 ${excluded} 条未通过执行前复核，未入队。通过后只会进入待管理员确认。`,
      }
    }
    return {
      tone: 'success',
      text: `已入队 ${created} 条模型任务；通过后只进入待管理员确认。`,
    }
  }

  function stopExecutionPolling() {
    pollSequence++
    if (pollTimer !== null) {
      clearTimeout(pollTimer)
      pollTimer = null
    }
    pollController?.abort()
    pollController = null
    if (execution.value) execution.value = { ...execution.value, polling: false }
  }

  function schedulePoll(executionId: string) {
    if (pollTimer !== null) clearTimeout(pollTimer)
    pollTimer = setTimeout(() => {
      pollTimer = null
      void pollExecution(executionId)
    }, pollIntervalMs)
  }

  /** 轮询执行状态；completed/blocked、连续失败达上限或组件销毁后停止。 */
  async function pollExecution(executionId: string) {
    const current = execution.value
    if (!current || current.execution.id !== executionId) return
    const seq = ++pollSequence
    const controller = new AbortController()
    pollController?.abort()
    pollController = controller

    try {
      const next = await api.fetchExecution(executionId, token.value, { signal: controller.signal })
      if (seq !== pollSequence) return
      const done = next.status === 'completed' || next.status === 'blocked'
      execution.value = {
        ...current,
        execution: next,
        polling: !done,
        failures: 0,
      }
      void loadExecutionItems(executionId, 1)
      if (done) {
        await loadJobs()
        return
      }
      schedulePoll(executionId)
    } catch (error) {
      if (seq !== pollSequence) return
      if (error instanceof IntakeApiError && error.kind === 'cancelled') return
      const failures = (current.failures ?? 0) + 1
      const giveUp = failures >= maxPollFailures
      execution.value = {
        ...current,
        polling: !giveUp,
        failures,
      }
      if (!giveUp) schedulePoll(executionId)
    }
  }

  async function loadExecutionItems(executionId: string, page: number) {
    const current = execution.value
    if (!current || current.execution.id !== executionId) return
    const limitForItems = current.items.limit || limit
    execution.value = {
      ...current,
      items: { ...current.items, phase: 'loading', error: null, page },
    }
    try {
      const result = await api.fetchExecutionItems(
        executionId,
        { page, limit: limitForItems },
        token.value,
      )
      const latest = execution.value
      if (!latest || latest.execution.id !== executionId) return
      execution.value = {
        ...latest,
        items: {
          phase: 'ready',
          items: result.items,
          total: result.total,
          page: result.page,
          limit: result.limit || limitForItems,
          error: null,
        },
      }
    } catch (error) {
      if (error instanceof IntakeApiError && error.kind === 'cancelled') return
      const latest = execution.value
      if (!latest || latest.execution.id !== executionId) return
      execution.value = {
        ...latest,
        items: { ...latest.items, phase: 'error', error },
      }
    }
  }

  function setExecutionPage(executionId: string, page: number) {
    const current = execution.value
    if (!current || page < 1 || page === current.items.page) return
    void loadExecutionItems(executionId, page)
  }

  /** 手动恢复轮询（例如断网后重试），不改变当前执行。 */
  function resumeExecutionPolling() {
    const current = execution.value
    if (!current) return
    execution.value = { ...current, polling: true, failures: 0 }
    void pollExecution(current.execution.id)
  }

  function closeExecution() {
    stopExecutionPolling()
    execution.value = null
  }

  /**
   * 入队：每次管理员确认入队生成新的 request_key。
   * 网络重试由调用方复用同一个键；同键同版本只会得到原执行并标记 replayed。
   */
  async function enqueueRule(rule: IntakeRule, requestKey: string | null) {
    mutating.value = true
    try {
      const value = await api.enqueueRule(rule.id, rule.version, requestKey, token.value)
      const exec = value.execution
      execution.value = {
        execution: exec,
        replayed: value.replayed,
        items: { phase: 'needs_token', items: [], total: 0, page: 1, limit, error: null },
        polling: exec.status === 'queued' || exec.status === 'running',
        failures: 0,
      }
      notice.value = value.replayed
        ? {
            tone: 'warning',
            text: '复用了同一个请求键：这是历史执行的回执，不代表重新复核过当前目录。需要重新复核请发起新执行。',
          }
        : {
            tone: 'success',
            text: `已创建执行，正在处理 ${exec.total} 条候选线路；执行完成只表示遍历完范围，不代表模型通过。`,
          }
      void loadExecutionItems(exec.id, 1)
      if (exec.status === 'queued' || exec.status === 'running') schedulePoll(exec.id)
      await loadJobs()
      return { ok: true as const, value }
    } catch (error) {
      notice.value = { tone: 'error', text: describeIntakeError(error).title }
      return { ok: false as const, error }
    } finally {
      mutating.value = false
    }
  }

  /** 目录手动入口：先走后端资格检查，再由管理员决定是否入队。 */
  async function checkEligibility(
    lineId: string,
    modelName: string,
    maxMultiplier: string | null,
  ) {
    const controller = new AbortController()
    eligibilityController?.abort()
    eligibilityController = controller
    const id = ++eligibilitySequence
    eligibility.value = { phase: 'loading', lineId }

    try {
      const result = await api.fetchLineEligibility(lineId, maxMultiplier, token.value, {
        signal: controller.signal,
      })
      if (id !== eligibilitySequence) return { ok: false as const, error: new IntakeApiError('cancelled') }
      eligibility.value = { phase: 'ready', lineId, modelName, result }
      return { ok: true as const, value: result }
    } catch (error) {
      if (id !== eligibilitySequence) return { ok: false as const, error }
      if (error instanceof IntakeApiError && error.kind === 'cancelled') return { ok: false as const, error }
      eligibility.value = { phase: 'error', lineId, error }
      return { ok: false as const, error }
    }
  }

  function closeEligibility() {
    eligibilityController?.abort()
    eligibilitySequence++
    eligibility.value = { phase: 'idle' }
  }

  async function createManualJobs(lineIds: string[], maxMultiplier: string, plan: IntakeJob['plan']) {
    mutating.value = true
    try {
      const value = await api.createManualJobs({ line_ids: lineIds, max_multiplier: maxMultiplier, plan }, token.value)
      notice.value = describeEnqueue(value)
      await loadJobs()
      return { ok: true as const, value }
    } catch (error) {
      notice.value = { tone: 'error', text: describeIntakeError(error).title }
      return { ok: false as const, error }
    } finally {
      mutating.value = false
    }
  }

  function stop() {
    stopExecutionPolling()
    rulesController?.abort()
    jobsController?.abort()
    previewController?.abort()
    detailController?.abort()
    eligibilityController?.abort()
    rulesSequence++
    jobsSequence++
    previewSequence++
    detailSequence++
    eligibilitySequence++
  }

  if (getCurrentScope()) onScopeDispose(stop)

  if (options.initialToken) token.value = options.initialToken.trim()

  if (options.autoLoad !== false) {
    if (options.initialToken?.trim()) void reload()
    else setNeedsToken()
  }

  return {
    view,
    token,
    hasToken,
    rules,
    jobs,
    preview,
    jobDetail,
    detailLoadingId,
    detailError,
    eligibility,
    notice,
    mutating,
    rulesByPurpose,
    queueSites,
    hasQueueFilters,
    setToken,
    clearToken,
    setTab,
    setPurpose,
    setRuleFilter,
    setSiteFilter,
    setStatusFilter,
    setSourceFilter,
    clearQueueFilters,
    setPage,
    reload,
    openPreview,
    closePreview,
    loadJob,
    createRule,
    saveRule,
    toggleRule,
    enqueueRule,
    checkEligibility,
    closeEligibility,
    createManualJobs,
    execution,
    setPreviewPage,
    setExecutionPage,
    resumeExecutionPolling,
    closeExecution,
    dismissNotice,
    stop,
  }
}

export type IntakeController = ReturnType<typeof useIntake>
