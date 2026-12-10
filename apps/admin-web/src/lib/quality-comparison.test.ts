import { describe, expect, it } from 'vitest'
import type { EvidenceItem, VisibleEvidenceItem } from '@/api/quality'
import { baseQuery, buildResponse, cedarScenario, drillQuery, metricsOf } from '@/api/quality-comparison-fixtures'
import {
  buildWindow,
  chartValue,
  deriveScopeOptions,
  formatMetric,
  lowSampleNote,
  metricState,
  metricSupport,
  niceCeiling,
  resolveScope,
  setAsideNotes,
  toDrawerItem,
  versionKey,
  windowDates,
} from './quality-comparison'

function visible(
  overrides: { id: number; source?: VisibleEvidenceItem['source']; executor?: string; check?: string; bank?: string; mapping?: string; model?: string; kind?: string },
): EvidenceItem {
  const binding = {
    line_id: 'l1',
    group_id: 'g1',
    request_model: 'req',
    expected_model: overrides.model ?? 'gpt-5.2-sol',
    mapping_version: overrides.mapping ?? 'map-1',
  }
  const source = overrides.source ?? 'authorized_trial'
  return {
    id: overrides.id,
    job_id: `j${overrides.id}`,
    line_id: 'l1',
    round: 1,
    recorded_at: '2026-12-03T10:00:00Z',
    source,
    outcome: 'passed',
    snapshot: { binding, source, registration_version: 1, expires_at: '2027-01-01T00:00:00Z' },
    evidence: {
      binding,
      source,
      executor_version: overrides.executor ?? 'exec-1',
      plan_key: 'p1',
      plan_version: '2',
      round: 1,
      started_at_ms: 1,
      ended_at_ms: 2,
      duration_ms: 1,
      maximum_duration_ms: 10,
      outcome: 'passed',
      checks: [
        {
          kind: (overrides.kind ?? 'availability') as 'availability',
          check_version: overrides.check ?? '1',
          sample_bank_version: overrides.bank ?? 'fixed-v1',
          required: true,
          outcome: 'passed',
          reason: 'measured',
          samples: [],
          statistics: {
            attempted: 0,
            successful: 0,
            cache_fields_present: 0,
            cache_hits: 0,
            minimum_latency_ms: null,
            maximum_latency_ms: null,
            observation_ms: 0,
          },
        },
      ],
      requests_used: 0,
      qualifies_for_intake: false,
    },
  }
}

describe('时间窗口与时区', () => {
  it('按该时区自然日取最近 N 天，结束于明天 0 点（左闭右开）', () => {
    // 上海 2026-12-06 14:00。
    const window = buildWindow(7, 'Asia/Shanghai', new Date('2026-12-06T06:00:00Z'))
    expect(window.from).toBe('2026-11-29T16:00:00Z')
    expect(window.until).toBe('2026-12-06T16:00:00Z')
    expect(window.dates).toEqual([
      '2026-11-30',
      '2026-12-01',
      '2026-12-02',
      '2026-12-03',
      '2026-12-04',
      '2026-12-05',
      '2026-12-06',
    ])
  })

  it('UTC 与 UTC+08:00 的“今天”可以不同；跨日边界不丢天', () => {
    // UTC 2026-12-06 20:00 = 上海 12-07 04:00。
    const now = new Date('2026-12-06T20:00:00Z')
    expect(buildWindow(1, 'UTC', now).dates).toEqual(['2026-12-06'])
    expect(buildWindow(1, 'Asia/Singapore', now).dates).toEqual(['2026-12-07'])
  })

  it('31 天是服务端上限，窗口恰为 31 个自然日', () => {
    const window = buildWindow(31, 'Asia/Shanghai', new Date('2026-12-06T06:00:00Z'))
    expect(window.dates).toHaveLength(31)
    expect(Date.parse(window.until) - Date.parse(window.from)).toBe(31 * 86_400_000)
    expect(windowDates(window.from, window.until, 'Asia/Shanghai')).toEqual(window.dates)
  })

  it('非法窗口没有日期', () => {
    expect(windowDates('bad', '2026-12-01T00:00:00Z', 'UTC')).toEqual([])
    expect(windowDates('2026-12-02T00:00:00Z', '2026-12-01T00:00:00Z', 'UTC')).toEqual([])
  })
})

describe('口径发现：只来自已加载证据，版本不混合', () => {
  it('同模型同测项但版本不同 → 两个口径；来源不同 → 各自独立', () => {
    const items = [
      visible({ id: 1 }),
      visible({ id: 2 }),
      visible({ id: 3, bank: 'fixed-v2' }),
      visible({ id: 4, source: 'simulation' }),
    ]
    const options = deriveScopeOptions(items)
    expect(options).toHaveLength(3)
    expect(options[0]).toMatchObject({ source: 'authorized_trial', sampleBankVersion: 'fixed-v1', rounds: 2 })
    expect(new Set(options.map((option) => versionKey(option))).size).toBe(2)
    expect(options.some((option) => option.source === 'simulation')).toBe(true)
  })

  it('隐藏证据与版本缺失的条目不产生口径', () => {
    const hidden: EvidenceItem = {
      id: 9,
      job_id: 'j9',
      line_id: 'l9',
      round: 1,
      recorded_at: '2026-12-03T10:00:00Z',
      source: null,
      outcome: 'insufficient_evidence',
      snapshot: null,
      evidence: null,
    }
    expect(deriveScopeOptions([hidden, visible({ id: 1, check: '' })])).toEqual([])
  })

  it('选择回落：模型 → 测项（优先可用性）→ 来源（优先正式实测）→ 版本', () => {
    const items = [
      visible({ id: 1, source: 'simulation' }),
      visible({ id: 2, source: 'authorized_trial', kind: 'cache_stability' }),
      visible({ id: 3, source: 'authorized_trial', kind: 'availability' }),
      visible({ id: 4, source: 'authorized_trial', kind: 'availability', mapping: 'map-2' }),
      visible({ id: 5, source: 'authorized_trial', kind: 'availability', mapping: 'map-2' }),
    ]
    const options = deriveScopeOptions(items)
    const fallback = resolveScope(options, { model: 'gone', kind: null, source: null, version: null })
    expect(fallback.selected).toMatchObject({ checkKind: 'availability', source: 'authorized_trial', mappingVersion: 'map-2' })
    expect(fallback.sources).toEqual(['authorized_trial', 'simulation'])
    expect(fallback.versions).toHaveLength(2)

    const pinned = resolveScope(options, {
      model: 'gpt-5.2-sol',
      kind: 'availability',
      source: 'authorized_trial',
      version: versionKey(options.find((option) => option.mappingVersion === 'map-1' && option.checkKind === 'availability' && option.source === 'authorized_trial')!),
    })
    expect(pinned.selected?.mappingVersion).toBe('map-1')
  })
})

