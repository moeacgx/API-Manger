import { flushPromises } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import type {
  EvidenceItem,
  Operation,
  PlanDetail,
  PlanSpec,
  QualityApi,
  QualityJob,
} from '@/api/quality'
import { QualityApiError } from '@/api/quality'
import { useQuality } from '@/composables/useQuality'

// 状态机测试：版本冲突、操作键重放、切换方案后的迟到响应与证据分页。

function spec(name = '方案一'): PlanSpec {
  return {
    name,
    enabled: true,
    selections: [
      {
        line_id: 'l1',
        group_id: 'g1',
        checks: [
          { kind: 'availability', required: true, samples: 1, minimum_samples: 1 },
        ],
      },
    ],
    rounds: 3,
    interval_seconds: 60,
    minimum_observation_seconds: 120,
    sample_observation_ms: 500,
    periodic_seconds: null,
    maximum_concurrency: 2,
    round_requests: 8,
    round_timeout_seconds: 10,
    request_timeout_seconds: 3,
    line_budget: { requests: 30, tokens: 122880, cost_micros_cny: 300000 },
    plan_budget: { requests: 300, tokens: 1228800, cost_micros_cny: 3000000 },
    cache_policy: null,
  }
}

function detail(key: string, version: number, name = '方案一'): PlanDetail {
  return {
    key,
    version,
    spec: spec(name),
    reserved: { requests: 4, tokens: 8192, cost_micros_cny: 40 },
  }
}

function job(overrides: Partial<QualityJob> = {}): QualityJob {
  return {
    id: 'j1',
    plan_key: 'p1',
    plan_version: 2,
    line_id: 'l1',
    round: 1,
    status: 'queued',
    reason: 'scheduled',
    fence: 7,
    snapshot: null,
    reserved: { requests: 1, tokens: 4096, cost_micros_cny: 10 },
    ...overrides,
  }
}

function operation(items: QualityJob[], id = 'op1'): Operation {
  return { id, type: 'formal_quality', items }
}

function evidenceItem(id: number): EvidenceItem {
  return {
    id,
    job_id: 'j1',
    line_id: 'l1',
    round: 1,
    source: 'authorized_trial',
    outcome: 'passed',
    snapshot: {
      binding: {
        line_id: 'l1',
        group_id: 'g1',
        request_model: 'm',
        expected_model: 'm',
        mapping_version: '1',
      },
      source: 'authorized_trial',
      registration_version: 1,
      expires_at: '2026-12-31T00:00:00Z',
    },
    evidence: {
      binding: {
        line_id: 'l1',
        group_id: 'g1',
        request_model: 'm',
        expected_model: 'm',
        mapping_version: '1',
      },
      source: 'authorized_trial',
      executor_version: 'e',
      plan_key: 'p1',
      plan_version: '2',
      round: 1,
      started_at_ms: 1,
      ended_at_ms: 2,
      duration_ms: 1,
      maximum_duration_ms: 1000,
      outcome: 'passed',
      checks: [],
      requests_used: 1,
      qualifies_for_intake: false,
    },
    recorded_at: '2026-12-01T10:00:00Z',
  }
}

function makeApi(overrides: Partial<Record<keyof QualityApi, ReturnType<typeof vi.fn>>> = {}) {
  return {
    fetchPlans: vi.fn().mockResolvedValue({
      items: [{ key: 'p1', version: 2 }],
      next_after: 'p1',
      limit: 100,
    }),
    fetchPlan: vi.fn().mockResolvedValue(detail('p1', 2)),
    savePlan: vi.fn(),
    enqueuePlan: vi.fn(),
    fetchOperation: vi.fn(),
    fetchJob: vi.fn(),
    cancelJob: vi.fn(),
    fetchEvidence: vi.fn().mockResolvedValue({ items: [], next_after: null, limit: 50 }),
    fetchCandidate: vi.fn(),
    ...overrides,
  }
}

function asApi(api: ReturnType<typeof makeApi>): QualityApi {
  return api as unknown as QualityApi
}

async function settle() {
  await flushPromises()
  await flushPromises()
}

