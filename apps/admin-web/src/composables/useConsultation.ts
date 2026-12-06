// 运营助手咨询状态机（只读，无写入、轮询或自动重试）。
//
// - 目标列表按服务端游标续查；选择只接受当前列表里出现过的 (selector, 业务版本)。
// - 每次读取与提问都带序号与会话代际：目标切换、停用、卸载、会话结束都会取消在途请求并作废旧响应。
// - 界面里的回合只在当前登录/目标的内存中，最多 MAX_TURNS 条；路由离开、目标切换、退出或 401/403/409 后清除。
// - 401 清空全部；403 清除目标、列表与证据但不结束会话；409 清旧结果并要求显式重选；
//   503/提供者关闭或失败保留目标并可重新提问，但绝不自动发问。
// - 失败的提问只显示失败，不把旧答案当作新结果。

import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { consultationApi, isValidQuestion, TARGET_PAGE_LIMIT, type ConsultationApi } from '@/api/consultation'
import { ConsultationApiError, type Consultation, type TargetChoice } from '@/api/consultation-contract'
import { onSessionUnauthorized, sessionEpoch } from '@/api/session-guard'

export const MAX_TURNS = 5

export type TargetsPhase = 'idle' | 'loading' | 'ready' | 'error'
export interface TargetsState {
  phase: TargetsPhase
  items: TargetChoice[]
  next: string | null
  loadingMore: boolean
  error: unknown
}

export type AskPhase = 'idle' | 'asking' | 'failed'
export interface Turn {
  id: number
  question: string
  result: Consultation
}
export interface ChatState {
  target: TargetChoice | null
  turns: Turn[]
  phase: AskPhase
  /** 正在提问或刚失败的问题；失败时只显示失败，不是答案。 */
  pending: string | null
  error: unknown
  /** reselect：409 后旧结果已清除，需重新选择；denied：403 后范围与证据已清除。 */
  notice: 'reselect' | 'denied' | null
}

export interface UseConsultationOptions {
  /** 仅测试注入；生产使用同源客户端。 */
  api?: ConsultationApi
  autoLoad?: boolean
  limit?: number
}

const idleTargets = (): TargetsState => ({ phase: 'idle', items: [], next: null, loadingMore: false, error: null })
const idleChat = (): ChatState => ({ target: null, turns: [], phase: 'idle', pending: null, error: null, notice: null })

/** 聊天允许分行输入，服务端提问仍用已有的单行合同。 */
export function consultationQuestionForRequest(question: string): string {
  return question.replace(/\r\n|\r|\n/g, ' ')
}

function kindOf(error: unknown): string | null {
  return error instanceof ConsultationApiError ? error.kind : null
}

