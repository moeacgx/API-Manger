import { describe, expect, it } from 'vitest'
import type {
  CheckEvidence,
  CheckKind,
  EvidenceItem,
  EvidenceSample,
  Outcome,
  Source,
  PublicTargetSnapshot,
} from '@/api/quality'
import { chartMaximum, percentile, trendFromEvidence } from '@/lib/quality-trend'

// 趋势口径：轮次桶与测项桶分开；不同来源不合并；缺失统计保持 null。

const SNAPSHOT: PublicTargetSnapshot = {
  binding: {
    line_id: 'l1',
    group_id: 'g1',
    request_model: 'gpt-x',
    expected_model: 'gpt-x-2026',
    mapping_version: 'm1',
  },
  source: 'authorized_trial',
  registration_version: 1,
  expires_at: '2026-12-31T00:00:00Z',
}

function sample(latency: number | null): EvidenceSample {
  return {
    sample_id: `s-${latency ?? 'none'}`,
    started_at_ms: 1,
    ended_at_ms: 2,
    latency_ms: latency,
    request_attempted: true,
    request_started_at_ms: 1,
    request_ended_at_ms: 2,
    outcome: latency === null ? 'failed' : 'passed',
    reason: latency === null ? 'timeout' : 'measured',
    http_status: latency === null ? null : 200,
    response_sha256: null,
    cached_tokens: null,
    prompt_tokens: null,
    score: null,
  }
}

function checkEvidence(
  kind: CheckKind,
  attempted: number,
  successful: number,
  latencies: number[],
  cache: { fields: number; hits: number } = { fields: 0, hits: 0 },
): CheckEvidence {
  return {
    kind,
    check_version: '1',
    sample_bank_version: 'fixed-v1',
    required: true,
    outcome: 'passed',
    reason: 'measured',
    samples: latencies.map(sample),
    statistics: {
      attempted,
      successful,
      cache_fields_present: cache.fields,
      cache_hits: cache.hits,
      minimum_latency_ms: latencies.length ? Math.min(...latencies) : null,
      maximum_latency_ms: latencies.length ? Math.max(...latencies) : null,
      observation_ms: 500,
    },
  }
}

function evidenceItem(options: {
  id: number
  recordedAt: string
  source?: Source
  outcome?: Outcome
  requests?: number
  checks?: CheckEvidence[]
}): EvidenceItem {
  const source = options.source ?? 'authorized_trial'
  const outcome = options.outcome ?? 'passed'
  return {
    id: options.id,
    job_id: 'j1',
    line_id: 'l1',
    round: 1,
    source,
    outcome,
    snapshot: SNAPSHOT,
    evidence: {
      binding: SNAPSHOT.binding,
      source,
      executor_version: 'exec-1',
      plan_key: 'plan',
      plan_version: '1',
      round: 1,
      started_at_ms: 1,
      ended_at_ms: 2,
      duration_ms: 1,
      maximum_duration_ms: 1000,
      outcome,
      checks: options.checks ?? [],
      requests_used: options.requests ?? 0,
      qualifies_for_intake: false,
    },
    recorded_at: options.recordedAt,
  }
}

describe('trendFromEvidence：轮次口径', () => {
  it('同一小时内合并轮数，跨小时分桶；请求数照实累加', () => {
    const trend = trendFromEvidence([
      evidenceItem({ id: 1, recordedAt: '2026-12-01T10:00:00Z', requests: 3 }),
      evidenceItem({ id: 2, recordedAt: '2026-12-01T10:20:00Z', requests: 2 }),
      evidenceItem({ id: 3, recordedAt: '2026-12-01T13:00:00Z', requests: 4 }),
    ])
    expect(trend.granularity).toBe('hour')
    expect(trend.used).toBe(3)
    expect(trend.roundBuckets).toHaveLength(2)
    expect(trend.roundBuckets[0]!.rounds).toBe(2)
    expect(trend.roundBuckets[0]!.requests).toBe(5)
    expect(trend.roundBuckets[1]!.rounds).toBe(1)
  })

  it('通过、未通过与其他结果分开计数', () => {
    const trend = trendFromEvidence([
      evidenceItem({ id: 1, recordedAt: '2026-12-01T10:00:00Z', outcome: 'passed' }),
      evidenceItem({ id: 2, recordedAt: '2026-12-01T10:10:00Z', outcome: 'failed' }),
      evidenceItem({ id: 3, recordedAt: '2026-12-01T10:20:00Z', outcome: 'not_configured' }),
    ])
    expect(trend.roundBuckets).toHaveLength(1)
    const bucket = trend.roundBuckets[0]!
    expect([bucket.passed, bucket.failed, bucket.other]).toEqual([1, 1, 1])
    expect(trend.totals[0]).toMatchObject({ rounds: 3, passed: 1, failed: 1, other: 1 })
  })

  it('夹具与正式实测分成不同桶，合计按来源分别给出，不合并比率', () => {
    const trend = trendFromEvidence([
      evidenceItem({ id: 1, recordedAt: '2026-12-01T10:00:00Z', source: 'authorized_trial' }),
      evidenceItem({ id: 2, recordedAt: '2026-12-01T10:10:00Z', source: 'protocol_fixture' }),
      evidenceItem({ id: 3, recordedAt: '2026-12-01T10:20:00Z', source: 'simulation' }),
    ])
    expect(trend.roundBuckets).toHaveLength(3)
    expect(trend.sources).toEqual(['authorized_trial', 'protocol_fixture', 'simulation'])
    expect(trend.totals).toHaveLength(3)
    expect(trend.totals.map((total) => total.source)).toEqual([
      'authorized_trial',
      'protocol_fixture',
      'simulation',
    ])
  })

  it('跨度超过 48 小时按天分桶', () => {
    const trend = trendFromEvidence([
      evidenceItem({ id: 1, recordedAt: '2026-12-01T10:00:00Z' }),
      evidenceItem({ id: 2, recordedAt: '2026-12-04T10:00:00Z' }),
    ])
    expect(trend.granularity).toBe('day')
    expect(trend.roundBuckets).toHaveLength(2)
  })

  it('时间无法识别的证据不计入统计，但会报告条数', () => {
    const trend = trendFromEvidence([
      evidenceItem({ id: 1, recordedAt: '2026-12-01T10:00:00Z' }),
      evidenceItem({ id: 2, recordedAt: 'not-a-date' }),
    ])
    expect(trend.used).toBe(1)
    expect(trend.invalid).toBe(1)
    expect(trend.roundBuckets).toHaveLength(1)
  })

  it('图表纵轴至少为 1，避免除零；真实轮数仍然照实', () => {
    expect(chartMaximum(trendFromEvidence([]))).toBe(1)
    const one = trendFromEvidence([evidenceItem({ id: 1, recordedAt: '2026-12-01T10:00:00Z' })])
    expect(chartMaximum(one)).toBe(1)
  })
})

