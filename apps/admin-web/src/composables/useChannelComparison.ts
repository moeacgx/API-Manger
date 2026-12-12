import { computed, getCurrentScope, onScopeDispose, shallowRef, watch } from 'vue'
import { QualityApiError } from '@/api/quality'
import {
  COMPARISON_DEFAULT_LIMIT,
  comparisonApi,
  type ChannelComparison,
  type ComparisonApi,
  type ComparisonBase,
  type ComparisonEvidenceItem,
} from '@/api/quality-comparison'

// 渠道质量对比的读取状态机。
//
// - 每次读取都带序号并可中止：切换口径、选择或卸载后，迟到的响应被丢弃。
// - 切换口径（模型/测项/来源/版本/窗口/时区/方案）会清空此前的汇总与选择，不会把旧口径的数字留在新口径下。
// - 选择渠道或日期只重取下钻；汇总、排行、趋势仍来自服务端同一口径的当次计算。
// - “加载更多”只追加逐轮明细；服务端每页都重新鉴权和计算，所以每页的汇总与覆盖说明都以最新响应为准，
//   纳入轮次发生变化时明确提示，而不是悄悄改数字。
// - 403 = 读取授权已撤销或不足，401 = 会话失效：立即丢弃此前读取的所有汇总与明细，只显示撤权提示；
//   面板据此向父层发出 revoke，让逐轮证据抽屉等派生视图一并关闭。
// - 不提供任何模拟回退：失败就按错误返回。

export type ComparisonPhase = 'idle' | 'loading' | 'ready' | 'error'

export interface ComparisonViewState {
  phase: ComparisonPhase
  data: ChannelComparison | null
  /** 已累计加载的逐轮明细；不改变任何汇总分母。 */
  evidence: ComparisonEvidenceItem[]
  error: unknown
  /** 读取授权已撤销或不足：此前读到的数据已丢弃。 */
  revoked: boolean
  loadingMore: boolean
  /** 翻页时服务端重新计算后纳入轮次变了：给出说明。 */
  drift: string | null
}

export interface UseChannelComparisonInput {
  planKey: () => string | null
  base: () => ComparisonBase | null
}

export interface UseChannelComparisonOptions {
  api?: ComparisonApi
  limit?: number
}

function idle(): ComparisonViewState {
  return { phase: 'idle', data: null, evidence: [], error: null, revoked: false, loadingMore: false, drift: null }
}

function isCancelled(error: unknown): boolean {
  return error instanceof QualityApiError && error.kind === 'cancelled'
}

export function useChannelComparison(
  input: UseChannelComparisonInput,
  options: UseChannelComparisonOptions = {},
) {
  const api = options.api ?? comparisonApi
  const limit = options.limit ?? COMPARISON_DEFAULT_LIMIT

  const state = shallowRef<ComparisonViewState>(idle())
  const channelId = shallowRef<string | null>(null)
  const unknownChannel = shallowRef(false)
  const date = shallowRef<string | null>(null)

  let controller: AbortController | null = null
  let seq = 0
  let stopped = false

  const selection = computed(() => ({
    channelId: channelId.value,
    unknownChannel: unknownChannel.value,
    date: date.value,
  }))

  function abort() {
    controller?.abort()
    controller = null
    seq += 1
  }

  async function load(reset: boolean) {
    const key = input.planKey()
    const base = input.base()
    if (!key || !base || stopped) return
    const current = state.value
    const after = reset ? null : (current.data?.evidence.next_after ?? null)
    if (!reset && after === null) return

    controller?.abort()
    const request = new AbortController()
    controller = request
    const mine = ++seq
    const drill = {
      channelId: channelId.value,
      unknownChannel: unknownChannel.value,
      date: date.value,
      after,
      limit,
    }

    state.value = reset
      ? { ...current, phase: 'loading', evidence: [], error: null, loadingMore: false, drift: null }
      : { ...current, loadingMore: true, error: null }

    try {
      const data = await api.fetchChannelComparison(key, base, drill, { signal: request.signal })
      if (stopped || mine !== seq) return
      const previous = state.value
      const known = new Set(previous.evidence.map((item) => item.id))
      const appended = reset ? data.evidence.items : [...previous.evidence, ...data.evidence.items.filter((item) => !known.has(item.id))]
      const before = previous.data?.coverage.included_rounds
      const drift =
        !reset && before !== undefined && before !== data.coverage.included_rounds
          ? `翻页时服务端重新计算：纳入轮次由 ${before} 变为 ${data.coverage.included_rounds}，上方汇总已按最新结果更新。`
          : null
      state.value = {
        phase: 'ready',
        data,
        evidence: appended,
        error: null,
        revoked: false,
        loadingMore: false,
        drift: drift ?? (reset ? null : previous.drift),
      }
    } catch (error) {
      if (stopped || mine !== seq || isCancelled(error)) return
      if (error instanceof QualityApiError && (error.kind === 'forbidden' || error.kind === 'unauthorized')) {
        // 撤权（403）或会话失效（401）：不保留任何此前读取的汇总或明细。
        state.value = { ...idle(), phase: 'error', error, revoked: true }
        return
      }
      const failed = state.value
      state.value = {
        ...failed,
        phase: reset ? 'error' : failed.phase,
        error,
        loadingMore: false,
      }
    }
  }

  function clearSelectionRefs() {
    channelId.value = null
    unknownChannel.value = false
    date.value = null
  }

  /** 选择精确渠道；再选同一渠道取消。 */
  function selectChannel(id: string | null) {
    const same = id !== null && channelId.value === id && !unknownChannel.value
    channelId.value = same ? null : id
    unknownChannel.value = false
    void load(true)
  }

  /** 选择“未知归属”；它没有精确 ID，不提供任何渠道操作。 */
  function selectUnknown() {
    const same = unknownChannel.value
    unknownChannel.value = !same
    channelId.value = null
    void load(true)
  }

  function selectDate(value: string | null) {
    date.value = value !== null && date.value === value ? null : value
    void load(true)
  }

  function clearSelection() {
    if (channelId.value === null && !unknownChannel.value && date.value === null) return
    clearSelectionRefs()
    void load(true)
  }

  function loadMore() {
    const current = state.value
    if (current.loadingMore || !current.data?.evidence.has_more) return
    return load(false)
  }

  function refresh() {
    return load(true)
  }

  // 口径变化：丢弃旧数据与选择，再按新口径读取。
  const scopeKey = computed(() => {
    const key = input.planKey()
    const base = input.base()
    return key && base ? JSON.stringify([key, base]) : null
  })
  watch(
    scopeKey,
    (next) => {
      abort()
      clearSelectionRefs()
      state.value = idle()
      if (next !== null) void load(true)
    },
    { immediate: true },
  )

  function stop() {
    stopped = true
    abort()
  }
  if (getCurrentScope()) onScopeDispose(stop)

  return {
    state,
    selection,
    selectChannel,
    selectUnknown,
    selectDate,
    clearSelection,
    loadMore,
    refresh,
    stop,
  }
}

export type ChannelComparisonController = ReturnType<typeof useChannelComparison>
