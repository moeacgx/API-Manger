// 渠道对比测试替身：按 channel-comparison-v1 的规则从“逐轮规格”生成响应。
// 只用于测试；生产界面不引用，也不会用它填充任何正式页面。
// 规则与后端一致：completed = passed + failed；P95 取 nearest-rank ceil(0.95*N)；
// 低样本阈值 10 轮 / 20 个计时样本；排行只含已知渠道且样本足够。

import type { CheckKind, Outcome, RoundEvidence, Source, VisibleEvidenceItem } from './quality'
import type {
  ChannelComparison,
  ComparisonBase,
  ComparisonDrillRequest,
  ComparisonMetrics,
  MetricState,
} from './quality-comparison'
import { windowDates } from '@/lib/quality-comparison'

export const THRESHOLDS = { completed_rounds: 10, timed_success_samples: 20 } as const

export interface RoundSpec {
  id: number
  /** 稳定渠道 ID；null = 归属未知。 */
  channel: string | null
  channelName?: string | null
  group: string | null
  groupName?: string | null
  /** 该时区自然日 YYYY-MM-DD。 */
  day: string
  /** 当天 HH:MM（仅用于排序与展示）。 */
  time?: string
  outcome: Outcome
  /** 尝试样本数；缺省 1。 */
  attempted?: number
  /** 有计时的成功样本延迟。 */
  latencies?: number[]
  reason?: string
}

export function baseQuery(overrides: Partial<ComparisonBase> = {}): ComparisonBase {
  return {
    planVersion: 2,
    model: 'gpt-5.2-sol',
    checkKind: 'availability',
    source: 'authorized_trial',
    from: '2026-11-29T16:00:00Z',
    until: '2026-12-06T16:00:00Z',
    timezone: 'Asia/Shanghai',
    executorVersion: 'exec-1',
    checkVersion: '1',
    sampleBankVersion: 'fixed-v1',
    mappingVersion: 'map-1',
    ...overrides,
  }
}

export function drillQuery(overrides: Partial<ComparisonDrillRequest> = {}): ComparisonDrillRequest {
  return { channelId: null, unknownChannel: false, date: null, after: null, limit: 50, ...overrides }
}

function state(amount: number, minimum: number): MetricState {
  if (amount === 0) return 'no_data'
  return amount < minimum ? 'low_sample' : 'ready'
}

export function metricsOf(rounds: readonly RoundSpec[]): ComparisonMetrics {
  const count = (outcome: Outcome) => rounds.filter((round) => round.outcome === outcome).length
  const passed = count('passed')
  const failed = count('failed')
  const latencies = rounds.flatMap((round) => round.latencies ?? []).sort((a, b) => a - b)
  const completed = passed + failed
  return {
    rounds: rounds.length,
    passed,
    failed,
    completed,
    insufficient_evidence: count('insufficient_evidence'),
    not_configured: count('not_configured'),
    not_applicable: count('not_applicable'),
    budget_exhausted: count('budget_exhausted'),
    attempted_samples: rounds.length > 0 ? rounds.reduce((sum, round) => sum + (round.attempted ?? 1), 0) : null,
    timed_success_samples: latencies.length,
    p95_latency_ms: latencies.length > 0 ? latencies[Math.ceil(0.95 * latencies.length) - 1]! : null,
    pass_rate: completed > 0 ? passed / completed : null,
    pass_rate_state: state(completed, THRESHOLDS.completed_rounds),
    latency_state: state(latencies.length, THRESHOLDS.timed_success_samples),
    attempts_state: state(rounds.length, 1),
  }
}

export function roundEvidence(spec: RoundSpec, base: ComparisonBase, kind: CheckKind = base.checkKind): RoundEvidence {
  const attempted = spec.attempted ?? 1
  const timed = spec.latencies ?? []
  const binding = {
    line_id: `line-${spec.group ?? 'x'}`,
    group_id: spec.group ?? 'group-x',
    request_model: 'sol-request',
    expected_model: base.model,
    mapping_version: base.mappingVersion,
  }
  return {
    binding,
    source: base.source as Source,
    executor_version: base.executorVersion,
    plan_key: 'p1',
    plan_version: String(base.planVersion),
    round: spec.id,
    started_at_ms: 1,
    ended_at_ms: 2,
    duration_ms: 1,
    maximum_duration_ms: 10,
    outcome: spec.outcome,
    checks: [
      {
        kind,
        check_version: base.checkVersion,
        sample_bank_version: base.sampleBankVersion,
        required: true,
        outcome: spec.outcome,
        reason: spec.reason ?? 'measured',
        samples: Array.from({ length: attempted }, (_, index) => ({
          sample_id: `s-${spec.id}-${index}`,
          started_at_ms: 1,
          ended_at_ms: 2,
          latency_ms: timed[index] ?? null,
          request_attempted: true,
          request_started_at_ms: 1,
          request_ended_at_ms: 2,
          outcome: index < timed.length ? ('passed' as Outcome) : spec.outcome,
          reason: 'measured',
          http_status: index < timed.length ? 200 : null,
          response_sha256: null,
          cached_tokens: null,
          prompt_tokens: null,
          score: null,
        })),
        statistics: {
          attempted,
          successful: timed.length,
          cache_fields_present: 0,
          cache_hits: 0,
          minimum_latency_ms: null,
          maximum_latency_ms: null,
          observation_ms: 0,
        },
      },
    ],
    requests_used: attempted,
    qualifies_for_intake: false,
  }
}

