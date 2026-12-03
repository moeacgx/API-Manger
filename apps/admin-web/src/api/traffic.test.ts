import { describe, expect, it, vi } from 'vitest'
import { onSessionUnauthorized, rotateSessionEpoch, sessionEpoch } from './session-guard'
import {
  HISTORY_LIMIT,
  MAX_TRAFFIC_RESPONSE_BYTES,
  TARGETS_LIMIT,
  TRAFFIC_BASE,
  fetchTrafficHistory,
  fetchTrafficTargets,
  type TrafficCursor,
  type TrafficHistoryPage,
  type TrafficMetadata,
  type TrafficMetrics,
  type TrafficObservation,
  type TrafficTargetPage,
} from './traffic'

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function textResponse(text: string, status = 200): Response {
  return new Response(text, { status, headers: { 'Content-Type': 'application/json' } })
}

function recordingFetch(response: Response) {
  const calls: { input: string; init: RequestInit }[] = []
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ input: String(input), init: init ?? {} })
    return response.clone()
  }) as unknown as typeof fetch
  return { fetchImpl, calls }
}

function queryOf(url: string): URLSearchParams {
  return new URL(url, 'http://localhost').searchParams
}

function metrics(overrides: Partial<TrafficMetrics> = {}): TrafficMetrics {
  return {
    attempts: 12,
    attempt_eligible: 10,
    successes: 9,
    failures: 2,
    cancelled: 1,
    quality_eligible: 8,
    quality_successes: 7,
    upstream_calls: 11,
    upstream_status_samples: 10,
    upstream_429: 1,
    upstream_4xx: 0,
    upstream_5xx: 1,
    latency_samples: 9,
    avg_latency_ms: 420.5,
    p95_latency_ms: 900,
    ttft_samples: 8,
    avg_ttft_ms: 120.25,
    p95_ttft_ms: 300,
    live_events: 10,
    legacy_events: 2,
    minimum_samples: 20,
    sample_sufficient: false,
    ...overrides,
  }
}

function metadata(overrides: Partial<TrafficMetadata> = {}): TrafficMetadata {
  return {
    generated_at: 1764691200,
    reliable_from_ts: 1764687600,
    data_start_ts: 1764684000,
    data_end_ts: 1764691200,
    last_flushed_at: 1764691200,
    runtime_pending_batch_count: 0,
    runtime_flush_failure_count: 0,
    runtime_last_flush_error_at: 0,
    bucket_level: 'channel',
    bucket_seconds: 3600,
    retention_days: 14,
    partial: false,
    detail_available: true,
    uncovered_channel_types: [],
    invalid_sample_count: 0,
    dimension_overflow_count: 0,
    dropped_metric_event_count: 0,
    dropped_failure_event_count: 0,
    dimension_hash_collision_count: 0,
    backfill: null,
    ...overrides,
  }
}

function observation(overrides: Partial<TrafficObservation> = {}): TrafficObservation {
  return {
    id: 41,
    window: { start: 1764684000, end: 1764687600 },
    generation: 3,
    source: 'newapi_live',
    source_commit: '16e54faa',
    requested_source: 'same_origin_read',
    received_at: 1764687700,
    state: 'Observed',
    late: false,
    conflicting: false,
    complete: false,
    suitability: 'AggregateOnly',
    metrics: metrics(),
    metadata: metadata(),
    reasons: ['NonAtomicAggregates', 'CoverageInsufficient'],
    ...overrides,
  }
}

function historyPage(overrides: Partial<TrafficHistoryPage> = {}): TrafficHistoryPage {
  return {
    items: [observation()],
    next: null,
    state: 'Observed',
    complete: false,
    suitability: 'AggregateOnly',
    ...overrides,
  }
}

function targetPage(overrides: Partial<TrafficTargetPage> = {}): TrafficTargetPage {
  return {
    items: [
      {
        target: 't1',
        instance: { id: '7', label: '主实例' },
        group: 'g-plus',
        requested_model: 'gpt-5',
      },
    ],
    next: null,
    ...overrides,
  }
}

