// 运营首页「待办」详情的只读加载器。
//
// 待复核条目（GET /operations/home 的 pending_approvals）只带 job_id / line_id / rule_id /
// rule_version 等身份，不带站点与分组名称。这里用同源、已授权的 GET /intake/jobs/{id}
// 取单条任务详情，并与待办条目逐项核对：job_id、line_id、rule_id 与版本必须一致，且任务
// 仍处于「模拟通过、待人工确认」状态，才把名称与状态交给界面。
//
// 约束：
// - 只对首屏有界条目读详情（默认最多 5 条），不做全量扫描。
// - 任一字段不符即视为无法核对（mismatch），不显示名称，也不改写成通过。
// - 会话变化、重新选择/刷新、卸载都会作废在途请求与旧结果；晚到的响应不会写入界面。
// - 不预取详情以外的东西，不写库、不审批。

import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { intakeApi, type IntakeApi, type IntakeJob } from '@/api/intake'
import type { PendingJob } from '@/api/operations'
import { onSessionUnauthorized, sessionEpoch } from '@/api/session-guard'

export type TodoDetailPhase = 'idle' | 'loading' | 'ready' | 'mismatch' | 'error'

export interface TodoDetailState {
  phase: TodoDetailPhase
  /** 仅 ready 时非空；mismatch/error 不携带任何任务内容。 */
  job: IntakeJob | null
  error: unknown
}

export interface UseOperationsTodosOptions {
  /** 仅测试注入；生产使用同源入库客户端。 */
  api?: Pick<IntakeApi, 'fetchJob'>
  /** 首屏有界条目上限，默认 5。 */
  maxItems?: number
}

/**
 * 待办条目与任务详情是否同一条、且仍可核对。
 * 只用于展示名称与「模拟通过，待人工确认」，不替代服务端审批。
 */
export function verifyTodoDetail(item: PendingJob, job: IntakeJob): boolean {
  return (
    job.id === item.job_id &&
    job.candidate?.line_id === item.line_id &&
    job.rule_id === item.rule_id &&
    (job.rule_version ?? null) === item.rule_version &&
    job.status === 'passed_pending_confirmation'
  )
}

function isCancelled(error: unknown): boolean {
  if (error instanceof DOMException && error.name === 'AbortError') return true
  return typeof error === 'object' && error !== null && (error as { kind?: unknown }).kind === 'cancelled'
}

export function useOperationsTodos(options: UseOperationsTodosOptions = {}) {
  const api = options.api ?? intakeApi
  const maxItems = options.maxItems ?? 5

  const details = shallowRef<Record<string, TodoDetailState>>({})

  let stopped = false
  let seq = 0
  const controllers = new Set<AbortController>()

  function abortAll() {
    for (const controller of controllers) controller.abort()
    controllers.clear()
  }

  /** 作废在途请求与旧结果：会话变化、重新选择、卸载都调用它。 */
  function clear() {
    seq += 1
    abortAll()
    details.value = {}
  }

  function setDetail(id: string, state: TodoDetailState) {
    details.value = { ...details.value, [id]: state }
  }

  /** 读取首屏有界条目的详情；每次调用都会先作废旧结果。 */
  function load(items: readonly PendingJob[]) {
    if (stopped) return
    clear()
    const bounded = items.slice(0, maxItems)
    if (bounded.length === 0) return
    const startedIn = sessionEpoch()
    const mySeq = seq
    const seeded: Record<string, TodoDetailState> = {}
    for (const item of bounded) seeded[item.job_id] = { phase: 'loading', job: null, error: null }
    details.value = seeded

    for (const item of bounded) {
      const controller = new AbortController()
      controllers.add(controller)
      void api
        .fetchJob(item.job_id, { signal: controller.signal })
        .then((job) => {
          if (stopped || mySeq !== seq || startedIn !== sessionEpoch()) return
          if (verifyTodoDetail(item, job)) {
            setDetail(item.job_id, { phase: 'ready', job, error: null })
          } else {
            setDetail(item.job_id, { phase: 'mismatch', job: null, error: null })
          }
        })
        .catch((error: unknown) => {
          if (stopped || mySeq !== seq) return
          if (isCancelled(error)) {
            setDetail(item.job_id, { phase: 'idle', job: null, error: null })
            return
          }
          setDetail(item.job_id, { phase: 'error', job: null, error })
        })
        .finally(() => {
          controllers.delete(controller)
        })
    }
  }

  function stop() {
    if (stopped) return
    stopped = true
    clear()
    stopListening()
  }

  const stopListening = onSessionUnauthorized(() => {
    if (!stopped) clear()
  })

  if (getCurrentScope()) onScopeDispose(stop)

  return { details, load, clear, stop }
}

export type OperationsTodosController = ReturnType<typeof useOperationsTodos>