describe('useQuality：载入', () => {
  it('列表项补读详情，自动选中第一个方案并读取证据', async () => {
    const api = makeApi()
    const quality = useQuality({ api: asApi(api), autoLoad: false })
    await quality.loadPlans(true)
    await settle()

    expect(quality.plans.value.rows).toHaveLength(1)
    expect(quality.plans.value.rows[0]!.phase).toBe('ready')
    expect(quality.selectedKey.value).toBe('p1')
    expect(quality.detail.value.plan?.spec.name).toBe('方案一')
    expect(api.fetchEvidence).toHaveBeenCalled()
    quality.stop()
  })

  it('403 的方案行标记为无权查看，而不是普通错误', async () => {
    const api = makeApi({
      fetchPlan: vi.fn().mockRejectedValue(new QualityApiError('forbidden', 403)),
    })
    const quality = useQuality({ api: asApi(api), autoLoad: false })
    await quality.loadPlans(true)
    await settle()

    expect(quality.plans.value.rows[0]!.phase).toBe('forbidden')
    quality.stop()
  })
})

describe('useQuality：版本冲突', () => {
  it('409 保留冲突状态且不覆盖详情；显式读取后才拿到服务端版本', async () => {
    const api = makeApi({
      savePlan: vi.fn().mockRejectedValue(new QualityApiError('conflict', 409)),
    })
    const quality = useQuality({ api: asApi(api), autoLoad: false })
    await quality.loadPlans(true)
    await settle()

    const before = quality.detail.value.plan
    const result = await quality.savePlan('p1', 2, spec('改过的名字'))
    expect(result.ok).toBe(false)
    expect(quality.saveConflict.value).toEqual({
      key: 'p1',
      attemptedVersion: 2,
      serverVersion: null,
    })
    // 服务端内容没有被写进详情，草稿由调用方保留。
    expect(quality.detail.value.plan).toBe(before)

    api.fetchPlan.mockResolvedValueOnce(detail('p1', 5, '服务端方案'))
    const probed = await quality.probeVersion('p1')
    expect(probed.ok).toBe(true)
    expect(quality.saveConflict.value?.serverVersion).toBe(5)
    quality.stop()
  })
})

describe('useQuality：执行与操作键', () => {
  it('202 受理后记录回执；未确认失败保持 unknown，并按原键重放', async () => {
    const api = makeApi({
      enqueuePlan: vi
        .fn()
        .mockRejectedValueOnce(new QualityApiError('network'))
        .mockResolvedValueOnce(operation([job()])),
    })
    const quality = useQuality({
      api: asApi(api),
      autoLoad: false,
      pollIntervalMs: 100_000,
    })
    await quality.loadPlans(true)
    await settle()

    const first = await quality.startExecution('p1', 2)
    expect(first.ok).toBe(false)
    expect(quality.attempts.value['p1']!.phase).toBe('unknown')
    const originalKey = quality.attempts.value['p1']!.operationKey

    await quality.replayExecution()
    const calls = api.enqueuePlan.mock.calls
    expect(calls).toHaveLength(2)
    expect(calls[0]![1]).toMatchObject({ operation_key: originalKey, expected_version: 2 })
    expect(calls[1]![1]).toMatchObject({ operation_key: originalKey, expected_version: 2 })
    expect(quality.attempts.value['p1']!.phase).toBe('accepted')
    expect(quality.operations.value['p1']!.operation?.items).toHaveLength(1)
    quality.stop()
  })

  it('明确新建执行才换新键', async () => {
    const api = makeApi({
      enqueuePlan: vi.fn().mockResolvedValue(operation([job({ status: 'completed' })])),
    })
    const quality = useQuality({ api: asApi(api), autoLoad: false })
    await quality.loadPlans(true)
    await settle()

    await quality.startExecution('p1', 2)
    const firstKey = quality.attempts.value['p1']!.operationKey
    await quality.startNewExecution()
    const calls = api.enqueuePlan.mock.calls
    const secondKey = (calls[1]![1] as { operation_key: string }).operation_key
    expect(secondKey).not.toBe(firstKey)
    expect(secondKey.startsWith('manual:')).toBe(true)
    quality.stop()
  })

  it('明确拒绝（409）标记为 rejected，不进入未确认', async () => {
    const api = makeApi({
      enqueuePlan: vi.fn().mockRejectedValue(new QualityApiError('conflict', 409)),
    })
    const quality = useQuality({ api: asApi(api), autoLoad: false })
    await quality.loadPlans(true)
    await settle()

    const result = await quality.startExecution('p1', 2)
    expect(result.ok).toBe(false)
    expect(quality.attempts.value['p1']!.phase).toBe('rejected')
    quality.stop()
  })
})