export interface FixtureOptions {
  /** 候选里被排除的轮数（异版本、异源等）；只影响覆盖说明。 */
  excluded?: Partial<ChannelComparison['coverage']['excluded']>
  /** 登记过但没有任何记录的渠道（缺测）。 */
  emptyChannels?: { id: string; name: string }[]
}

/** 按请求（口径 + 下钻 + 分页）从规格生成完整响应。 */
export function buildResponse(
  rounds: readonly RoundSpec[],
  base: ComparisonBase,
  drill: ComparisonDrillRequest,
  options: FixtureOptions = {},
): ChannelComparison {
  const dates = windowDates(base.from, base.until, base.timezone)
  const ids = new Map<string | null, string | null>()
  for (const round of rounds) ids.set(round.channel, round.channelName ?? round.channel)
  for (const empty of options.emptyChannels ?? []) ids.set(empty.id, empty.name)
  const channelIds = [...ids.keys()].sort((a, b) => (a === null ? 1 : b === null ? -1 : a.localeCompare(b)))

  const channels = channelIds.map((id) => {
    const own = rounds.filter((round) => round.channel === id)
    return {
      channel_id: id,
      channel_name: ids.get(id) ?? null,
      summary: metricsOf(own),
      daily: dates.map((date) => ({ date, summary: metricsOf(own.filter((round) => round.day === date)) })),
    }
  })

  const known = channels.filter((channel) => channel.channel_id !== null)
  const byRate = known
    .filter((channel) => channel.summary.pass_rate_state === 'ready')
    .sort((a, b) => a.summary.pass_rate! - b.summary.pass_rate! || a.channel_id!.localeCompare(b.channel_id!))
  const byLatency = known
    .filter((channel) => channel.summary.latency_state === 'ready')
    .sort((a, b) => b.summary.p95_latency_ms! - a.summary.p95_latency_ms! || a.channel_id!.localeCompare(b.channel_id!))
  const byVolume = known
    .filter((channel) => channel.summary.attempted_samples !== null)
    .sort((a, b) => b.summary.attempted_samples! - a.summary.attempted_samples! || a.channel_id!.localeCompare(b.channel_id!))

  const selecting = drill.channelId !== null || drill.unknownChannel || drill.date !== null
  const selected = selecting
    ? rounds.filter(
        (round) =>
          (drill.channelId === null || round.channel === drill.channelId) &&
          (!drill.unknownChannel || round.channel === null) &&
          (drill.date === null || round.day === drill.date),
      )
    : []

  const groupKeys = [...new Set(selected.map((round) => `${round.channel ?? ''}\u0000${round.group ?? ''}`))]
  const groups = groupKeys.map((key) => {
    const own = selected.filter((round) => `${round.channel ?? ''}\u0000${round.group ?? ''}` === key)
    const first = own[0]!
    return {
      channel_id: first.channel,
      group_id: first.group,
      group_name: first.groupName ?? first.group,
      summary: metricsOf(own),
    }
  })

  const ordered = [...selected].sort((a, b) => a.id - b.id)
  const after = drill.after ?? 0
  const window = ordered.filter((round) => round.id > after)
  const page = window.slice(0, drill.limit)
  const hasMore = window.length > drill.limit
  const items = page.map((round) => ({
    id: round.id,
    job_id: `job-${round.id}`,
    line_id: `line-${round.group ?? 'x'}`,
    round: round.id,
    channel_id: round.channel,
    group_id: round.group,
    recorded_at: `${round.day}T${round.time ?? '10:00'}:00+08:00`,
    date: round.day,
    binding: roundEvidence(round, base).binding,
    outcome: round.outcome,
    reason: round.reason ?? 'measured',
    summary: metricsOf([round]),
    evidence: roundEvidence(round, base),
  }))

  const excluded = {
    invalid_identity: 0,
    other_model: 0,
    other_source: 0,
    other_version: 0,
    missing_check: 0,
    invalid_evidence: 0,
    ...options.excluded,
  }
  const dropped = Object.values(excluded).reduce((sum, amount) => sum + amount, 0)

  return {
    contract_version: 'channel-comparison-v1',
    scope: {
      plan_key: 'p1',
      plan_version: base.planVersion,
      model: base.model,
      check_kind: base.checkKind,
      source: base.source,
      from: base.from,
      until: base.until,
      timezone: base.timezone,
      time_basis: 'recorded_at',
      executor_version: base.executorVersion,
      check_version: base.checkVersion,
      sample_bank_version: base.sampleBankVersion,
      mapping_version: base.mappingVersion,
    },
    coverage: {
      complete: true,
      candidate_rounds: rounds.length + dropped,
      included_rounds: rounds.length,
      excluded,
      maximum_rounds: 1000,
      observed_at: '2026-12-06T06:00:00Z',
    },
    thresholds: { ...THRESHOLDS },
    channels,
    ranking: {
      pass_rate: byRate.map((channel) => channel.channel_id!),
      p95_latency_ms: byLatency.map((channel) => channel.channel_id!),
      attempted_samples: byVolume.map((channel) => channel.channel_id!),
    },
    selection: { channel_id: drill.channelId, unknown_channel: drill.unknownChannel, date: drill.date },
    groups,
    evidence: {
      items,
      total: ordered.length,
      returned: items.length,
      limit: drill.limit,
      has_more: hasMore,
      next_after: hasMore ? items[items.length - 1]!.id : null,
    },
  }
}

