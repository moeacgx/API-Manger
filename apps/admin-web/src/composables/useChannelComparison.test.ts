import { effectScope, nextTick, ref } from 'vue'
import { describe, expect, it, vi } from 'vitest'
import { QualityApiError } from '@/api/quality'
import type { ChannelComparison, ComparisonApi, ComparisonBase, ComparisonDrillRequest } from '@/api/quality-comparison'
import {
  baseQuery,
  buildResponse,
  cedarScenario,
  type RoundSpec,
} from '@/api/quality-comparison-fixtures'
import { useChannelComparison } from './useChannelComparison'

// 读取状态机：迟到响应被丢弃、选择只重取下钻、分页只追加明细、撤权立即清除、口径变化清空选择。

type Fetch = ComparisonApi['fetchChannelComparison']

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function serverFrom(rounds: RoundSpec[]) {
  return vi.fn<Fetch>(async (_key, base, drill) => buildResponse(rounds, base, drill))
}

function setup(fetch: ReturnType<typeof serverFrom>, options: { limit?: number } = {}) {
  const planKey = ref<string | null>('p1')
  const base = ref<ComparisonBase | null>(baseQuery())
  const scope = effectScope()
  const comparison = scope.run(() =>
    useChannelComparison(
      { planKey: () => planKey.value, base: () => base.value },
      { api: { fetchChannelComparison: fetch }, limit: options.limit },
    ),
  )!
  return { planKey, base, scope, comparison }
}

async function settle() {
  for (let index = 0; index < 6; index += 1) await Promise.resolve()
  await nextTick()
}