describe('useQuality：切换方案', () => {
  it('切换后，旧方案的迟到响应不会覆盖当前详情', async () => {
    let resolveOld: (value: PlanDetail) => void = () => {}
    const pendingOld = new Promise<PlanDetail>((resolve) => {
      resolveOld = resolve
    })
    const api = makeApi({
      fetchPlans: vi.fn().mockResolvedValue({
        items: [
          { key: 'p1', version: 2 },
          { key: 'p2', version: 1 },
        ],
        next_after: 'p2',
        limit: 100,
      }),
      fetchPlan: vi.fn((key: string) => {
        if (key === 'p1') return pendingOld
        return Promise.resolve(detail('p2', 1, '方案二'))
      }),
    })
    const quality = useQuality({ api: asApi(api), autoLoad: false })
    await quality.loadPlans(true)
    await flushPromises()
    expect(quality.selectedKey.value).toBe('p1')

    await quality.selectPlan('p2')
    await settle()
    expect(quality.detail.value.plan?.spec.name).toBe('方案二')

    resolveOld(detail('p1', 2, '旧方案'))
    await settle()
    expect(quality.detail.value.key).toBe('p2')
    expect(quality.detail.value.plan?.spec.name).toBe('方案二')
    quality.stop()
  })
})

describe('useQuality：取消', () => {
  it('只用回执里的栅栏取消，并就地更新那一条线路', async () => {
    const queued = job()
    const cancelled = { ...queued, status: 'cancelled' as const, reason: 'administrator_cancelled' }
    const api = makeApi({
      enqueuePlan: vi.fn().mockResolvedValue(operation([queued])),
      cancelJob: vi.fn().mockResolvedValue(cancelled),
    })
    const quality = useQuality({
      api: asApi(api),
      autoLoad: false,
      pollIntervalMs: 100_000,
    })
    await quality.loadPlans(true)
    await settle()
    await quality.startExecution('p1', 2)

    const result = await quality.cancel(queued)
    expect(result.ok).toBe(true)
    expect(api.cancelJob).toHaveBeenCalledWith('j1', { expected_fence: 7 })
    expect(quality.operations.value['p1']!.operation?.items[0]!.status).toBe('cancelled')
    quality.stop()
  })
})

describe('useQuality：证据分页与筛选', () => {
  it('使用数字游标加载更晚的证据，并按来源与时间窗重查', async () => {
    const api = makeApi({
      fetchEvidence: vi
        .fn()
        .mockResolvedValueOnce({ items: [evidenceItem(1), evidenceItem(2)], next_after: 2, limit: 2 })
        .mockResolvedValueOnce({ items: [evidenceItem(3)], next_after: 3, limit: 2 })
        .mockResolvedValueOnce({ items: [evidenceItem(9)], next_after: 9, limit: 2 }),
    })
    const quality = useQuality({ api: asApi(api), autoLoad: false, limit: 2 })
    await quality.loadPlans(true)
    await settle()

    expect(quality.evidence.value.items).toHaveLength(2)
    expect(quality.evidence.value.hasMore).toBe(true)

    await quality.loadMoreEvidence()
    expect(quality.evidence.value.items).toHaveLength(3)
    const secondQuery = api.fetchEvidence.mock.calls[1]![1] as { after?: number }
    expect(secondQuery.after).toBe(2)

    quality.applyEvidenceFilters({
      source: 'protocol_fixture',
      from: '2026-12-01T00:00:00.000Z',
      until: '2026-12-02T00:00:00.000Z',
    })
    await settle()
    const thirdQuery = api.fetchEvidence.mock.calls[2]![1] as {
      after?: number
      source?: string
      from?: string
      until?: string
    }
    expect(thirdQuery.source).toBe('protocol_fixture')
    expect(thirdQuery.from).toBe('2026-12-01T00:00:00.000Z')
    expect(thirdQuery.until).toBe('2026-12-02T00:00:00.000Z')
    expect(thirdQuery.after).toBeUndefined()
    expect(quality.evidence.value.items).toHaveLength(1)
    quality.stop()
  })
})