/** 事项里的演示场景：Cedar API 12-03 可用性 4/10，Pro 号池 0/6，默认分组 4/4，另有 1 轮证据不足。 */
export function cedarScenario(): RoundSpec[] {
  const rounds: RoundSpec[] = []
  let id = 0
  const add = (spec: Omit<RoundSpec, 'id'>) => rounds.push({ id: ++id, ...spec })
  // Cedar · Pro 号池：12-03 共 6 轮全部未通过（0/6）。
  for (let index = 0; index < 6; index += 1) {
    add({
      channel: 'cedar',
      channelName: 'Cedar API',
      group: 'pro-pool',
      groupName: 'Pro 号池',
      day: '2026-12-03',
      time: `10:0${index}`,
      outcome: 'failed',
      attempted: 2,
      reason: 'timeout',
    })
  }
  // Cedar · 默认分组：12-03 共 4 轮全部通过（4/4）。
  for (let index = 0; index < 4; index += 1) {
    add({
      channel: 'cedar',
      channelName: 'Cedar API',
      group: 'default-group',
      groupName: '默认分组',
      day: '2026-12-03',
      time: `12:0${index}`,
      outcome: 'passed',
      attempted: 2,
      latencies: [400 + index * 10, 420 + index * 10],
    })
  }
  // Cedar：另有 1 轮证据不足，不进分母。
  add({
    channel: 'cedar',
    channelName: 'Cedar API',
    group: 'default-group',
    groupName: '默认分组',
    day: '2026-12-03',
    time: '13:00',
    outcome: 'insufficient_evidence',
    attempted: 1,
    reason: 'samples_insufficient',
  })
  // Cedar：12-04 又有 12 轮通过，让整个窗口足够“可比”。
  for (let index = 0; index < 12; index += 1) {
    add({
      channel: 'cedar',
      channelName: 'Cedar API',
      group: 'default-group',
      groupName: '默认分组',
      day: '2026-12-04',
      time: `09:${String(index).padStart(2, '0')}`,
      outcome: 'passed',
      attempted: 2,
      latencies: [380 + index, 390 + index],
    })
  }
  // Riverline：12-03 起 12 轮，11 过 1 不过。
  for (let index = 0; index < 12; index += 1) {
    add({
      channel: 'riverline',
      channelName: 'Riverline',
      group: 'codex-line',
      groupName: 'Codex 专线',
      day: index < 6 ? '2026-12-03' : '2026-12-05',
      time: `11:${String(index).padStart(2, '0')}`,
      outcome: index === 3 ? 'failed' : 'passed',
      attempted: 2,
      latencies: index === 3 ? [] : [350 + index, 360 + index],
    })
  }
  // 雾岛：只有 1 轮，低样本。
  add({
    channel: 'mist',
    channelName: '雾岛 API',
    group: 'general',
    groupName: '通用组',
    day: '2026-12-05',
    time: '15:00',
    outcome: 'passed',
    attempted: 1,
    latencies: [540],
  })
  // 未知归属：目录无法确认。
  add({
    channel: null,
    channelName: null,
    group: null,
    groupName: null,
    day: '2026-12-04',
    time: '16:00',
    outcome: 'failed',
    attempted: 1,
    reason: 'timeout',
  })
  return rounds
}

/** 浏览器已加载的一条可展示证据：口径（模型、测项、来源、各项版本）由它发现。 */
export function loadedItem(id: number, base: ComparisonBase = baseQuery()): VisibleEvidenceItem {
  const spec: RoundSpec = { id, channel: 'cedar', group: 'default-group', day: '2026-12-03', outcome: 'passed' }
  const evidence = roundEvidence(spec, base)
  return {
    id,
    job_id: `job-${id}`,
    line_id: evidence.binding.line_id,
    round: id,
    recorded_at: '2026-12-03T10:00:00Z',
    source: base.source,
    outcome: 'passed',
    snapshot: {
      binding: evidence.binding,
      source: base.source,
      registration_version: 1,
      expires_at: '2027-01-01T00:00:00Z',
    },
    evidence,
  }
}
