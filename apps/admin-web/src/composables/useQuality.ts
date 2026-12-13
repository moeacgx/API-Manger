import { computed, getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import {
  isValidSiteId,
  newOperationKey,
  qualityApi,
  QualityApiError,
  type CandidateResult,
  type EvidenceItem,
  type EvidenceQuery,
  type Operation,
  type PlanDetail,
  type PlanSpec,
  type QualityApi,
  type QualityJob,
  type ArtifactFile,
  type ArtifactItem,
  type ArtifactList,
  type SavePlanResult,
  type Source,
} from '@/api/quality'
import { describeQualityError, isExecutionUnconfirmed } from '@/lib/quality-error'

// 正式「模型测试」状态机。
//
// 安全与一致性约束：
// - 每个异步读取都带序号，只允许当前方案、当前序号的响应写入界面；
//   切换方案/页面或退出后，迟到响应被丢弃。
// - 执行只用同一 operation_key + 同一 expected_version 重放；未确认时不换键。
// - 保存 409 不覆盖服务端内容：保留草稿，等管理员显式读取新版本后再决定。
// - 自动刷新只是停止/恢复浏览器读取，不改变服务端执行。
// - 预算、轮次、来源都原样显示，缺失留空。

export type LoadPhase = 'idle' | 'loading' | 'ready' | 'error'

export type RowPhase = 'pending' | 'loading' | 'ready' | 'error' | 'forbidden'

export interface PlanRow {
  key: string
  version: number
  detail: PlanDetail | null
  phase: RowPhase
  error: unknown
}

export interface PlanListState {
  phase: LoadPhase
  rows: PlanRow[]
  nextAfter: string | null
  hasMore: boolean
  error: unknown
}

export interface PlanDetailState {
  phase: LoadPhase
  key: string | null
  plan: PlanDetail | null
  error: unknown
}

export interface OperationState {
  phase: LoadPhase
  key: string | null
  operation: Operation | null
  error: unknown
  /** 是否自动刷新；只影响浏览器读取。 */
  polling: boolean
  failures: number
  updatedAt: number | null
}

/**
 * 入队回执状态：
 * - sending   请求在途。
 * - accepted  收到有效 202。
 * - unknown   回执未确认（网络、超时、5xx、不可解析）：可能已受理，只能按原键重放。
 * - rejected  服务端明确拒绝（401/403/404/409/422/400）。
 */
export type EnqueuePhase = 'sending' | 'accepted' | 'unknown' | 'rejected'

export interface EnqueueAttempt {
  planKey: string
  planVersion: number
  operationKey: string
  phase: EnqueuePhase
  error: unknown
  replayed: boolean
}

export interface CancelState {
  busyJobId: string | null
  error: unknown
}

export interface EvidenceFilters {
  from: string | null
  until: string | null
  source: Source | null
  /** 正式渠道（站点）筛选；null/缺省表示不限。出站时转为 site_id。 */
  siteId?: string | null
}

export interface EvidenceState {
  phase: LoadPhase
  key: string | null
  items: EvidenceItem[]
  nextAfter: number | null
  hasMore: boolean
  limit: number
  filters: EvidenceFilters
  error: unknown
  loadingMore: boolean
  /** 最近一次发起证据读取的单调请求序号（跨 reset/换方案也只增不减）。 */
  requestSeq: number
  /** 当前 items 来自哪一次读取的请求序号；尚无已应用的读取时为 0。 */
  appliedSeq: number
  /** 当前 items 是否来自一次完整历史读取（reset），而非旧列表上的分页追加。 */
  appliedFull: boolean
}

export interface CandidateState {
  phase: 'idle' | 'loading' | 'ready' | 'error'
  jobId: string | null
  result: CandidateResult | null
  error: unknown
}

export interface SaveConflict {
  key: string
  /** 本次提交用的版本；0 表示新建。 */
  attemptedVersion: number
  /** 显式读取服务端后才知道；null 表示还没读取。 */
  serverVersion: number | null
}

export interface Notice {
  tone: 'success' | 'warning' | 'error'
  text: string
}

export type ActionResult<T> = { ok: true; value: T } | { ok: false; error: unknown }

/** 单个任务的作品读取状态；按任务 ID 分开保存，互不覆盖。 */
export interface ArtifactState {
  phase: 'idle' | 'loading' | 'ready' | 'error'
  list: ArtifactList | null
  error: unknown
  /** 正在下载的引用；同一时间只允许一个下载。 */
  downloading: string | null
  downloadError: { reference: string; error: unknown } | null
  /** 本会话内已触发保存的引用；只说明“已交给浏览器下载”，不代表复核或通过。 */
  saved: string[]
}

function idleArtifacts(): ArtifactState {
  return { phase: 'idle', list: null, error: null, downloading: null, downloadError: null, saved: [] }
}

/** 把 Blob 交给浏览器保存：对象 URL 只用于这一次下载，立即回收，不渲染、不打开。 */
export function saveBlobAsDownload(file: ArtifactFile): void {
  const url = URL.createObjectURL(file.blob)
  const anchor = document.createElement('a')
  anchor.href = url
  anchor.download = file.filename
  anchor.rel = 'noopener'
  anchor.style.display = 'none'
  document.body.appendChild(anchor)
  anchor.click()
  anchor.remove()
  setTimeout(() => URL.revokeObjectURL(url), 0)
}

export interface UseQualityOptions {
  /** 仅测试注入：替换浏览器保存动作。 */
  saveFile?: (file: ArtifactFile) => void
  api?: QualityApi
  limit?: number
  autoLoad?: boolean
  pollIntervalMs?: number
  maxPollFailures?: number
  /** 单个方案列表页的并发读取上限，避免一次打满浏览器连接。 */
  detailConcurrency?: number
}

const DEFAULT_FILTERS: EvidenceFilters = { from: null, until: null, source: null, siteId: null }

function idleOperation(key: string | null = null): OperationState {
  return {
    phase: 'idle',
    key,
    operation: null,
    error: null,
    polling: false,
    failures: 0,
    updatedAt: null,
  }
}

function idleEvidence(key: string | null, limit: number, requestSeq = 0): EvidenceState {
  return {
    phase: 'idle',
    key,
    items: [],
    nextAfter: null,
    hasMore: false,
    limit,
    filters: { ...DEFAULT_FILTERS },
    error: null,
    loadingMore: false,
    requestSeq,
    appliedSeq: 0,
    appliedFull: false,
  }
}

function idleCandidate(): CandidateState {
  return { phase: 'idle', jobId: null, result: null, error: null }
}

export function hasLiveJobs(operation: Operation): boolean {
  return operation.items.some((job) => job.status === 'queued' || job.status === 'running')
}

function isCancelled(error: unknown): boolean {
  return error instanceof QualityApiError && error.kind === 'cancelled'
}

/** 证据时间窗校验；与服务端 History::validate 的左闭右开和 366 天上限一致。 */
export function evidenceWindowError(
  from: string | null,
  until: string | null,
): string | null {
  if (!from || !until) return null
  const start = Date.parse(from)
  const end = Date.parse(until)
  if (Number.isNaN(start) || Number.isNaN(end)) return '时间窗无法识别，请重新选择'
  if (start >= end) return '开始时间必须早于结束时间'
  if (Math.floor((end - start) / 86_400_000) > 366) return '时间窗最长 366 天'
  return null
}

export function useQuality(options: UseQualityOptions = {}) {
  const api = options.api ?? qualityApi
  const limit = options.limit ?? 50
  const pollIntervalMs = options.pollIntervalMs ?? 3000
  const maxPollFailures = options.maxPollFailures ?? 3
  const detailConcurrency = Math.max(1, options.detailConcurrency ?? 4)

  const plans = shallowRef<PlanListState>({
    phase: 'idle',
    rows: [],
    nextAfter: null,
    hasMore: false,
    error: null,
  })
  const selectedKey = shallowRef<string | null>(null)
  const detail = shallowRef<PlanDetailState>({
    phase: 'idle',
    key: null,
    plan: null,
    error: null,
  })
  const operations = shallowRef<Record<string, OperationState>>({})
  const attempts = shallowRef<Record<string, EnqueueAttempt>>({})
  const cancelState = shallowRef<CancelState>({ busyJobId: null, error: null })
  const evidence = shallowRef<EvidenceState>(idleEvidence(null, limit))
  const candidate = shallowRef<CandidateState>(idleCandidate())
  const saveConflict = shallowRef<SaveConflict | null>(null)
  const notice = shallowRef<Notice | null>(null)
  const mutating = shallowRef(false)
  const lineNames = shallowRef<Record<string, string>>({})

  let stopped = false

  let plansController: AbortController | null = null
  let plansSeq = 0
  let rowsEpoch = 0
  const planControllers = new Map<string, AbortController>()
  const planSeqs = new Map<string, number>()

  let evidenceController: AbortController | null = null
  let evidenceSeq = 0

  let candidateController: AbortController | null = null
  let candidateSeq = 0

  // 作品：按任务分开保存；方案切换/会话结束会整体作废，晚到响应不会落到别的任务或新方案上。
  const artifacts = shallowRef<Record<string, ArtifactState>>({})
  const artifactControllers = new Map<string, AbortController>()
  const artifactSeqs = new Map<string, number>()
  let artifactEpoch = 0
  const saveFile = options.saveFile ?? saveBlobAsDownload

  const operationControllers = new Map<string, AbortController>()
  const operationSeqs = new Map<string, number>()
  let pollTimers: Record<string, ReturnType<typeof setTimeout> | undefined> = {}

  // ---- 列表与详情 ----

  function setRow(key: string, patch: Partial<PlanRow>) {
    plans.value = {
      ...plans.value,
      rows: plans.value.rows.map((row) => (row.key === key ? { ...row, ...patch } : row)),
    }
  }

  const queue: string[] = []
  const activeKeys = new Set<string>()
  let activeLoads = 0

  function pump() {
    while (activeLoads < detailConcurrency && queue.length > 0) {
      const key = queue.shift()
      if (!key) return
      if (activeKeys.has(key)) continue
      activeKeys.add(key)
      activeLoads += 1
      void loadPlanRow(key).finally(() => {
        activeLoads -= 1
        activeKeys.delete(key)
        pump()
      })
    }
  }

  function enqueueRow(key: string) {
    if (activeKeys.has(key) || queue.includes(key)) return
    queue.push(key)
    pump()
  }

  async function loadPlanRow(key: string): Promise<PlanDetail | null> {
    if (stopped) return null
    const epoch = rowsEpoch
    const controller = new AbortController()
    planControllers.get(key)?.abort()
    planControllers.set(key, controller)
    const seq = (planSeqs.get(key) ?? 0) + 1
    planSeqs.set(key, seq)
    setRow(key, { phase: 'loading', error: null })

    try {
      const value = await api.fetchPlan(key, { signal: controller.signal })
      if (stopped || epoch !== rowsEpoch || planSeqs.get(key) !== seq) return null
      setRow(key, { phase: 'ready', detail: value, version: value.version, error: null })
      if (selectedKey.value === key) {
        detail.value = { phase: 'ready', key, plan: value, error: null }
      }
      return value
    } catch (error) {
      if (stopped || epoch !== rowsEpoch || planSeqs.get(key) !== seq) return null
      if (isCancelled(error)) return null
      const forbidden = error instanceof QualityApiError && error.kind === 'forbidden'
      setRow(key, {
        phase: forbidden ? 'forbidden' : 'error',
        error,
      })
      if (selectedKey.value === key) {
        detail.value = {
          phase: 'error',
          key,
          plan: null,
          error,
        }
      }
      return null
    }
  }

  async function loadPlans(reset = true) {
    if (stopped) return
    const controller = new AbortController()
    plansController?.abort()
    plansController = controller
    const seq = ++plansSeq
    if (reset) {
      rowsEpoch += 1
      queue.length = 0
      for (const pending of planControllers.values()) pending.abort()
      planControllers.clear()
      planSeqs.clear()
      plans.value = {
        phase: 'loading',
        rows: [],
        nextAfter: null,
        hasMore: false,
        error: null,
      }
    } else {
      plans.value = { ...plans.value, phase: 'loading', error: null }
    }

    try {
      const result = await api.fetchPlans(
        reset ? {} : { after: plans.value.nextAfter ?? undefined },
        { signal: controller.signal },
      )
      if (stopped || seq !== plansSeq) return
      const rows = reset ? [] : plans.value.rows.slice()
      for (const item of result.items) {
        if (rows.some((row) => row.key === item.key)) continue
        rows.push({
          key: item.key,
          version: item.version,
          detail: null,
          phase: 'pending',
          error: null,
        })
      }
      plans.value = {
        phase: 'ready',
        rows,
        nextAfter: result.next_after,
        hasMore: result.items.length >= result.limit,
        error: null,
      }
      for (const item of result.items) {
        const row = rows.find((entry) => entry.key === item.key)
        if (row && row.phase === 'pending') enqueueRow(item.key)
      }
      if (!selectedKey.value && rows.length > 0) {
        void selectPlan(rows[0]!.key)
      }
    } catch (error) {
      if (stopped || seq !== plansSeq || isCancelled(error)) return
      plans.value = { ...plans.value, phase: 'error', error }
    }
  }

  function loadMorePlans() {
    if (!plans.value.hasMore || plans.value.phase === 'loading') return
    return loadPlans(false)
  }

  async function selectPlan(key: string) {
    if (stopped || selectedKey.value === key) return
    const previous = selectedKey.value
    if (previous) pausePolling(previous)
    selectedKey.value = key
    candidate.value = idleCandidate()
    resetArtifacts()
    saveConflict.value = null
    resetEvidence(key)

    const row = plans.value.rows.find((entry) => entry.key === key)
    if (row?.phase === 'ready' && row.detail) {
      detail.value = { phase: 'ready', key, plan: row.detail, error: null }
    } else {
      detail.value = { phase: 'loading', key, plan: null, error: null }
      if (row?.phase === 'forbidden' || row?.phase === 'error') {
        detail.value = { phase: 'error', key, plan: null, error: row.error }
      } else if (row?.phase === 'pending' || row?.phase === 'ready') {
        // ready 但没有 detail（例如读取被取消）时重新读取；loading 不重复排队。
        enqueueRow(key)
      }
    }

    void loadEvidence(true)

    const state = operations.value[key]
    if (state?.operation && hasLiveJobs(state.operation)) {
      startPolling(key, state.operation.id)
    }
  }

  async function refreshSelectedPlan() {
    const key = selectedKey.value
    if (!key) return null
    return loadPlanRow(key)
  }

  // ---- 保存与版本冲突 ----

  async function savePlan(
    key: string,
    expectedVersion: number,
    spec: PlanSpec,
  ): Promise<ActionResult<SavePlanResult>> {
    if (stopped) return { ok: false, error: new QualityApiError('cancelled') }
    mutating.value = true
    try {
      const value = await api.savePlan(key, { expected_version: expectedVersion, spec })
      clearSaveConflict()
      notice.value = {
        tone: 'success',
        text: `已保存方案 v${value.version}；旧领取立即失效，预算继续累计在稳定键上。`,
      }
      if (expectedVersion === 0) {
        await loadPlans(true)
        if (selectedKey.value !== key) await selectPlan(key)
      } else {
        await loadPlanRow(key)
      }
      return { ok: true, value }
    } catch (error) {
      if (error instanceof QualityApiError && error.kind === 'conflict') {
        saveConflict.value = { key, attemptedVersion: expectedVersion, serverVersion: null }
        notice.value = {
          tone: 'error',
          text: '版本冲突：草稿仍在，服务端内容没有被覆盖。读取服务端版本后再决定是否重新提交。',
        }
      } else {
        notice.value = { tone: 'error', text: describeQualityError(error).title }
      }
      return { ok: false, error }
    } finally {
      mutating.value = false
    }
  }

  function clearSaveConflict() {
    saveConflict.value = null
  }

  /** 显式读取服务端版本；不会自动把服务端内容写进草稿，也不会自动重提。 */
  async function probeVersion(key: string): Promise<ActionResult<PlanDetail>> {
    const value = await loadPlanRow(key)
    if (!value) {
      const row = plans.value.rows.find((entry) => entry.key === key)
      return {
        ok: false,
        error: row?.error ?? new QualityApiError('failed'),
      }
    }
    if (saveConflict.value?.key === key) {
      saveConflict.value = { ...saveConflict.value, serverVersion: value.version }
    }
    return { ok: true, value }
  }

  // ---- 执行与回执 ----

  function setOperation(key: string, next: OperationState) {
    operations.value = { ...operations.value, [key]: next }
  }

  function setAttempt(key: string, next: EnqueueAttempt) {
    attempts.value = { ...attempts.value, [key]: next }
  }

  // 周期任务由服务端创建；浏览器只创建 manual: 前缀的显式执行。
  async function startExecution(
    planKey: string,
    expectedVersion: number,
    reuseKey?: string,
  ): Promise<ActionResult<Operation>> {
    if (stopped) return { ok: false, error: new QualityApiError('cancelled') }
    // 双击或重入时不要发第二个执行：提交中只允许一次，重放也要等回执。
    if (attempts.value[planKey]?.phase === 'sending') {
      return {
        ok: false,
        error: new QualityApiError('failed', undefined, '已有执行正在提交，请等待回执'),
      }
    }
    const operationKey = reuseKey ?? newOperationKey()
    setAttempt(planKey, {
      planKey,
      planVersion: expectedVersion,
      operationKey,
      phase: 'sending',
      error: null,
      replayed: reuseKey !== undefined,
    })
    mutating.value = true
    try {
      const operation = await api.enqueuePlan(planKey, {
        expected_version: expectedVersion,
        operation_key: operationKey,
      })
      if (stopped) return { ok: false, error: new QualityApiError('cancelled') }
      const current = attempts.value[planKey]
      if (current) setAttempt(planKey, { ...current, phase: 'accepted', error: null })
      const live = hasLiveJobs(operation)
      setOperation(planKey, {
        phase: 'ready',
        key: planKey,
        operation,
        error: null,
        polling: live,
        failures: 0,
        updatedAt: Date.now(),
      })
      notice.value = {
        tone: 'success',
        text: `执行已受理（${operation.items.length} 条线路）。202 只表示已受理，逐线路状态见回执。`,
      }
      if (live) startPolling(planKey, operation.id)
      return { ok: true, value: operation }
    } catch (error) {
      if (stopped) return { ok: false, error }
      const unconfirmed = isExecutionUnconfirmed(error)
      const current = attempts.value[planKey]
      if (current) {
        setAttempt(planKey, {
          ...current,
          phase: unconfirmed ? 'unknown' : 'rejected',
          error,
        })
      }
      notice.value = unconfirmed
        ? {
            tone: 'warning',
            text: '执行回执未确认：请求可能已被受理。请按原操作键重放，不要换键新建。',
          }
        : { tone: 'error', text: describeQualityError(error).title }
      return { ok: false, error }
    } finally {
      mutating.value = false
    }
  }

  function replayExecution(): Promise<ActionResult<Operation>> | null {
    const key = selectedKey.value
    const attempt = key ? attempts.value[key] : null
    if (!key || !attempt) return null
    return startExecution(key, attempt.planVersion, attempt.operationKey)
  }

  /** 只在管理员显式选择“开始新的执行”时调用；会生成新的操作键。 */
  function startNewExecution(): Promise<ActionResult<Operation>> | null {
    const key = selectedKey.value
    const plan = detail.value.plan
    if (!key || !plan) return null
    if (attempts.value[key]) {
      const next = { ...attempts.value }
      delete next[key]
      attempts.value = next
    }
    return startExecution(key, plan.version)
  }

  function dismissAttempt() {
    const key = selectedKey.value
    if (!key || !attempts.value[key]) return
    const next = { ...attempts.value }
    delete next[key]
    attempts.value = next
  }

  function clearPollTimer(key: string) {
    const timer = pollTimers[key]
    if (timer !== undefined) clearTimeout(timer)
    delete pollTimers[key]
  }

  function schedulePoll(key: string, id: string) {
    if (stopped) return
    clearPollTimer(key)
    pollTimers[key] = setTimeout(() => {
      delete pollTimers[key]
      void pollOnce(key, id)
    }, pollIntervalMs)
  }

  async function pollOnce(key: string, id: string) {
    if (stopped) return
    const state = operations.value[key]
    if (!state?.polling || state.operation?.id !== id) return
    // 刷新本身负责在仍需要时重新排程，避免手动刷新和轮询各排一个定时器。
    await refreshOperation(key)
  }

  async function refreshOperation(targetKey: string | null = selectedKey.value) {
    const key = targetKey
    if (!key || stopped) return
    const state = operations.value[key]
    const id = state?.operation?.id
    if (!state || !id) return

    clearPollTimer(key)
    const controller = new AbortController()
    operationControllers.get(key)?.abort()
    operationControllers.set(key, controller)
    const seq = (operationSeqs.get(key) ?? 0) + 1
    operationSeqs.set(key, seq)

    try {
      const operation = await api.fetchOperation(id, { signal: controller.signal })
      if (stopped || operationSeqs.get(key) !== seq) return
      const current = operations.value[key]
      if (!current || current.operation?.id !== id) return
      const live = hasLiveJobs(operation)
      setOperation(key, {
        ...current,
        phase: 'ready',
        operation,
        error: null,
        failures: 0,
        polling: live ? current.polling : false,
        updatedAt: Date.now(),
      })
      // 自动刷新只为仍在排队/执行的回执继续排程；终态或已暂停时停手。
      if (live && current.polling) schedulePoll(key, id)
      else clearPollTimer(key)
    } catch (error) {
      if (stopped || operationSeqs.get(key) !== seq || isCancelled(error)) return
      const current = operations.value[key]
      if (!current || current.operation?.id !== id) return
      if (error instanceof QualityApiError && (error.kind === 'unauthorized' || error.kind === 'forbidden')) {
        clearPollTimer(key)
        setOperation(key, { ...idleOperation(key), phase: 'error', error })
        if (selectedKey.value === key) {
          resetEvidence(key)
          evidence.value = { ...evidence.value, phase: 'error', error }
          detail.value = { phase: 'error', key, plan: null, error }
          resetArtifacts()
          closeCandidate()
        }
        return
      }
      const failures = current.failures + 1
      const giveUp = failures >= maxPollFailures
      setOperation(key, {
        ...current,
        error,
        failures,
        polling: current.polling && !giveUp,
      })
      if (giveUp) clearPollTimer(key)
      else if (current.polling) schedulePoll(key, id)
    }
  }

  function startPolling(key: string, id: string) {
    const state = operations.value[key]
    if (!state) return
    if (!state.polling) setOperation(key, { ...state, polling: true, failures: 0 })
    schedulePoll(key, id)
  }

  function pausePolling(key = selectedKey.value) {
    if (!key) return
    clearPollTimer(key)
    operationControllers.get(key)?.abort()
    operationControllers.delete(key)
    const state = operations.value[key]
    if (state?.polling) setOperation(key, { ...state, polling: false })
  }

  function resumePolling() {
    const key = selectedKey.value
    const state = key ? operations.value[key] : null
    if (!key || !state?.operation || !hasLiveJobs(state.operation)) return
    if (!state.polling) setOperation(key, { ...state, polling: true, failures: 0 })
    schedulePoll(key, state.operation.id)
  }

  async function cancel(job: QualityJob): Promise<ActionResult<QualityJob>> {
    if (stopped || cancelState.value.busyJobId) {
      return { ok: false, error: new QualityApiError('cancelled') }
    }
    cancelState.value = { busyJobId: job.id, error: null }
    try {
      const updated = await api.cancelJob(job.id, { expected_fence: job.fence })
      if (stopped) return { ok: false, error: new QualityApiError('cancelled') }
      let touched = false
      for (const [planKey, state] of Object.entries(operations.value)) {
        if (!state.operation?.items.some((item) => item.id === job.id)) continue
        const items = state.operation.items.map((item) =>
          item.id === job.id ? updated : item,
        )
        const operation = { ...state.operation, items }
        setOperation(planKey, {
          ...state,
          phase: 'ready',
          operation,
          polling: hasLiveJobs(operation) ? state.polling : false,
        })
        if (!hasLiveJobs(operation)) clearPollTimer(planKey)
        touched = true
      }
      if (!touched) {
        // 回执不在当前会话里：仍然把结果告诉管理员，并提示刷新回执。
        notice.value = {
          tone: 'warning',
          text: '取消已提交，但当前会话没有这条线路的回执；请重新读取执行回执。',
        }
      } else {
        notice.value = {
          tone: 'success',
          text: '已取消这一线路的任务。已发出的请求不会自动退费，停止刷新只停止浏览器读取。',
        }
      }
      return { ok: true, value: updated }
    } catch (error) {
      if (!stopped) {
        if (error instanceof QualityApiError && error.kind === 'conflict') {
          notice.value = {
            tone: 'error',
            text: '取消未生效：栅栏已变化，或任务已不在排队/执行中。请重新读取回执后再试；已发出的请求不保证退费。',
          }
        } else {
          notice.value = { tone: 'error', text: describeQualityError(error).title }
        }
      }
      cancelState.value = { busyJobId: null, error }
      return { ok: false, error }
    } finally {
      if (cancelState.value.busyJobId === job.id) {
        cancelState.value = { busyJobId: null, error: cancelState.value.error }
      }
    }
  }

  // ---- 证据 ----

  function resetEvidence(key: string | null) {
    evidenceController?.abort()
    evidenceController = null
    evidenceSeq += 1
    evidence.value = idleEvidence(key, limit, evidenceSeq)
  }

  async function loadEvidence(reset = false) {
    const key = selectedKey.value
    if (!key || stopped) return
    const state = evidence.value
    if (state.key !== key) return

    const controller = new AbortController()
    evidenceController?.abort()
    evidenceController = controller
    const seq = ++evidenceSeq

    const query: EvidenceQuery = {
      after: reset ? undefined : state.nextAfter ?? undefined,
      limit: state.limit,
      from: state.filters.from ?? undefined,
      until: state.filters.until ?? undefined,
      source: state.filters.source ?? undefined,
    }
    // 只在指定时才带 site_id；不指定就不出现该键。
    if (state.filters.siteId) query.site_id = state.filters.siteId

    evidence.value = reset
      ? {
          ...state,
          phase: 'loading',
          items: [],
          nextAfter: null,
          hasMore: false,
          error: null,
          loadingMore: false,
          requestSeq: seq,
          appliedSeq: 0,
          appliedFull: false,
        }
      : { ...state, loadingMore: true, error: null, requestSeq: seq }

    try {
      const page = await api.fetchEvidence(key, query, { signal: controller.signal })
      if (stopped || seq !== evidenceSeq || selectedKey.value !== key) return
      const current = evidence.value
      if (current.key !== key) return
      const merged = reset
        ? page.items
        : [
            ...current.items,
            ...page.items.filter(
              (item) => !current.items.some((existing) => existing.id === item.id),
            ),
          ]
      evidence.value = {
        ...current,
        phase: 'ready',
        items: merged,
        nextAfter: page.next_after,
        hasMore: page.items.length >= page.limit,
        error: null,
        loadingMore: false,
        appliedSeq: seq,
        appliedFull: reset,
      }
    } catch (error) {
      if (stopped || seq !== evidenceSeq || isCancelled(error)) return
      if (selectedKey.value !== key) return
      const current = evidence.value
      const revoked = error instanceof QualityApiError && (error.kind === 'unauthorized' || error.kind === 'forbidden')
      if (revoked) {
        pausePolling(key)
        setOperation(key, idleOperation(key))
        detail.value = { phase: 'error', key, plan: null, error }
        resetArtifacts()
        closeCandidate()
      }
      evidence.value = {
        ...current,
        ...(revoked ? { items: [], nextAfter: null, hasMore: false } : {}),
        phase: reset ? 'error' : current.phase,
        error,
        loadingMore: false,
      }
    }
  }

  function applyEvidenceFilters(patch: Partial<EvidenceFilters>) {
    const key = selectedKey.value
    if (!key) return
    const next: Partial<EvidenceFilters> = { ...patch }
    if ('siteId' in next) {
      // 空值等同清除；非法 ID 整体拒绝，不改筛选、不发请求。
      const raw = next.siteId
      if (raw === undefined || raw === null || raw === '') {
        next.siteId = null
      } else if (!isValidSiteId(raw)) {
        notice.value = { tone: 'error', text: '渠道筛选无效，已忽略本次筛选' }
        return
      }
    }
    // 任何筛选变化都从头读取：reset 会清空游标与已载入条目。
    evidence.value = {
      ...evidence.value,
      filters: { ...evidence.value.filters, ...next },
    }
    void loadEvidence(true)
  }

  function clearEvidenceFilters() {
    applyEvidenceFilters({ ...DEFAULT_FILTERS })
  }

  function loadMoreEvidence() {
    if (!evidence.value.hasMore || evidence.value.loadingMore) return
    return loadEvidence(false)
  }

  function refreshEvidence() {
    return loadEvidence(true)
  }

  // ---- 单线路候选 ----

  async function loadCandidate(jobId: string) {
    if (stopped) return
    const controller = new AbortController()
    candidateController?.abort()
    candidateController = controller
    const seq = ++candidateSeq
    candidate.value = { phase: 'loading', jobId, result: null, error: null }
    try {
      const result = await api.fetchCandidate(jobId, { signal: controller.signal })
      if (stopped || seq !== candidateSeq) return
      if (candidate.value.jobId !== jobId) return
      candidate.value = { phase: 'ready', jobId, result, error: null }
    } catch (error) {
      if (stopped || seq !== candidateSeq || isCancelled(error)) return
      if (candidate.value.jobId !== jobId) return
      candidate.value = { phase: 'error', jobId, result: null, error }
    }
  }

  function closeCandidate() {
    candidateController?.abort()
    candidateController = null
    candidateSeq += 1
    candidate.value = idleCandidate()
  }

  // ---- 受限作品（只读；正文只能作为不透明附件下载） ----

  function setArtifact(jobId: string, patch: Partial<ArtifactState>) {
    const current = artifacts.value[jobId] ?? idleArtifacts()
    artifacts.value = { ...artifacts.value, [jobId]: { ...current, ...patch } }
  }

  function resetArtifacts() {
    for (const controller of artifactControllers.values()) controller.abort()
    artifactControllers.clear()
    artifactSeqs.clear()
    artifactEpoch += 1
    artifacts.value = {}
  }

  async function loadArtifacts(jobId: string) {
    if (stopped) return
    const epoch = artifactEpoch
    const controller = new AbortController()
    artifactControllers.get(jobId)?.abort()
    artifactControllers.set(jobId, controller)
    const seq = (artifactSeqs.get(jobId) ?? 0) + 1
    artifactSeqs.set(jobId, seq)
    setArtifact(jobId, { phase: 'loading', error: null })
    try {
      const list = await api.fetchArtifacts(jobId, { signal: controller.signal })
      if (stopped || epoch !== artifactEpoch || artifactSeqs.get(jobId) !== seq) return
      setArtifact(jobId, { phase: 'ready', list, error: null })
    } catch (error) {
      if (stopped || epoch !== artifactEpoch || artifactSeqs.get(jobId) !== seq) return
      if (isCancelled(error)) return
      setArtifact(jobId, { phase: 'error', error })
    }
  }

  async function downloadArtifactFile(jobId: string, item: ArtifactItem) {
    if (stopped) return
    const state = artifacts.value[jobId]
    // 只下载当前列表里、服务端标明仍可读取的作品；过期/不可用/异常引用没有入口。
    const listed = state?.list?.items.find(
      (entry) =>
        entry.reference !== null &&
        entry.reference === item.reference &&
        entry.state === 'manual_review_required',
    )
    if (!state || !listed || state.downloading) return
    const epoch = artifactEpoch
    const reference = listed.reference as string
    const controller = new AbortController()
    artifactControllers.get(`${jobId}:download`)?.abort()
    artifactControllers.set(`${jobId}:download`, controller)
    setArtifact(jobId, { downloading: reference, downloadError: null })
    try {
      const file = await api.downloadArtifact(jobId, listed, { signal: controller.signal })
      if (stopped || epoch !== artifactEpoch) return
      saveFile(file)
      const latest = artifacts.value[jobId]
      setArtifact(jobId, {
        downloading: null,
        saved: latest?.saved.includes(reference) ? latest.saved : [...(latest?.saved ?? []), reference],
      })
    } catch (error) {
      if (stopped || epoch !== artifactEpoch) return
      if (isCancelled(error)) {
        setArtifact(jobId, { downloading: null })
        return
      }
      setArtifact(jobId, { downloading: null, downloadError: { reference, error } })
    }
  }

  // ---- 展示辅助 ----

  const selectedRow = computed<PlanRow | null>(
    () => plans.value.rows.find((row) => row.key === selectedKey.value) ?? null,
  )
  const currentOperation = computed<OperationState>(
    () => (selectedKey.value ? operations.value[selectedKey.value] : undefined) ?? idleOperation(),
  )
  const currentAttempt = computed<EnqueueAttempt | null>(
    () => (selectedKey.value ? attempts.value[selectedKey.value] : undefined) ?? null,
  )
  const currentCancel = computed<CancelState>(() => cancelState.value)

  function rememberLineNames(names: Record<string, string>) {
    let changed = false
    const next = { ...lineNames.value }
    for (const [key, value] of Object.entries(names)) {
      if (!value || next[key] === value) continue
      next[key] = value
      changed = true
    }
    if (changed) lineNames.value = next
  }

  function dismissNotice() {
    notice.value = null
  }

  function stop() {
    if (stopped) return
    stopped = true
    plansController?.abort()
    for (const controller of planControllers.values()) controller.abort()
    planControllers.clear()
    evidenceController?.abort()
    candidateController?.abort()
    for (const controller of artifactControllers.values()) controller.abort()
    artifactControllers.clear()
    artifactEpoch += 1
    for (const controller of operationControllers.values()) controller.abort()
    operationControllers.clear()
    for (const key of Object.keys(pollTimers)) clearPollTimer(key)
    plansSeq += 1
    rowsEpoch += 1
    evidenceSeq += 1
    candidateSeq += 1
    for (const [key, value] of operationSeqs) operationSeqs.set(key, value + 1)
    plans.value = { ...plans.value, phase: 'ready' }
  }

  if (getCurrentScope()) onScopeDispose(stop)

  if (options.autoLoad !== false) void loadPlans(true)

  return {
    plans,
    selectedKey,
    detail,
    operations,
    attempts,
    cancelState,
    evidence,
    candidate,
    artifacts,
    saveConflict,
    notice,
    mutating,
    lineNames,
    selectedRow,
    currentOperation,
    currentAttempt,
    currentCancel,
    loadPlans,
    loadMorePlans,
    selectPlan,
    loadPlanRow,
    refreshSelectedPlan,
    savePlan,
    clearSaveConflict,
    probeVersion,
    startExecution,
    replayExecution,
    startNewExecution,
    dismissAttempt,
    refreshOperation,
    pausePolling,
    resumePolling,
    cancel,
    loadEvidence,
    applyEvidenceFilters,
    clearEvidenceFilters,
    loadMoreEvidence,
    refreshEvidence,
    loadCandidate,
    closeCandidate,
    loadArtifacts,
    downloadArtifactFile,
    rememberLineNames,
    dismissNotice,
    stop,
  }
}

export type QualityController = ReturnType<typeof useQuality>
