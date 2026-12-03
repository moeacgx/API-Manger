import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { CatalogApiError } from '@/api/catalog'
import { analyzeGroup, type AnalyzeResult } from '@/api/taxonomy'

// 显式分类分析的尝试状态。
// - sending   请求在途；重复触发不再发第二个请求。
// - unknown   结果暂不明（网络、超时、5xx、响应不可解析）：同键重试用来核对，不换键。
// - rejected  服务端明确拒绝（401/403/404/422）：同版本不自动重发。
// - conflict  409：保留上一轮草案，人工重读版本之前不再发请求。
// - accepted  收到有效结果。
// 结果只是离线夹具的建议：不确认分类、不入队、不试测，也不是实测。

export type AttemptPhase = 'sending' | 'unknown' | 'rejected' | 'conflict' | 'accepted'

export interface AnalysisAttempt {
  groupId: string
  groupVersion: number
  policyVersion: number
  requestKey: string
  phase: AttemptPhase
  error: unknown
  /** 本次尝试的结果；409 或失败时保留上一轮（草案），不清空。 */
  result: AnalyzeResult | null
  /** 本次请求是否为“结果未知后的同键核对”。 */
  replaying: boolean
}

export interface AnalysisApi {
  analyzeGroup: typeof analyzeGroup
}

export type RunResult = { ok: true; value: AnalyzeResult } | { ok: false; error: unknown }

export interface UseGroupAnalysisOptions {
  api?: AnalysisApi
  /** 测试注入；生产使用随机 UUID。 */
  newKey?: () => string
}

/** 到期、缺失或无法解析的时间一律按已过期处理，过期的结果不再支撑新的资格。 */
export function isAnalysisExpired(expiresAt: string | null | undefined, now: number): boolean {
  if (!expiresAt) return true
  const time = Date.parse(expiresAt)
  return Number.isNaN(time) || time <= now
}

function defaultKey(): string {
  return `analysis-${globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random().toString(16).slice(2)}`}`
}

function isDefinitiveRejection(error: unknown): boolean {
  if (!(error instanceof CatalogApiError)) return false
  return (
    error.kind === 'unauthorized' ||
    error.kind === 'forbidden' ||
    error.kind === 'not_found' ||
    error.kind === 'invalid'
  )
}

export function useGroupAnalysis(options: UseGroupAnalysisOptions = {}) {
  const api = options.api ?? { analyzeGroup }
  const newKey = options.newKey ?? defaultKey

  const attempt = shallowRef<AnalysisAttempt | null>(null)
  let stopped = false

  function blocked(error: unknown): RunResult {
    return { ok: false, error }
  }

  async function send(base: AnalysisAttempt, replaying: boolean): Promise<RunResult> {
    const sending: AnalysisAttempt = { ...base, phase: 'sending', error: null, replaying }
    attempt.value = sending
    try {
      const value = await api.analyzeGroup(
        sending.groupId,
        { expected_group_version: sending.groupVersion, expected_policy_version: sending.policyVersion },
        sending.requestKey,
      )
      if (stopped || attempt.value?.requestKey !== sending.requestKey) {
        return blocked(new CatalogApiError('cancelled'))
      }
      attempt.value = { ...sending, phase: 'accepted', result: value, replaying: false }
      return { ok: true, value }
    } catch (error) {
      if (stopped || attempt.value?.requestKey !== sending.requestKey) return blocked(error)
      const phase: AttemptPhase =
        error instanceof CatalogApiError && error.kind === 'conflict'
          ? 'conflict'
          : isDefinitiveRejection(error)
            ? 'rejected'
            : 'unknown'
      attempt.value = { ...sending, phase, error, replaying: false }
      return blocked(error)
    }
  }

  /**
   * 提交分析。同一分组与版本沿用已有操作键：
   * 结果未知时同键核对；已成功、已拒绝、版本冲突时不重发。
   * 分组或版本变化才是新的尝试，使用新键。
   */
  function run(groupId: string, groupVersion: number, policyVersion: number): Promise<RunResult> {
    if (stopped) return Promise.resolve(blocked(new CatalogApiError('cancelled')))
    const current = attempt.value
    const same =
      current !== null &&
      current.groupId === groupId &&
      current.groupVersion === groupVersion &&
      current.policyVersion === policyVersion
    if (same && current) {
      if (current.phase === 'unknown') return send(current, true)
      if (current.phase === 'accepted' && current.result) {
        return Promise.resolve({ ok: true, value: current.result })
      }
      return Promise.resolve(blocked(current.error ?? new CatalogApiError('cancelled')))
    }
    const carried = current !== null && current.groupId === groupId ? current.result : null
    return send(
      {
        groupId,
        groupVersion,
        policyVersion,
        requestKey: newKey(),
        phase: 'sending',
        error: null,
        result: carried,
        replaying: false,
      },
      false,
    )
  }

  /** 管理员明确要求重新分析：换新操作键，保留上一轮结果作为草案。 */
  function startNew(groupId: string, groupVersion: number, policyVersion: number): Promise<RunResult> {
    if (stopped) return Promise.resolve(blocked(new CatalogApiError('cancelled')))
    if (attempt.value?.phase === 'sending') {
      return Promise.resolve(blocked(new CatalogApiError('cancelled')))
    }
    const carried = attempt.value !== null && attempt.value.groupId === groupId ? attempt.value.result : null
    return send(
      {
        groupId,
        groupVersion,
        policyVersion,
        requestKey: newKey(),
        phase: 'sending',
        error: null,
        result: carried,
        replaying: false,
      },
      false,
    )
  }

  function reset() {
    if (attempt.value?.phase === 'sending') return
    attempt.value = null
  }

  function stop() {
    stopped = true
  }

  if (getCurrentScope()) onScopeDispose(stop)

  return { attempt, run, startNew, reset, stop }
}