describe('trendFromEvidence：后端隐藏的历史行', () => {
  it('source/snapshot/evidence 全为 null 的行只计 hidden，不进入桶、合计或请求数', () => {
    const hiddenRow: EvidenceItem = {
      id: 2,
      job_id: 'j-hidden',
      line_id: 'l-hidden',
      round: 1,
      source: null,
      outcome: 'insufficient_evidence',
      snapshot: null,
      evidence: null,
      recorded_at: '2026-12-01T10:05:00Z',
    }
    const trend = trendFromEvidence([
      evidenceItem({ id: 1, recordedAt: '2026-12-01T10:00:00Z', requests: 3 }),
      hiddenRow,
    ])
    expect(trend.hidden).toBe(1)
    expect(trend.used).toBe(1)
    expect(trend.roundBuckets).toHaveLength(1)
    expect(trend.roundBuckets[0]).toMatchObject({ rounds: 1, other: 0, requests: 3 })
    expect(trend.totals).toHaveLength(1)

    const onlyHidden = trendFromEvidence([hiddenRow])
    expect(onlyHidden.used).toBe(0)
    expect(onlyHidden.hidden).toBe(1)
    expect(onlyHidden.totals).toEqual([])
  })
})

describe('trendFromEvidence：测项口径', () => {
  it('每个测项各自使用自己的分母，不相加', () => {
    const trend = trendFromEvidence([
      evidenceItem({
        id: 1,
        recordedAt: '2026-12-01T10:00:00Z',
        checks: [
          checkEvidence('availability', 2, 2, [100, 120]),
          checkEvidence('candy', 3, 1, [300]),
        ],
      }),
    ])
    expect(trend.checkBuckets).toHaveLength(2)
    const availability = trend.checkBuckets.find((bucket) => bucket.kind === 'availability')!
    const candy = trend.checkBuckets.find((bucket) => bucket.kind === 'candy')!
    expect(availability.attempted).toBe(2)
    expect(availability.successful).toBe(2)
    expect(candy.attempted).toBe(3)
    expect(candy.successful).toBe(1)
  })

  it('同一桶的同一测项跨轮次累加，并重新计算百分位', () => {
    const trend = trendFromEvidence([
      evidenceItem({
        id: 1,
        recordedAt: '2026-12-01T10:00:00Z',
        checks: [checkEvidence('cache_stability', 2, 2, [100, 200])],
      }),
      evidenceItem({
        id: 2,
        recordedAt: '2026-12-01T10:20:00Z',
        checks: [checkEvidence('cache_stability', 2, 2, [300, 400])],
      }),
    ])
    expect(trend.checkBuckets).toHaveLength(1)
    const bucket = trend.checkBuckets[0]!
    expect(bucket.attempted).toBe(4)
    expect(bucket.successful).toBe(4)
    expect(bucket.p50).toBe(200)
    expect(bucket.p95).toBe(400)
    expect(bucket.minimum).toBe(100)
    expect(bucket.maximum).toBe(400)
  })

  it('没有成功延迟时百分位为 null，不补 0', () => {
    const trend = trendFromEvidence([
      evidenceItem({
        id: 1,
        recordedAt: '2026-12-01T10:00:00Z',
        checks: [checkEvidence('availability', 1, 0, [])],
      }),
    ])
    const bucket = trend.checkBuckets[0]!
    expect(bucket.p50).toBeNull()
    expect(bucket.p95).toBeNull()
    expect(bucket.minimum).toBeNull()
  })

  it('缓存字段缺失时命中与字段都是 0，界面据此显示 —', () => {
    const trend = trendFromEvidence([
      evidenceItem({
        id: 1,
        recordedAt: '2026-12-01T10:00:00Z',
        checks: [checkEvidence('cache_stability', 2, 2, [100, 120])],
      }),
    ])
    expect(trend.checkBuckets[0]!.cacheFields).toBe(0)
  })
})

describe('percentile：最近秩', () => {
  it('空样本返回 null；单样本返回自身', () => {
    expect(percentile([], 50)).toBeNull()
    expect(percentile([42], 50)).toBe(42)
    expect(percentile([42], 95)).toBe(42)
  })

  it('不使用插值，取实际样本值', () => {
    expect(percentile([1, 2, 3, 4], 50)).toBe(2)
    expect(percentile([1, 2, 3, 4], 95)).toBe(4)
  })
})