const cursor: TrafficCursor = {
  scope: 'abc123',
  target: 't1',
  end: 1764687600,
  start: 1764684000,
  id: 41,
  ceiling: 900,
}

describe('流量历史 API 客户端', () => {
  it('目标列表只发同源 cookie 请求，limit 有界且不带范围声明', async () => {
    const { fetchImpl, calls } = recordingFetch(jsonResponse(targetPage()))
    await fetchTrafficTargets({}, { fetchImpl })

    expect(calls).toHaveLength(1)
    expect(calls[0]!.input).toBe(`${TRAFFIC_BASE}/targets?limit=${TARGETS_LIMIT}`)
    const headers = calls[0]!.init.headers as Record<string, string>
    expect(Object.keys(headers).map((key) => key.toLowerCase())).not.toContain('authorization')
    expect(headers.Accept).toBe('application/json')
    expect(calls[0]!.init.cache).toBe('no-store')
    expect(calls[0]!.init.credentials).toBe('same-origin')
    expect(calls[0]!.init.method).toBe('GET')
  })

  it('目标游标按服务端 JSON 原样 URL 编码回传', async () => {
    const { fetchImpl, calls } = recordingFetch(jsonResponse(targetPage({ next: { after: 't9' } })))
    await fetchTrafficTargets({ cursor: { after: 't9' } }, { fetchImpl })

    const url = calls[0]!.input
    expect(queryOf(url).get('limit')).toBe(String(TARGETS_LIMIT))
    expect(queryOf(url).get('cursor')).toBe('{"after":"t9"}')
    expect(url).toContain('cursor=%7B%22after%22%3A%22t9%22%7D')
  })

  it('历史请求只带目标、limit 和服务端游标；目标路径编码，游标逐字保留', async () => {
    const { fetchImpl, calls } = recordingFetch(jsonResponse(historyPage()))
    await fetchTrafficHistory('t1', { cursor }, { fetchImpl })
    await fetchTrafficHistory('t 1/α', {}, { fetchImpl })

    expect(calls).toHaveLength(2)
    const url = calls[0]!.input
    expect(url.startsWith(`${TRAFFIC_BASE}/targets/t1/history?`)).toBe(true)
    const params = queryOf(url)
    expect(params.get('limit')).toBe(String(HISTORY_LIMIT))
    expect(params.get('cursor')).toBe(
      '{"scope":"abc123","target":"t1","end":1764687600,"start":1764684000,"id":41,"ceiling":900}',
    )
    expect(url).toContain('cursor=%7B%22scope%22%3A%22abc123%22')
    expect(params.has('instance')).toBe(false)
    expect(params.has('endpoint')).toBe(false)
    expect(params.has('metrics')).toBe(false)
    expect(calls[1]!.input.startsWith(`${TRAFFIC_BASE}/targets/t%201%2F%CE%B1/history?`)).toBe(
      true,
    )
  })

  it('limit 必须在 1..50 的整数范围内，非法值不发请求', async () => {
    const { fetchImpl, calls } = recordingFetch(jsonResponse(historyPage()))
    for (const limit of [0, 51, -1, 1.5, Number.NaN]) {
      await expect(
        fetchTrafficHistory('t1', { limit }, { fetchImpl }),
      ).rejects.toMatchObject({ kind: 'invalid' })
      await expect(
        fetchTrafficTargets({ limit }, { fetchImpl }),
      ).rejects.toMatchObject({ kind: 'invalid' })
    }
    expect(calls).toHaveLength(0)
  })

  it('目标超长或游标超长在发出前就被拒绝', async () => {
    const { fetchImpl, calls } = recordingFetch(jsonResponse(historyPage()))
    await expect(
      fetchTrafficHistory('x'.repeat(129), {}, { fetchImpl }),
    ).rejects.toMatchObject({ kind: 'invalid' })
    await expect(
      fetchTrafficHistory('t1', { cursor: { ...cursor, scope: 's'.repeat(1025) } }, { fetchImpl }),
    ).rejects.toMatchObject({ kind: 'invalid' })
    expect(calls).toHaveLength(0)
  })

  it.each([
    [401, undefined, 'unauthorized'],
    [403, 'forbidden', 'forbidden'],
    [409, 'scope_changed', 'conflict'],
    [422, 'invalid_query', 'rejected'],
    [503, 'traffic_history_disabled', 'disabled'],
    [503, 'traffic_history_unavailable', 'unavailable'],
    [500, undefined, 'failed'],
  ] as const)('HTTP %i / %s 映射为 %s，不带服务端正文', async (status, code, kind) => {
    const response = code
      ? jsonResponse({ error: { code } }, status)
      : jsonResponse({ error: { message: '内部细节' } }, status)
    const { fetchImpl } = recordingFetch(response)

    await expect(fetchTrafficHistory('t1', {}, { fetchImpl })).rejects.toMatchObject({
      kind,
      status,
    })
  })

  it('后端 422 invalid_query 是被拒绝的续页，与本地校验失败（无状态码）和瞬时 503 分开', async () => {
    const { fetchImpl: rejectedFetch, calls } = recordingFetch(
      jsonResponse({ error: { code: 'invalid_query' } }, 422),
    )
    const rejected = await fetchTrafficTargets({ cursor: { after: 't9' } }, { fetchImpl: rejectedFetch }).catch(
      (error: unknown) => error,
    )
    expect(rejected).toMatchObject({ kind: 'rejected', status: 422, code: 'invalid_query' })
    expect(calls).toHaveLength(1)

    const historyRejected = await fetchTrafficHistory('t1', { cursor }, { fetchImpl: rejectedFetch }).catch(
      (error: unknown) => error,
    )
    expect(historyRejected).toMatchObject({ kind: 'rejected', status: 422 })

    // 本地校验失败：没有发请求，也没有状态码，不能被当成后端拒绝。
    const local = await fetchTrafficHistory('t1', { limit: 0 }, { fetchImpl: rejectedFetch }).catch(
      (error: unknown) => error,
    )
    expect(local).toMatchObject({ kind: 'invalid' })
    expect((local as { status?: number }).status).toBeUndefined()
    expect(calls).toHaveLength(2)

    const { fetchImpl: transientFetch } = recordingFetch(
      jsonResponse({ error: { code: 'traffic_history_unavailable' } }, 503),
    )
    await expect(fetchTrafficHistory('t1', { cursor }, { fetchImpl: transientFetch })).rejects.toMatchObject({
      kind: 'unavailable',
      status: 503,
    })
  })

  it('403 的稳定错误码可以被调用方读取，但不回显消息', async () => {
    const { fetchImpl } = recordingFetch(
      jsonResponse({ error: { code: 'forbidden', message: '内部角色细节' } }, 403),
    )
    await expect(fetchTrafficHistory('t1', {}, { fetchImpl })).rejects.toMatchObject({
      kind: 'forbidden',
      code: undefined,
    })
  })

  it('空正文、非 JSON、超限正文都算无效响应', async () => {
    for (const response of [
      textResponse('', 200),
      textResponse('not-json', 200),
      textResponse('x'.repeat(MAX_TRAFFIC_RESPONSE_BYTES + 1), 200),
    ]) {
      const { fetchImpl } = recordingFetch(response)
      await expect(fetchTrafficHistory('t1', {}, { fetchImpl })).rejects.toMatchObject({
        kind: 'invalid_response',
      })
    }
  })

  it('拒绝 complete=true、非 AggregateOnly、未知状态与缺字段的响应', async () => {
    const bases = [
      historyPage({ complete: true as unknown as false }),
      historyPage({ suitability: 'Combinable' as unknown as 'AggregateOnly' }),
      historyPage({ state: 'Healthy' as unknown as 'Observed' }),
      historyPage({ items: [observation({ complete: true as unknown as false })] }),
      historyPage({ items: [observation({ metrics: { attempts: 1 } as unknown as TrafficMetrics })] }),
      historyPage({ items: [observation({ metrics: metrics({ attempts: '1' as unknown as number }) })] }),
      historyPage({ items: [observation({ reasons: ['MadeUpReason' as unknown as 'NoSamples'] })] }),
    ]
    for (const body of bases) {
      const { fetchImpl } = recordingFetch(jsonResponse(body))
      await expect(fetchTrafficHistory('t1', {}, { fetchImpl })).rejects.toMatchObject({
        kind: 'invalid_response',
      })
    }
  })

  it('拒绝带额外字段的游标，以及指向其它目标的游标', async () => {
    const extra = { ...cursor, extra: 1 }
    const { fetchImpl: extraFetch } = recordingFetch(
      jsonResponse(historyPage({ next: extra as unknown as TrafficCursor })),
    )
    await expect(fetchTrafficHistory('t1', {}, { fetchImpl: extraFetch })).rejects.toMatchObject({
      kind: 'invalid_response',
    })

    const { fetchImpl: otherFetch } = recordingFetch(
      jsonResponse(historyPage({ next: { ...cursor, target: 't2' } })),
    )
    await expect(fetchTrafficHistory('t1', {}, { fetchImpl: otherFetch })).rejects.toMatchObject({
      kind: 'invalid_response',
    })
  })

  it('目标列表拒绝重复目标、越界实例与超长显示名', async () => {
    const duplicate = targetPage({
      items: [targetPage().items[0]!, targetPage().items[0]!],
    })
    for (const body of [
      duplicate,
      targetPage({
        items: [
          {
            target: 't1',
            instance: { id: 'not-a-number', label: '主实例' },
            group: 'g',
            requested_model: 'm',
          },
        ],
      }),
      targetPage({
        items: [
          {
            target: 't1',
            instance: { id: '7', label: 'x'.repeat(257) },
            group: 'g',
            requested_model: 'm',
          },
        ],
      }),
    ]) {
      const { fetchImpl } = recordingFetch(jsonResponse(body))
      await expect(fetchTrafficTargets({}, { fetchImpl })).rejects.toMatchObject({
        kind: 'invalid_response',
      })
    }
  })

  it('旧会话迟到的 401 不结束新会话，也不通知会话层', async () => {
    const onUnauthorized = vi.fn()
    const off = onSessionUnauthorized(onUnauthorized)
    let respond!: (response: Response) => void
    const fetchImpl = vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          respond = resolve
        }),
    ) as unknown as typeof fetch

    const pending = fetchTrafficHistory('t1', {}, { fetchImpl })
    const next = rotateSessionEpoch()
    respond(jsonResponse({ error: { code: 'session_expired' } }, 401))

    await expect(pending).rejects.toMatchObject({ kind: 'cancelled' })
    expect(onUnauthorized).not.toHaveBeenCalled()
    expect(sessionEpoch()).toBe(next)
    off()
  })

  it('当前会话的 401 仍走既有流程：通知一次并结束代际', async () => {
    const onUnauthorized = vi.fn()
    const off = onSessionUnauthorized(onUnauthorized)
    const before = sessionEpoch()
    const fetchImpl = vi.fn(async () =>
      jsonResponse({ error: { code: 'session_expired' } }, 401),
    ) as unknown as typeof fetch

    const pending = fetchTrafficHistory('t1', {}, { fetchImpl })
    await expect(pending).rejects.toMatchObject({
      kind: 'unauthorized',
      status: 401,
    })
    expect(onUnauthorized).toHaveBeenCalledTimes(1)
    expect(sessionEpoch()).toBe(before + 1)
    off()
  })
})