describe('useChannelComparison', () => {
  it('口径就绪即读取；汇总与逐轮明细分开保存', async () => {
    const fetch = serverFrom(cedarScenario())
    const { comparison, scope } = setup(fetch)
    expect(comparison.state.value.phase).toBe('loading')
    await settle()
    expect(comparison.state.value.phase).toBe('ready')
    expect(comparison.state.value.data?.channels.length).toBe(4)
    // 没有选择渠道或日期：没有下钻内容。
    expect(comparison.state.value.evidence).toEqual([])
    expect(fetch).toHaveBeenCalledTimes(1)
    expect(fetch.mock.calls[0]![2]).toMatchObject({ channelId: null, unknownChannel: false, date: null, after: null })
    scope.stop()
  })

  it('没有口径或没有方案：不发请求', async () => {
    const fetch = serverFrom(cedarScenario())
    const { comparison, base, scope } = setup(fetch)
    await settle()
    base.value = null
    await settle()
    expect(comparison.state.value.phase).toBe('idle')
    expect(comparison.state.value.data).toBeNull()
    expect(fetch).toHaveBeenCalledTimes(1)
    scope.stop()
  })

  it('选择渠道与日期只重取下钻；再选同一项取消；未知渠道与精确渠道互斥', async () => {
    const fetch = serverFrom(cedarScenario())
    const { comparison, scope } = setup(fetch)
    await settle()

    comparison.selectChannel('cedar')
    await settle()
    expect(fetch.mock.calls.at(-1)![2]).toMatchObject({ channelId: 'cedar', unknownChannel: false, date: null })

    comparison.selectDate('2026-12-03')
    await settle()
    expect(fetch.mock.calls.at(-1)![2]).toMatchObject({ channelId: 'cedar', date: '2026-12-03' })
    const groups = comparison.state.value.data!.groups.map((group) => group.group_id).sort()
    expect(groups).toEqual(['default-group', 'pro-pool'])
    // 汇总分母不随下钻改变。
    expect(comparison.state.value.data!.channels.find((c) => c.channel_id === 'cedar')!.summary.completed).toBe(22)

    comparison.selectUnknown()
    await settle()
    expect(fetch.mock.calls.at(-1)![2]).toMatchObject({ channelId: null, unknownChannel: true, date: '2026-12-03' })
    expect(comparison.selection.value.channelId).toBeNull()

    comparison.selectChannel('riverline')
    await settle()
    expect(comparison.selection.value.unknownChannel).toBe(false)

    comparison.selectChannel('riverline')
    await settle()
    expect(comparison.selection.value.channelId).toBeNull()
    comparison.selectDate('2026-12-03')
    await settle()
    expect(comparison.selection.value.date).toBeNull()
    scope.stop()
  })

  it('迟到的旧响应被丢弃，不覆盖最新的选择', async () => {
    const rounds = cedarScenario()
    const slow = deferred<ChannelComparison>()
    let calls = 0
    const fetch = vi.fn<Fetch>(async (_key, base, drill) => {
      calls += 1
      if (calls === 2) return slow.promise
      return buildResponse(rounds, base, drill)
    })
    const { comparison, scope } = setup(fetch as ReturnType<typeof serverFrom>)
    await settle()

    comparison.selectChannel('cedar') // 第 2 次：挂起
    await settle()
    comparison.selectChannel('riverline') // 第 3 次：先返回
    await settle()
    expect(comparison.state.value.data!.selection.channel_id).toBe('riverline')

    slow.resolve(buildResponse(rounds, baseQuery(), { channelId: 'cedar', unknownChannel: false, date: null, after: null, limit: 50 }))
    await settle()
    expect(comparison.state.value.data!.selection.channel_id).toBe('riverline')
    scope.stop()
  })

  it('加载更多只追加逐轮明细，沿用游标；去重；汇总以最新响应为准', async () => {
    const fetch = serverFrom(cedarScenario())
    const { comparison, scope } = setup(fetch, { limit: 5 })
    await settle()
    comparison.selectChannel('cedar')
    await settle()
    expect(comparison.state.value.evidence).toHaveLength(5)
    expect(comparison.state.value.data!.evidence.has_more).toBe(true)
    const total = comparison.state.value.data!.evidence.total

    await comparison.loadMore()
    await settle()
    expect(fetch.mock.calls.at(-1)![2]).toMatchObject({ channelId: 'cedar', after: comparison.state.value.evidence[4]!.id })
    expect(comparison.state.value.evidence).toHaveLength(10)
    expect(new Set(comparison.state.value.evidence.map((item) => item.id)).size).toBe(10)
    // 分页不改变汇总分母。
    expect(comparison.state.value.data!.channels.find((c) => c.channel_id === 'cedar')!.summary.completed).toBe(22)
    expect(comparison.state.value.data!.evidence.total).toBe(total)
    expect(comparison.state.value.drift).toBeNull()
    scope.stop()
  })

  it('翻页时纳入轮次变化：明确提示，而不是悄悄改数字', async () => {
    const rounds = cedarScenario()
    let extra: RoundSpec[] = []
    const fetch = vi.fn<Fetch>(async (_key, base, drill) => buildResponse([...rounds, ...extra], base, drill))
    const { comparison, scope } = setup(fetch as ReturnType<typeof serverFrom>, { limit: 5 })
    await settle()
    comparison.selectChannel('cedar')
    await settle()
    extra = [{ id: 999, channel: 'cedar', channelName: 'Cedar API', group: 'default-group', day: '2026-12-06', outcome: 'passed', latencies: [300] }]
    await comparison.loadMore()
    await settle()
    expect(comparison.state.value.drift).toMatch(/纳入轮次由 \d+ 变为 \d+/)
    scope.stop()
  })

  it('403 = 撤权：立即清除此前读到的汇总与明细，并标记 revoked', async () => {
    let revoke = false
    const fetch = vi.fn<Fetch>(async (_key, base, drill) => {
      if (revoke) throw new QualityApiError('forbidden', 403)
      return buildResponse(cedarScenario(), base, drill)
    })
    const { comparison, scope } = setup(fetch as ReturnType<typeof serverFrom>)
    await settle()
    comparison.selectChannel('cedar')
    await settle()
    expect(comparison.state.value.evidence.length).toBeGreaterThan(0)

    revoke = true
    comparison.selectDate('2026-12-03')
    await settle()
    expect(comparison.state.value.revoked).toBe(true)
    expect(comparison.state.value.data).toBeNull()
    expect(comparison.state.value.evidence).toEqual([])
    expect(comparison.state.value.phase).toBe('error')
    scope.stop()
  })

  it('其他读取失败时保留已读到的汇总；加载更多失败保留已加载的明细', async () => {
    let fail = false
    const fetch = vi.fn<Fetch>(async (_key, base, drill) => {
      if (fail) throw new QualityApiError('unavailable', 503)
      return buildResponse(cedarScenario(), base, drill)
    })
    const { comparison, scope } = setup(fetch as ReturnType<typeof serverFrom>, { limit: 5 })
    await settle()
    comparison.selectChannel('cedar')
    await settle()

    fail = true
    await comparison.loadMore()
    await settle()
    expect(comparison.state.value.phase).toBe('ready')
    expect(comparison.state.value.evidence).toHaveLength(5)
    expect(comparison.state.value.error).toBeInstanceOf(QualityApiError)
    expect(comparison.state.value.loadingMore).toBe(false)

    comparison.selectDate('2026-12-03')
    await settle()
    expect(comparison.state.value.phase).toBe('error')
    expect(comparison.state.value.data).not.toBeNull()
    expect(comparison.state.value.evidence).toEqual([])
    scope.stop()
  })

  it('口径变化：丢弃旧数据与选择，按新口径重新读取', async () => {
    const fetch = serverFrom(cedarScenario())
    const { comparison, base, scope } = setup(fetch)
    await settle()
    comparison.selectChannel('cedar')
    await settle()

    base.value = baseQuery({ mappingVersion: 'map-2' })
    await settle()
    expect(comparison.selection.value).toEqual({ channelId: null, unknownChannel: false, date: null })
    const last = fetch.mock.calls.at(-1) as unknown as [string, ComparisonBase, ComparisonDrillRequest]
    expect(last[1].mappingVersion).toBe('map-2')
    expect(last[2]).toMatchObject({ channelId: null, date: null, after: null })
    scope.stop()
  })

  it('停止后迟到的响应不再写入', async () => {
    const slow = deferred<ChannelComparison>()
    const fetch = vi.fn<Fetch>(() => slow.promise)
    const { comparison, scope } = setup(fetch as ReturnType<typeof serverFrom>)
    scope.stop()
    slow.resolve(buildResponse(cedarScenario(), baseQuery(), { channelId: null, unknownChannel: false, date: null, after: null, limit: 50 }))
    await settle()
    expect(comparison.state.value.data).toBeNull()
  })
})