describe('指标展示：缺测与真实零值分开，数值来自服务端', () => {
  const none = metricsOf([])
  const zeroRate = metricsOf([
    { id: 1, channel: 'a', group: 'g', day: '2026-12-03', outcome: 'failed', attempted: 2 },
    { id: 2, channel: 'a', group: 'g', day: '2026-12-03', outcome: 'failed', attempted: 2 },
  ])

  it('无记录 → “—”；真实 0% 与真实 0 次保留', () => {
    expect(formatMetric(none, 'pass_rate')).toBe('—')
    expect(formatMetric(none, 'p95_latency_ms')).toBe('—')
    expect(formatMetric(none, 'attempted_samples')).toBe('—')
    expect(formatMetric(zeroRate, 'pass_rate')).toBe('0%')
    expect(formatMetric(zeroRate, 'p95_latency_ms')).toBe('—')
    const zeroAttempts = metricsOf([{ id: 1, channel: 'a', group: 'g', day: '2026-12-03', outcome: 'not_configured', attempted: 0 }])
    expect(zeroAttempts.attempted_samples).toBe(0)
    expect(formatMetric(zeroAttempts, 'attempted_samples')).toBe('0 次')
    expect(formatMetric(zeroAttempts, 'pass_rate')).toBe('—')
  })

  it('百分比保留一位小数，P95 带千分位与 ms，不做舍入成秒', () => {
    const third = metricsOf([
      { id: 1, channel: 'a', group: 'g', day: 'd', outcome: 'passed', latencies: [1234] },
      { id: 2, channel: 'a', group: 'g', day: 'd', outcome: 'failed' },
      { id: 3, channel: 'a', group: 'g', day: 'd', outcome: 'failed' },
    ])
    expect(formatMetric(third, 'pass_rate')).toBe('33.3%')
    expect(formatMetric(third, 'p95_latency_ms')).toBe('1,234 ms')
    expect(chartValue(third, 'pass_rate')).toBeCloseTo(33.333, 2)
    expect(chartValue(none, 'pass_rate')).toBeNull()
  })

  it('出处写清分子分母；证据不足等单列且不进分母', () => {
    const day = buildResponse(cedarScenario(), baseQuery(), drillQuery()).channels
      .find((channel) => channel.channel_id === 'cedar')!
      .daily.find((entry) => entry.date === '2026-12-03')!.summary
    expect(metricSupport(day, 'pass_rate')).toBe('4/10 轮通过')
    expect(setAsideNotes(day)).toEqual(['1 轮证据不足'])
    expect(metricSupport(none, 'pass_rate')).toBe('暂无记录')
    expect(metricSupport(metricsOf([{ id: 1, channel: 'a', group: 'g', day: 'd', outcome: 'insufficient_evidence' }]), 'pass_rate')).toBe(
      '无完成轮次（不计通过率）',
    )
  })

  it('低样本说明使用服务端阈值', () => {
    const low = metricsOf([{ id: 1, channel: 'a', group: 'g', day: 'd', outcome: 'passed', latencies: [100] }])
    expect(metricState(low, 'pass_rate')).toBe('low_sample')
    expect(lowSampleNote(low, 'pass_rate', { completed_rounds: 10, timed_success_samples: 20 })).toBe('样本少：完成 1 轮，不足 10 轮')
    expect(lowSampleNote(low, 'p95_latency_ms', { completed_rounds: 10, timed_success_samples: 20 })).toBe('样本少：1 个计时样本，不足 20 个')
    expect(lowSampleNote(low, 'attempted_samples', { completed_rounds: 10, timed_success_samples: 20 })).toBeNull()
  })

  it('纵轴上界取 1/2/5 × 10^n', () => {
    expect(niceCeiling(0)).toBe(1)
    expect(niceCeiling(7)).toBe(10)
    expect(niceCeiling(143)).toBe(200)
    expect(niceCeiling(905)).toBe(1000)
    expect(niceCeiling(2)).toBe(2)
  })
})

describe('与既有证据抽屉对接', () => {
  it('适配条目没有授权快照，来源与整轮结论取自白名单证据本身', () => {
    const response = buildResponse(cedarScenario(), baseQuery(), drillQuery({ channelId: 'cedar', date: '2026-12-03' }))
    const row = response.evidence.items[0]!
    const adapted = toDrawerItem(row)
    expect(adapted.snapshot).toBeNull()
    expect(adapted.source).toBe('authorized_trial')
    expect(adapted.outcome).toBe(row.evidence.outcome)
    expect(adapted.evidence).toBe(row.evidence)
    expect(adapted.id).toBe(row.id)
  })
})