describe('useQuality：正式渠道筛选', () => {
  async function ready(responses: unknown[]) {
    const fetchEvidence = vi.fn()
    for (const page of responses) fetchEvidence.mockResolvedValueOnce(page)
    fetchEvidence.mockResolvedValue({ items: [], next_after: null, limit: 2 })
    const api = makeApi({ fetchEvidence })
    const quality = useQuality({ api: asApi(api), autoLoad: false, limit: 2 })
    await quality.loadPlans(true)
    await settle()
    return { api, quality }
  }
  const queryAt = (api: ReturnType<typeof makeApi>, index: number) =>
    api.fetchEvidence.mock.calls[index]![1] as Record<string, unknown>

  it('指定 siteId 时出站 site_id，游标清空，其余筛选与方案保持', async () => {
    const { api, quality } = await ready([
      { items: [evidenceItem(1), evidenceItem(2)], next_after: 2, limit: 2 },
      { items: [evidenceItem(3)], next_after: 3, limit: 2 },
      { items: [evidenceItem(7)], next_after: 7, limit: 2 },
    ])
    expect(queryAt(api, 0)).toEqual({ after: undefined, limit: 2 })
    expect('site_id' in queryAt(api, 0)).toBe(false)

    await quality.loadMoreEvidence()
    expect(queryAt(api, 1).after).toBe(2)
    expect('site_id' in queryAt(api, 1)).toBe(false)

    quality.applyEvidenceFilters({ source: 'authorized_trial', siteId: 'site-1' })
    await settle()
    expect(queryAt(api, 2)).toEqual({
      after: undefined,
      limit: 2,
      source: 'authorized_trial',
      site_id: 'site-1',
    })
    expect(quality.evidence.value.nextAfter).toBe(7)
    expect(quality.evidence.value.items.map((item) => item.id)).toEqual([7])
    expect(quality.evidence.value.filters.siteId).toBe('site-1')
    expect(quality.selectedKey.value).toBe('p1')

    // 之后只改时间窗：siteId 与来源保持，游标重新开始。
    quality.applyEvidenceFilters({ from: '2026-12-01T00:00:00.000Z' })
    await settle()
    expect(queryAt(api, 3)).toMatchObject({
      source: 'authorized_trial',
      site_id: 'site-1',
      from: '2026-12-01T00:00:00.000Z',
    })
    expect(queryAt(api, 3).after).toBeUndefined()
    quality.stop()
  })

  it('筛选后的加载更多沿用 siteId 与游标；清除后 site_id 消失', async () => {
    const { api, quality } = await ready([
      { items: [evidenceItem(1), evidenceItem(2)], next_after: 2, limit: 2 },
      { items: [evidenceItem(5), evidenceItem(6)], next_after: 6, limit: 2 },
      { items: [evidenceItem(8)], next_after: 8, limit: 2 },
    ])
    quality.applyEvidenceFilters({ siteId: 'site-1' })
    await settle()
    await quality.loadMoreEvidence()
    expect(queryAt(api, 2)).toMatchObject({ after: 6, site_id: 'site-1' })

    quality.clearEvidenceFilters()
    await settle()
    const cleared = queryAt(api, 3)
    expect('site_id' in cleared).toBe(false)
    expect(cleared.after).toBeUndefined()
    expect(quality.evidence.value.filters).toEqual({
      from: null,
      until: null,
      source: null,
      siteId: null,
    })
    quality.stop()
  })

  it('siteId 传 null 或空串等同清除；非法 ID 整体拒绝，不发请求也不改筛选', async () => {
    const { api, quality } = await ready([])
    quality.applyEvidenceFilters({ siteId: 'site-1' })
    await settle()
    const before = api.fetchEvidence.mock.calls.length

    quality.applyEvidenceFilters({ siteId: 'bad id?', source: 'protocol_fixture' })
    await settle()
    expect(api.fetchEvidence.mock.calls.length).toBe(before)
    expect(quality.evidence.value.filters).toMatchObject({ siteId: 'site-1', source: null })
    expect(quality.notice.value?.tone).toBe('error')

    quality.applyEvidenceFilters({ siteId: '' })
    await settle()
    expect('site_id' in queryAt(api, before)).toBe(false)
    expect(quality.evidence.value.filters.siteId).toBeNull()
    quality.stop()
  })
})
