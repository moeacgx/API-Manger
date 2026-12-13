import { computed, getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import {
  IntakeApiError,
  intakeApi,
  type ApprovalDecision,
  type ApprovalView,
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
import { approvalDecisionCopy, isApprovableJob } from '@/lib/intake-approval'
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

/** idle：尚未发起读取（仅 autoLoad 关闭时出现）。 */
export type LoadPhase = 'idle' | 'loading' | 'ready' | 'error'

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

/**
 * 入队回执状态：
 * - sending   请求在途；重复激活不再发第二个请求。
 * - unknown   结果暂不明（网络、超时、5xx、响应不可解析）：执行可能已被受理。
 * - rejected  服务端明确拒绝（401/403/404/409/422/400）。
 * - accepted  收到有效 202。
 */
export interface EnqueueAttempt {
  ruleId: string
  ruleVersion: number
  requestKey: string
  phase: 'sending' | 'unknown' | 'rejected' | 'accepted'
  error: unknown
  replayed: boolean
  /** 本次请求是否为“丢失回执后的查询重放”。 */
  replaying: boolean
}

export type EligibilityState =
  | { phase: 'idle' }
  | { phase: 'loading'; lineId: string }
  | { phase: 'ready'; lineId: string; modelName: string; result: LineEligibility }
  | { phase: 'error'; lineId: string; error: unknown }

export type ApprovalReadPhase = 'idle' | 'loading' | 'ready' | 'error'
export type ApprovalSubmitPhase = 'sending' | 'accepted' | 'rejected' | 'unknown'

/**
 * 最近一次审批提交的回执：
 * - sending   请求在途；重复点击不再发第二个请求。
 * - accepted  服务端回执同时匹配任务、结果版本和决定。
 * - rejected  403/409 等明确拒绝；403 不结束会话。
 * - unknown   网络、超时、5xx、响应不可解析或版本/决定不匹配。
 * 暂不明与后续读取分开保存：GET 不能证明本次 POST 成功。
 */
export interface ApprovalSubmission {
  phase: ApprovalSubmitPhase
  decision: ApprovalDecision
  expectedVersion: number
  /** 服务端接受时的结果版本；之后的 GET 当前视图不能改写这次结果。 */
  acceptedVersion: number | null
  error: unknown
  /** 提交后是否已完成一次成功的显式读取；未知/拒绝后必须先读取才能再次确认。 */
  reverified: boolean
}

export interface ApprovalState {
  phase: ApprovalReadPhase
  view: ApprovalView | null
  error: unknown
  /** 只在管理员显式提交后产生；不会自动重试。 */
  submission: ApprovalSubmission | null
}

export interface Notice {
  tone: 'success' | 'warning' | 'error'
  text: string
}

export type ActionResult<T> = { ok: true; value: T } | { ok: false; error: unknown }

export interface UseIntakeOptions {
  api?: IntakeApi
  limit?: number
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
  return { phase: 'idle', items: [], total: 0, page: 1, limit, error: null }
}

function emptyApproval(): ApprovalState {
  return { phase: 'idle', view: null, error: null, submission: null }
}

export function useIntake(options: UseIntakeOptions = {}) {
  const api = options.api ?? intakeApi
  const limit = options.limit ?? 25
  const categoryOf = options.categoryOf ?? (() => null)
  const pollIntervalMs = options.pollIntervalMs ?? 3000
  const maxPollFailures = options.maxPollFailures ?? 3

  const view = shallowRef<IntakeView>({ ...DEFAULT_VIEW })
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
  /** 同一规则版本的入队回执；关闭后重开也保留，避免丢回执后换键重发。 */
  const enqueueAttempt = shallowRef<EnqueueAttempt | null>(null)
  /** 审批状态按任务 ID 隔离；不同展开行的读取与提交不会互相覆盖。 */
  const approvalByJob = shallowRef<Record<string, ApprovalState>>({})

  // 会话结束（页面卸载）后不再发起任何请求，也不再安排轮询：
  // 旧会话的组合式函数不能在新会话里继续取数据。
  let stopped = false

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
  let approvalController: AbortController | null = null
  let approvalSequence = 0
  let decisionSequence = 0

  let pollTimer: ReturnType<typeof setTimeout> | null = null
  let pollController: AbortController | null = null
  let pollSequence = 0
  let itemsController: AbortController | null = null
  let itemsSequence = 0
  let previewPage = 1

  const rulesByPurpose = computed(() => groupRules(rules.value.items, categoryOf))

  const queueSites = computed(() => jobSiteOptions(jobs.value.items))

  const hasQueueFilters = computed(
    () =>
      view.value.ruleId !== null ||
      view.value.siteId !== null ||
      view.value.status !== 'all' ||
      view.value.source !== 'all',
  )

  /**
   * 只允许队列中第一条未决定的、已载入审批的待确认模拟规则任务提交决定。
   * - 手动任务、未达标任务直接跳过；
   * - 第一条符合条件的任务尚未显式读取审批时返回 null（不得预取）；
   * - 已决定的任务跳过，继续找下一条，但下一条也必须先显式读取。
   */
  const approvalCandidateId = computed<string | null>(() => {
    for (const job of jobs.value.items) {
      if (!isApprovableJob(job)) continue
      const state = approvalByJob.value[job.id]
      if (!state || state.phase === 'idle' || state.phase === 'loading') return null
      if (state.phase === 'error' || !state.view) return null
      if (state.view.decision === null) return job.id
    }
    return null
  })

  function setApprovalState(jobId: string, state: ApprovalState) {
    approvalByJob.value = { ...approvalByJob.value, [jobId]: state }
  }

  /**
   * 显式读取审批记录。只在管理员点击时调用；展开任务、刷新队列都不预取。
   * 单一请求序号：晚到的旧任务响应不能写进另一个面板。
   */
  async function loadApproval(jobId: string) {
    if (stopped) return
    // 审批路由只属于规则任务；手动任务或当前未载入的任务不发 GET。
    const job = jobs.value.items.find((item) => item.id === jobId)
    if (!job || job.source !== 'rule') return
    // 同一任务的写入在途时不读取：GET 不能证明 POST，也不能替换写入回执。
    if (approvalByJob.value[jobId]?.submission?.phase === 'sending') return
    const controller = new AbortController()
    approvalController?.abort()
    approvalController = controller
    const seq = ++approvalSequence

    const next: Record<string, ApprovalState> = { ...approvalByJob.value }
    for (const [key, state] of Object.entries(next)) {
      // 切换到另一个任务时，旧面板停在“载入中”会永久转圈；恢复为可重新请求。
      if (key !== jobId && state.phase === 'loading') next[key] = { ...state, phase: 'idle' }
    }
    const current = next[jobId] ?? emptyApproval()
    next[jobId] = { ...current, phase: 'loading', error: null }
    approvalByJob.value = next

    try {
      const fetched = await api.fetchApproval(jobId, { signal: controller.signal })
      if (seq !== approvalSequence) return
      // 双保险：DTO 已校验 job_id，这里再拒绝任何串任务的视图。
      if (fetched.job_id !== jobId) {
        setApprovalState(jobId, {
          phase: 'error',
          view: null,
          error: new IntakeApiError('invalid_response'),
          submission: approvalByJob.value[jobId]?.submission ?? null,
        })
        return
      }
      const currentSubmission = approvalByJob.value[jobId]?.submission ?? null
      // 已接受的确定结果不能被落后副本回退；保留该结果，当前视图仍可延后刷新。
      if (
        currentSubmission?.phase === 'accepted' &&
        currentSubmission.acceptedVersion !== null &&
        fetched.version < currentSubmission.acceptedVersion
      ) {
        setApprovalState(jobId, {
          ...(approvalByJob.value[jobId] ?? emptyApproval()),
          phase: 'ready',
          error: null,
        })
        return
      }
      setApprovalState(jobId, {
        phase: 'ready',
        view: fetched,
        error: null,
        submission:
          currentSubmission === null
            ? null
            : currentSubmission.phase === 'unknown' || currentSubmission.phase === 'rejected'
              ? { ...currentSubmission, reverified: true }
              : currentSubmission,
      })
    } catch (error) {
      if (seq !== approvalSequence) return
      if (error instanceof IntakeApiError && error.kind === 'cancelled') return
      setApprovalState(jobId, {
        phase: 'error',
        view: null,
        error,
        submission: approvalByJob.value[jobId]?.submission ?? null,
      })
    }
  }

  /** 服务端明确拒绝的审批结果；403 保留会话，由界面显示权限不足。 */
  function isDefinitiveApprovalRejection(error: unknown): boolean {
    if (!(error instanceof IntakeApiError)) return false
    return (
      error.kind === 'unauthorized' ||
      error.kind === 'forbidden' ||
      error.kind === 'not_found' ||
      error.kind === 'conflict' ||
      error.kind === 'invalid' ||
      error.kind === 'invalid_query'
    )
  }

  /**
   * 提交一次审批决定。只接受第一条未决定的已载入合格任务；
   * confirmedVersion 是确认框捕获的审批版本，必须与当前视图一致。
   * 请求体由 API 层限定为 { expected_version, decision }，绝不自动重试。
   */
  async function decideApproval(
    jobId: string,
    decision: ApprovalDecision,
    confirmedVersion?: number,
  ) {
    if (stopped) return { ok: false as const, error: new IntakeApiError('cancelled') }
    const state = approvalByJob.value[jobId]
    const job = jobs.value.items.find((item) => item.id === jobId)
    const view = state?.view ?? null
    const capturedVersion = confirmedVersion ?? view?.version
    if (
      !state ||
      state.phase !== 'ready' ||
      !view ||
      !job ||
      approvalCandidateId.value !== jobId ||
      !isApprovableJob(job) ||
      view.job_id !== jobId ||
      view.decision !== null ||
      view.simulated !== true ||
      !Number.isSafeInteger(view.version) ||
      view.version < 0 ||
      !Number.isSafeInteger(view.version + 1) ||
      capturedVersion === undefined ||
      !Number.isSafeInteger(capturedVersion) ||
      capturedVersion < 0 ||
      capturedVersion !== view.version ||
      state.submission?.phase === 'sending' ||
      state.submission?.phase === 'accepted' ||
      (state.submission !== null && !state.submission.reverified)
    ) {
      // 条件不满足时宁可不写：目标/版本/资格只能来自服务端当前事实。
      return { ok: false as const, error: new IntakeApiError('cancelled') }
    }

    const expectedVersion = capturedVersion
    const seq = ++decisionSequence
    const pending: ApprovalSubmission = {
      phase: 'sending',
      decision,
      expectedVersion,
      acceptedVersion: null,
      error: null,
      reverified: false,
    }
    setApprovalState(jobId, { ...state, submission: pending })
    mutating.value = true
    try {
      const receipt = await api.decideApproval(jobId, {
        expected_version: expectedVersion,
        decision,
      })
      if (stopped || seq !== decisionSequence) {
        return { ok: false as const, error: new IntakeApiError('cancelled') }
      }
      // 正向回执必须同时匹配任务、结果版本与决定；缺一即按结果不明处理。
      if (
        receipt.job_id !== jobId ||
        receipt.version !== expectedVersion + 1 ||
        receipt.decision !== decision ||
        receipt.simulated !== true
      ) {
        const error = new IntakeApiError('invalid_response')
        setApprovalState(jobId, {
          ...(approvalByJob.value[jobId] ?? emptyApproval()),
          submission: { ...pending, phase: 'unknown', error },
        })
        notice.value = {
          tone: 'warning',
          text: '审批回执与提交内容不一致：结果暂不明。请重新读取审批状态确认，不要重复提交。',
        }
        return { ok: false as const, error }
      }
      setApprovalState(jobId, {
        phase: 'ready',
        view: receipt,
        error: null,
        submission: { ...pending, phase: 'accepted', acceptedVersion: receipt.version },
      })
      notice.value = {
        tone: 'success',
        text:
          decision === 'approve'
            ? `已记录批准（模拟）：审批版本 v${receipt.version}。只创建本地模拟绑定任务，不会向任何下游实例发起真实请求。`
            : `已记录拒绝（模拟）：审批版本 v${receipt.version}。服务端没有创建模拟绑定任务，也不会发起真实下游请求。`,
      }
      return { ok: true as const, value: receipt }
    } catch (error) {
      if (stopped || seq !== decisionSequence) {
        return { ok: false as const, error: new IntakeApiError('cancelled') }
      }
      const phase: ApprovalSubmitPhase = isDefinitiveApprovalRejection(error)
        ? 'rejected'
        : 'unknown'
      setApprovalState(jobId, {
        ...(approvalByJob.value[jobId] ?? emptyApproval()),
        submission: { ...pending, phase, error },
      })
      notice.value =
        phase === 'rejected'
          ? { tone: 'error', text: describeIntakeError(error).title }
          : {
              tone: 'warning',
              text: '暂未收到审批回执：结果未知。请重新读取审批状态确认；不要重复提交。',
            }
      return { ok: false as const, error }
    } finally {
      if (seq === decisionSequence) mutating.value = false
    }
  }

  async function loadRules() {
    if (stopped) return
    const controller = new AbortController()
    rulesController?.abort()
    rulesController = controller
    const id = ++rulesSequence
    rules.value = { ...rules.value, phase: 'loading', error: null }

    try {
      const result = await api.fetchRules({ signal: controller.signal })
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
    if (stopped) return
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
      const result = await api.fetchJobs(query, { signal: controller.signal })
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
    await Promise.all([loadRules(), loadJobs()])
  }

  function setTab(tab: IntakeTab) {
    if (view.value.tab === tab) return
    view.value = { ...view.value, tab }
    if (tab === 'queue' && jobs.value.phase === 'idle') void loadJobs()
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
    if (stopped) return
    const controller = new AbortController()
    previewController?.abort()
    previewController = controller
    const id = ++previewSequence
    previewPage = page
    preview.value = { phase: 'loading', ruleId }

    try {
      const result = await api.previewRule(
        ruleId,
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
    if (stopped) return
    const controller = new AbortController()
    detailController?.abort()
    detailController = controller
    const seq = ++detailSequence
    detailLoadingId.value = id
    detailError.value = null

    try {
      const result = await api.fetchJob(id, { signal: controller.signal })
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
      const value = await api.createRule(input)
      closePreview()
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
      const value = await api.updateRule(id, { expected_version: expectedVersion, rule: input })
      closePreview()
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
      min_multiplier: rule.min_multiplier ?? null,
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

  // ---- 执行进度 ----

  /** 只暂停客户端请求：后台执行继续，已查到的内容保持可见。 */
  function pauseExecutionPolling() {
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
    if (stopped) return
    if (pollTimer !== null) clearTimeout(pollTimer)
    pollTimer = setTimeout(() => {
      pollTimer = null
      void pollExecution(executionId)
    }, pollIntervalMs)
  }

  /** 轮询执行状态；completed/blocked、连续失败达上限或组件销毁后停止。 */
  async function pollExecution(executionId: string) {
    if (stopped) return
    const current = execution.value
    if (!current || current.execution.id !== executionId) return
    const seq = ++pollSequence
    const controller = new AbortController()
    pollController?.abort()
    pollController = controller

    try {
      const next = await api.fetchExecution(executionId, { signal: controller.signal })
      if (seq !== pollSequence) return
      const latest = execution.value
      if (!latest || latest.execution.id !== executionId) return
      const done = next.status === 'completed' || next.status === 'blocked'
      // 自动刷新查询用户当前选中的页，不把明细拉回第一页。
      const page = latest.items.page || 1
      execution.value = { ...latest, execution: next, polling: !done, failures: 0 }
      void loadExecutionItems(executionId, page)
      if (done) {
        await loadJobs()
        return
      }
      schedulePoll(executionId)
    } catch (error) {
      if (seq !== pollSequence) return
      if (error instanceof IntakeApiError && error.kind === 'cancelled') return
      const latest = execution.value
      if (!latest || latest.execution.id !== executionId) return
      const failures = latest.failures + 1
      const giveUp = failures >= maxPollFailures
      execution.value = { ...latest, polling: !giveUp, failures }
      if (!giveUp) schedulePoll(executionId)
    }
  }

  /**
   * 明细查询有独立的取消与序号：切页、关闭、会话结束或卸载后，
   * 晚到的旧响应不能覆盖当前页，也不能还原旧会话的数据。
   */
  async function loadExecutionItems(executionId: string, page: number) {
    if (stopped) return
    const current = execution.value
    if (!current || current.execution.id !== executionId) return
    const controller = new AbortController()
    itemsController?.abort()
    itemsController = controller
    const seq = ++itemsSequence
    const limitForItems = current.items.limit || limit
    execution.value = {
      ...current,
      items: { ...current.items, phase: 'loading', error: null, page },
    }
    try {
      const result = await api.fetchExecutionItems(
        executionId,
        { page, limit: limitForItems },
        { signal: controller.signal },
      )
      if (seq !== itemsSequence) return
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
      if (seq !== itemsSequence) return
      if (error instanceof IntakeApiError && error.kind === 'cancelled') return
      const latest = execution.value
      if (!latest || latest.execution.id !== executionId) return
      execution.value = { ...latest, items: { ...latest.items, phase: 'error', error } }
    }
  }

  function setExecutionPage(executionId: string, page: number) {
    const current = execution.value
    if (!current || page < 1 || page === current.items.page) return
    void loadExecutionItems(executionId, page)
  }

  /** 同页重试：错误视图的「重试」必须真的发请求，不能被换页 guard 拦下。 */
  function retryExecutionItems(executionId?: string) {
    const current = execution.value
    const id = executionId ?? current?.execution.id
    if (!current || !id || current.execution.id !== id) return
    void loadExecutionItems(id, current.items.page || 1)
  }

  /** 恢复在当前执行、当前页继续轮询。 */
  function resumeExecutionPolling() {
    const current = execution.value
    if (!current) return
    const status = current.execution.status
    if (status !== 'queued' && status !== 'running') return
    execution.value = { ...current, polling: true, failures: 0 }
    void pollExecution(current.execution.id)
  }

  /** 关闭：取消刷新与明细，并清空这块执行数据。 */
  function closeExecution() {
    pauseExecutionPolling()
    itemsController?.abort()
    itemsController = null
    itemsSequence++
    execution.value = null
  }

  // ---- 入队回执 ----

  function newRequestKey(): string {
    return globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random().toString(16).slice(2)}`
  }

  /** 服务端明确拒绝：同一请求键重试也不会变成成功。 */
  function isDefinitiveRejection(error: unknown): boolean {
    if (!(error instanceof IntakeApiError)) return false
    return (
      error.kind === 'unauthorized' ||
      error.kind === 'forbidden' ||
      error.kind === 'not_found' ||
      error.kind === 'conflict' ||
      error.kind === 'invalid' ||
      error.kind === 'invalid_query'
    )
  }

  function startExecution(exec: Execution, replayed: boolean) {
    execution.value = {
      execution: exec,
      replayed,
      items: { phase: 'loading', items: [], total: 0, page: 1, limit, error: null },
      polling: exec.status === 'queued' || exec.status === 'running',
      failures: 0,
    }
    void loadExecutionItems(exec.id, 1)
    if (exec.status === 'queued' || exec.status === 'running') schedulePoll(exec.id)
  }

  /**
   * 提交入队。同一规则版本复用已有请求键：关闭后重开、重复激活、
   * 丢失回执后的查询重放都不会换键，也不会重复创建执行。
   */
  async function sendEnqueue(rule: IntakeRule, opts: { replay?: boolean } = {}) {
    const existing = enqueueAttempt.value
    const same =
      existing !== null &&
      existing.ruleId === rule.id &&
      existing.ruleVersion === rule.version
    // 重复激活保护：进行中的同一操作不再发第二个请求。
    if (same && existing.phase === 'sending') {
      return { ok: false as const, error: new IntakeApiError('cancelled') }
    }
    const base: EnqueueAttempt = same
      ? existing
      : {
          ruleId: rule.id,
          ruleVersion: rule.version,
          requestKey: newRequestKey(),
          phase: 'sending',
          error: null,
          replayed: false,
          replaying: false,
        }
    const attempt: EnqueueAttempt = {
      ...base,
      phase: 'sending',
      error: null,
      replaying: opts.replay === true,
    }
    enqueueAttempt.value = attempt
    mutating.value = true
    try {
      const value = await api.enqueueRule(rule.id, rule.version, attempt.requestKey)
      // 请求期间若会话结束或丢弃了回执，晚到的响应不能还原旧会话的执行。
      if (stopped || enqueueAttempt.value?.requestKey !== attempt.requestKey) {
        return { ok: false as const, error: new IntakeApiError('cancelled') }
      }
      enqueueAttempt.value = {
        ...attempt,
        phase: 'accepted',
        replayed: value.replayed,
        replaying: false,
      }
      startExecution(value.execution, value.replayed)
      notice.value = value.replayed
        ? {
            tone: 'warning',
            text: '复用了同一个请求键：这是历史执行的回执，不代表重新复核过当前目录。需要重新复核请发起新执行。',
          }
        : {
            tone: 'success',
            text: `已创建执行，正在处理 ${value.execution.total} 条候选线路；执行完成只表示遍历完范围，不代表模型通过。`,
          }
      if (!value.replayed) await loadJobs()
      return { ok: true as const, value }
    } catch (error) {
      if (enqueueAttempt.value?.requestKey !== attempt.requestKey) {
        return { ok: false as const, error }
      }
      const phase: EnqueueAttempt['phase'] = isDefinitiveRejection(error) ? 'rejected' : 'unknown'
      enqueueAttempt.value = { ...attempt, phase, error, replaying: false }
      notice.value =
        phase === 'rejected'
          ? { tone: 'error', text: describeIntakeError(error).title }
          : {
              tone: 'warning',
              text: '暂未收到入队回执：执行可能已被受理。请用同一请求键查询重放，不要换新键。',
            }
      return { ok: false as const, error }
    } finally {
      mutating.value = false
    }
  }

  /** 丢失回执后的默认恢复：原规则 ID/版本与同一请求键重放查询。 */
  function replayEnqueue(rule: IntakeRule) {
    return sendEnqueue(rule, { replay: true })
  }

  /** 只有管理员明确要求重新复核时才换新键。 */
  function startNewReview(rule: IntakeRule) {
    enqueueAttempt.value = null
    return sendEnqueue(rule)
  }

  function dismissEnqueueAttempt() {
    if (enqueueAttempt.value?.phase === 'sending') return
    enqueueAttempt.value = null
  }

  /** 目录手动入口：先走后端资格检查，再由管理员决定是否入队。 */
  async function checkEligibility(
    lineId: string,
    modelName: string,
    maxMultiplier: string | null,
  ) {
    if (stopped) return { ok: false as const, error: new IntakeApiError('cancelled') }
    const controller = new AbortController()
    eligibilityController?.abort()
    eligibilityController = controller
    const id = ++eligibilitySequence
    eligibility.value = { phase: 'loading', lineId }

    try {
      const result = await api.fetchLineEligibility(lineId, maxMultiplier, {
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
      const value = await api.createManualJobs({ line_ids: lineIds, max_multiplier: maxMultiplier, plan })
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
    stopped = true
    pauseExecutionPolling()
    itemsController?.abort()
    itemsController = null
    itemsSequence++
    rulesController?.abort()
    jobsController?.abort()
    previewController?.abort()
    detailController?.abort()
    eligibilityController?.abort()
    approvalController?.abort()
    approvalController = null
    rulesSequence++
    jobsSequence++
    previewSequence++
    detailSequence++
    eligibilitySequence++
    approvalSequence++
    decisionSequence++
  }

  if (getCurrentScope()) onScopeDispose(stop)

  if (options.autoLoad !== false) void reload()

  return {
    view,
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
    approvalByJob,
    approvalCandidateId,
    loadApproval,
    decideApproval,
    createRule,
    saveRule,
    toggleRule,
    enqueueAttempt,
    sendEnqueue,
    replayEnqueue,
    startNewReview,
    dismissEnqueueAttempt,
    checkEligibility,
    closeEligibility,
    createManualJobs,
    execution,
    setPreviewPage,
    setExecutionPage,
    retryExecutionItems,
    resumeExecutionPolling,
    pauseExecutionPolling,
    closeExecution,
    dismissNotice,
    stop,
  }
}

export type IntakeController = ReturnType<typeof useIntake>
