import { shallowRef } from 'vue'
import type { AuthorizationState, CollectionState, ModelLine } from '@/api/catalog'
import { IntakeApiError, intakeApi, type IntakeApi, type TestPlan } from '@/api/intake'

// 本组线路的多选试测：走现有正式手动入队契约 POST /intake/jobs/manual。
// 该接口一次最多收 100 条线路，每条在独立事务里处理，响应分成已受理（created 区分新建或沿用）
// 与被排除（带原因码）。这里逐线显示结果，不把整批说成同一个结论：
// - accepted  服务端已受理（新建或沿用同一方案的旧任务）；通过后也只进入待管理员确认，不是同步；
// - rejected  服务端明确拒绝（整次请求被拒，或该线路被排除）；
// - unknown   结果不明（网络、超时、5xx、响应里没有这条线路）。
// 已受理与结果未知的线路在本次会话里锁定，不重复提交；资格始终由后端决定，
// 这里只先挡住明显不能选的线路（未收录、未授权、未上架、报价不可比）。

export interface GateSite {
  collection_state: CollectionState
  authorization_state: AuthorizationState
}

export type GateLine = Pick<ModelLine, 'id' | 'listed' | 'quote'>

export type LineOutcome =
  | { phase: 'accepted'; created: boolean; jobId: string }
  | { phase: 'rejected'; reasons: string[]; conflicts: string[] }
  | { phase: 'unknown' }

export const MANUAL_BATCH_LIMIT = 100

function decimal(value: string | null | undefined): number | null {
  if (typeof value !== 'string') return null
  const text = value.trim()
  if (!/^[0-9]+([.][0-9]+)?$/.test(text)) return null
  const number = Number(text)
  return Number.isFinite(number) && number > 0 ? number : null
}

/** 不能选入的原因；可选时为 null。资格的最终判断仍由后端做出。 */
export function blockReason(line: GateLine, site: GateSite): string | null {
  if (site.collection_state !== 'collected') return '站点未收录，不能加入试测'
  if (site.authorization_state !== 'authorized') return '站点未授权接入，不能加入试测'
  if (!line.listed) return '线路未上架，不能加入试测'
  if (line.quote.state !== 'comparable' || decimal(line.quote.effective_multiplier) === null) {
    return '报价待核对或无可比倍率，不能加入试测'
  }
  return null
}

export interface UseGroupIntakeOptions {
  api?: Pick<IntakeApi, 'createManualJobs'>
}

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

export function useGroupIntake(options: UseGroupIntakeOptions = {}) {
  const api = options.api ?? intakeApi

  const selected = shallowRef<ReadonlySet<string>>(new Set())
  const outcomes = shallowRef<Readonly<Record<string, LineOutcome>>>({})
  const sending = shallowRef(false)
  const requestError = shallowRef<unknown>(null)

  function locked(lineId: string): boolean {
    const outcome = outcomes.value[lineId]
    return outcome?.phase === 'accepted' || outcome?.phase === 'unknown'
  }

  function canSelect(line: GateLine, site: GateSite): boolean {
    return !sending.value && !locked(line.id) && blockReason(line, site) === null
  }

  function toggle(line: GateLine, site: GateSite): boolean {
    if (!canSelect(line, site)) return false
    const next = new Set(selected.value)
    if (next.has(line.id)) next.delete(line.id)
    else if (next.size < MANUAL_BATCH_LIMIT) next.add(line.id)
    selected.value = next
    return true
  }

  function selectAll(lines: readonly GateLine[], site: GateSite) {
    const next = new Set<string>()
    for (const line of lines) {
      if (next.size >= MANUAL_BATCH_LIMIT) break
      if (canSelect(line, site)) next.add(line.id)
    }
    selected.value = next
  }

  function clearSelection() {
    selected.value = new Set()
  }

  function mark(ids: readonly string[], outcome: LineOutcome) {
    const next: Record<string, LineOutcome> = { ...outcomes.value }
    for (const id of ids) next[id] = outcome
    outcomes.value = next
  }

  async function submit(lines: readonly ModelLine[], site: GateSite, plan: TestPlan): Promise<void> {
    if (sending.value) return
    const chosen = lines.filter((line) => selected.value.has(line.id) && canSelect(line, site))
    if (chosen.length === 0) return
    // 单次请求只有一个倍率上限：取所选线路中最高的折算倍率，逐线资格仍由后端按各自报价核对。
    let cap: string | null = null
    let capValue = 0
    for (const line of chosen) {
      const value = decimal(line.quote.effective_multiplier)
      if (value !== null && value >= capValue) {
        capValue = value
        cap = line.quote.effective_multiplier!.trim()
      }
    }
    if (cap === null) return
    const ids = chosen.map((line) => line.id)
    sending.value = true
    requestError.value = null
    try {
      const result = await api.createManualJobs({ line_ids: ids, max_multiplier: cap, plan })
      const next: Record<string, LineOutcome> = { ...outcomes.value }
      for (const entry of result.items) {
        next[entry.job.candidate.line_id] = {
          phase: 'accepted',
          created: entry.created,
          jobId: entry.job.id,
        }
      }
      for (const entry of result.excluded) {
        next[entry.line_id] = {
          phase: 'rejected',
          reasons: [...entry.reasons],
          conflicts: [...entry.conflicts],
        }
      }
      for (const id of ids) {
        if (next[id] === undefined || next[id] === outcomes.value[id]) next[id] = { phase: 'unknown' }
      }
      outcomes.value = next
    } catch (error) {
      requestError.value = error
      if (isDefinitiveRejection(error)) mark(ids, { phase: 'rejected', reasons: [], conflicts: [] })
      else mark(ids, { phase: 'unknown' })
    } finally {
      const next = new Set(selected.value)
      for (const id of ids) next.delete(id)
      selected.value = next
      sending.value = false
    }
  }

  /** 换站点或会话时清空：锁定与结果只对本次选择有效。 */
  function reset() {
    if (sending.value) return
    selected.value = new Set()
    outcomes.value = {}
    requestError.value = null
  }

  return { selected, outcomes, sending, requestError, canSelect, toggle, selectAll, clearSelection, submit, reset }
}