export function useConsultation(options: UseConsultationOptions = {}) {
  const api = options.api ?? consultationApi
  const limit = Math.min(TARGET_PAGE_LIMIT, Math.max(1, options.limit ?? TARGET_PAGE_LIMIT))
  const targets = shallowRef<TargetsState>(idleTargets())
  const chat = shallowRef<ChatState>(idleChat())

  let stopped = false
  let targetsCtl: AbortController | null = null
  let targetsSeq = 0
  let askCtl: AbortController | null = null
  let askSeq = 0
  let turnId = 0

  function fenceTargets() {
    targetsSeq += 1
    targetsCtl?.abort()
    targetsCtl = null
  }

  function fenceAsk() {
    askSeq += 1
    askCtl?.abort()
    askCtl = null
  }

  /** 401：清空全部，旧会话的列表、答复与证据都不落到新会话。 */
  function clearAll(error: unknown) {
    fenceTargets()
    fenceAsk()
    targets.value = { ...idleTargets(), phase: 'error', error }
    chat.value = idleChat()
  }

  /** 403：失败即关闭，清除列表、游标、目标与证据，但不结束登录会话。 */
  function failClosed(error: unknown) {
    fenceTargets()
    fenceAsk()
    targets.value = { ...idleTargets(), phase: 'error', error }
    chat.value = { ...idleChat(), notice: 'denied', error }
  }

  async function loadTargets(reset = true) {
    if (stopped) return
    if (!reset && (targets.value.next === null || targets.value.phase === 'loading')) return
    fenceTargets()
    const ctl = new AbortController()
    targetsCtl = ctl
    const seq = targetsSeq
    const startedIn = sessionEpoch()
    const before = targets.value
    const after = reset ? null : before.next
    if (reset) {
      // 重新读取列表会替换所有选择：旧目标、回合与在途提问一并作废，只保留“为什么需要重选”的提示。
      fenceAsk()
      chat.value = { ...idleChat(), notice: chat.value.notice, error: chat.value.error }
      targets.value = { ...idleTargets(), phase: 'loading' }
    } else {
      targets.value = { ...before, phase: 'loading', loadingMore: true, error: null }
    }
    try {
      const page = await api.fetchTargets(after === null ? { limit } : { limit, after }, { signal: ctl.signal })
      if (stopped || seq !== targetsSeq || startedIn !== sessionEpoch()) return
      const items = reset ? [] : before.items.slice()
      for (const target of page.targets) {
        if (!items.some((item) => item.selector === target.selector)) items.push(target)
      }
      targets.value = { phase: 'ready', items, next: page.next, loadingMore: false, error: null }
    } catch (error) {
      if (stopped || seq !== targetsSeq) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        targets.value = { ...targets.value, phase: targets.value.items.length > 0 ? 'ready' : 'idle', loadingMore: false }
        return
      }
      if (kind === 'unauthorized') return clearAll(error)
      if (kind === 'forbidden') return failClosed(error)
      targets.value = { ...targets.value, phase: 'error', loadingMore: false, error }
    }
  }

  function loadMore() {
    return loadTargets(false)
  }

  function refresh() {
    return loadTargets(true)
  }

  /** 只接受当前列表里出现过的目标与版本；切换目标清除原回合与在途提问。 */
  function select(choice: TargetChoice) {
    if (stopped) return
    const found = targets.value.items.find(
      (item) => item.selector === choice.selector && item.businessVersion === choice.businessVersion,
    )
    if (!found) return
    const current = chat.value.target
    if (current !== null && current.selector === found.selector && current.businessVersion === found.businessVersion) return
    fenceAsk()
    chat.value = { ...idleChat(), target: found }
  }

  function clearSelection() {
    fenceAsk()
    chat.value = idleChat()
  }

  async function ask(question: string) {
    const target = chat.value.target
    if (stopped || target === null || chat.value.phase === 'asking') return
    const requestQuestion = consultationQuestionForRequest(question)
    if (!isValidQuestion(requestQuestion)) {
      chat.value = { ...chat.value, phase: 'failed', pending: null, error: new ConsultationApiError('invalid'), notice: null }
      return
    }
    fenceAsk()
    const ctl = new AbortController()
    askCtl = ctl
    const seq = askSeq
    const startedIn = sessionEpoch()
    chat.value = { ...chat.value, phase: 'asking', pending: question, error: null, notice: null }
    try {
      const result = await api.consult(
        { selector: target.selector, question: requestQuestion, business_version: target.businessVersion },
        { signal: ctl.signal },
      )
      if (stopped || seq !== askSeq || startedIn !== sessionEpoch() || chat.value.target !== target) return
      if (result.selector !== target.selector || result.businessVersion !== target.businessVersion) {
        throw new ConsultationApiError('invalid_response')
      }
      const turns = [...chat.value.turns, { id: ++turnId, question, result }].slice(-MAX_TURNS)
      chat.value = { ...chat.value, turns, phase: 'idle', pending: null, error: null }
      return true
    } catch (error) {
      if (stopped || seq !== askSeq || chat.value.target !== target) return
      const kind = kindOf(error)
      if (kind === 'cancelled') {
        chat.value = { ...chat.value, phase: 'idle', pending: null }
        return
      }
      if (kind === 'unauthorized') return clearAll(error)
      if (kind === 'forbidden') return failClosed(error)
      if (kind === 'context_changed' || kind === 'expired' || kind === 'evidence_insufficient') {
        // 旧结果作废并要求显式重选；只重读目标列表（只读），不自动再次提问。
        fenceAsk()
        chat.value = { ...idleChat(), notice: 'reselect', error }
        void loadTargets(true)
        return
      }
      chat.value = { ...chat.value, phase: 'failed', pending: question, error }
    }
  }

  /** 路由离开、退出或上下文变化：取消在途读取并清除列表、目标与回合。 */
  function reset() {
    fenceTargets()
    fenceAsk()
    targets.value = idleTargets()
    chat.value = idleChat()
  }

  const stopListening = onSessionUnauthorized(() => {
    if (!stopped) clearAll(new ConsultationApiError('unauthorized'))
  })

  function stop() {
    if (stopped) return
    stopped = true
    fenceTargets()
    fenceAsk()
    stopListening()
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoLoad !== false) void loadTargets(true)

  return { targets, chat, loadTargets, loadMore, refresh, select, clearSelection, ask, reset, deactivate: reset, stop }
}

export type ConsultationController = ReturnType<typeof useConsultation>
