import { describe, expect, it, vi } from 'vitest'
import { CatalogApiError } from '@/api/catalog'
import type {
  DiscoverySource,
  FetchOperation,
  FetchState,
  SourceHistoryItem,
  SourceHistoryPage,
} from '@/api/sources'
import { useSources, type SourcesApi } from './useSources'

function source(over: Partial<DiscoverySource> = {}): DiscoverySource {
  return {
    id: 'approved_origin',
    kind: 'original_new_api',
    enabled: true,
    permission_configured: true,
    acquisition: 'server_fetch',
    refresh_available: true,
    icon_available: false,
    ...over,
  }
}

function op(state: FetchState, operationId = 'refresh_1'): FetchOperation {
  return {
    source_id: 'approved_origin',
    operation_id: operationId,
    state,
    failure_code: null,
    receipt: null,
    version: 1,
    started_at: '2026-12-07T01:00:00Z',
    finished_at: null,
  }
}

function entry(id: string): SourceHistoryItem {
  return {
    source_id: 'discovery:approved_origin',
    stable_id: `stable-${id}`,
    snapshot_id: id,
    url: 'https://origin.example/api/pricing',
    captured_at: '2026-12-01T00:00:00Z',
    review_required: false,
    raw_snapshot: { claimed_entry_url: null, fields: {}, projection: 'catalog.source.v1' },
  }
}

function historyPage(ids: string[], cursor: string | null, total = 3): SourceHistoryPage {
  return { items: ids.map(entry), total, limit: 10, cursor, watermark: 9 }
}

async function setup(sources: DiscoverySource[] = [source()]) {
  const api = {
    fetchDiscoverySources: vi.fn().mockResolvedValue({ providers: [], sources }),
    fetchReceipts: vi.fn().mockResolvedValue({ latest: null, last_success: null }),
    refreshSource: vi.fn(),
    fetchFetchOperation: vi.fn(),
    fetchSiteSources: vi.fn(),
  }
  let counter = 0
  const sourcesState = useSources({
    api: api as unknown as SourcesApi,
    newOperationId: () => `refresh_${++counter}`,
    autoLoad: false,
  })
  await sourcesState.loadCapabilities()
  return { api, sources: sourcesState }
}

describe('来源刷新能力', () => {
  it('只有服务端声明可用（已启用、许可已登记、refresh_available）才可刷新', async () => {
    const { sources } = await setup([
      source(),
      source({ id: 'off', enabled: false }),
      source({ id: 'nopermit', permission_configured: false }),
      source({ id: 'noserver', refresh_available: false }),
    ])
    expect(sources.canRefresh('approved_origin')).toBe(true)
    expect(sources.canRefresh('off')).toBe(false)
    expect(sources.canRefresh('nopermit')).toBe(false)
    expect(sources.canRefresh('noserver')).toBe(false)
    expect(sources.canRefresh('missing')).toBe(false)
  })

  it('服务端没有声明可刷新时不发请求，并说明原因', async () => {
    const { api, sources } = await setup([source({ refresh_available: false })])
    const result = await sources.refresh('approved_origin')
    expect(result.ok).toBe(false)
    expect(api.refreshSource).not.toHaveBeenCalled()
    expect(sources.refreshBlockReason('approved_origin')).toContain('没有声明')
  })
})

describe('固定路径刷新', () => {
  it('成功：只发一次 POST，终态后重新读取回执', async () => {
    const { api, sources } = await setup()
    api.refreshSource.mockResolvedValue(op('succeeded'))
    await sources.refresh('approved_origin')
    expect(api.refreshSource).toHaveBeenCalledTimes(1)
    expect(api.refreshSource.mock.calls[0]!.slice(0, 2)).toEqual(['approved_origin', 'refresh_1'])
    expect(sources.attempts.value.approved_origin!.phase).toBe('done')
    expect(api.fetchReceipts).toHaveBeenCalledWith('approved_origin', expect.anything())
  })

  it.each(['reserved', 'unknown', 'blocked_unknown'] as const)(
    '服务端状态 %s：结果未知，只能查询同一操作，不再 POST',
    async (state) => {
      const { api, sources } = await setup()
      api.refreshSource.mockResolvedValue(op(state))
      await sources.refresh('approved_origin')
      expect(sources.attempts.value.approved_origin!.phase).toBe('unknown')
      const again = await sources.refresh('approved_origin')
      expect(again.ok).toBe(false)
      expect(api.refreshSource).toHaveBeenCalledTimes(1)
    },
  )

  it('查询到终态后结束这次操作；再次刷新才使用新操作号', async () => {
    const { api, sources } = await setup()
    api.refreshSource.mockResolvedValue(op('unknown'))
    await sources.refresh('approved_origin')
    api.fetchFetchOperation.mockResolvedValue(op('succeeded'))
    await sources.checkOperation('approved_origin')
    expect(api.fetchFetchOperation.mock.calls[0]!.slice(0, 2)).toEqual(['approved_origin', 'refresh_1'])
    expect(sources.attempts.value.approved_origin!.phase).toBe('done')
    api.refreshSource.mockResolvedValue(op('succeeded', 'refresh_2'))
    await sources.refresh('approved_origin')
    expect(api.refreshSource.mock.calls[1]![1]).toBe('refresh_2')
  })

  it('网络失败：结果未知，不自动重发；查询失败仍保持未知', async () => {
    const { api, sources } = await setup()
    api.refreshSource.mockRejectedValue(new CatalogApiError('network'))
    await sources.refresh('approved_origin')
    expect(sources.attempts.value.approved_origin!.phase).toBe('unknown')
    api.fetchFetchOperation.mockRejectedValue(new CatalogApiError('timeout'))
    await sources.checkOperation('approved_origin')
    expect(sources.attempts.value.approved_origin!.phase).toBe('unknown')
    expect(api.refreshSource).toHaveBeenCalledTimes(1)
  })

  it('服务端没有这个操作记录：标为未记录，之后才允许换新号重发', async () => {
    const { api, sources } = await setup()
    api.refreshSource.mockRejectedValue(new CatalogApiError('network'))
    await sources.refresh('approved_origin')
    api.fetchFetchOperation.mockRejectedValue(new CatalogApiError('not_found', 404))
    await sources.checkOperation('approved_origin')
    expect(sources.attempts.value.approved_origin!.phase).toBe('not_recorded')
    api.refreshSource.mockResolvedValue(op('succeeded', 'refresh_2'))
    const result = await sources.refresh('approved_origin')
    expect(result.ok).toBe(true)
    expect(api.refreshSource.mock.calls[1]![1]).toBe('refresh_2')
  })

  it.each([
    ['forbidden', 403],
    ['unauthorized', 401],
    ['invalid', 400],
    ['conflict', 409],
  ] as const)('%s 是明确拒绝，不当作结果未知', async (kind, status) => {
    const { api, sources } = await setup()
    api.refreshSource.mockRejectedValue(new CatalogApiError(kind, status))
    await sources.refresh('approved_origin')
    expect(sources.attempts.value.approved_origin!.phase).toBe('rejected')
  })

  it('发送中重复触发只发一个请求', async () => {
    const { api, sources } = await setup()
    let release: (value: FetchOperation) => void = () => {}
    api.refreshSource.mockReturnValue(new Promise<FetchOperation>((resolve) => (release = resolve)))
    const first = sources.refresh('approved_origin')
    const second = await sources.refresh('approved_origin')
    expect(second.ok).toBe(false)
    release(op('succeeded'))
    await first
    expect(api.refreshSource).toHaveBeenCalledTimes(1)
  })

  it('服务端终态（被限流、缺许可、已禁用）原样显示，不当作成功', async () => {
    const { api, sources } = await setup()
    api.refreshSource.mockResolvedValue({ ...op('rate_limited'), failure_code: 'rate_limited' })
    await sources.refresh('approved_origin')
    const attempt = sources.attempts.value.approved_origin!
    expect(attempt.phase).toBe('done')
    expect(attempt.state).toBe('rate_limited')
  })
})

describe('来源历史分页', () => {
  it('按游标翻页并追加；游标为 null 后不再请求', async () => {
    const { api, sources } = await setup()
    api.fetchSiteSources.mockResolvedValueOnce(historyPage(['a', 'b'], '9-4'))
    await sources.loadHistory('s1')
    expect(sources.history.value.items.map((item) => item.snapshot_id)).toEqual(['a', 'b'])
    api.fetchSiteSources.mockResolvedValueOnce(historyPage(['c'], null))
    await sources.loadMoreHistory()
    expect(api.fetchSiteSources.mock.calls[1]![1]).toMatchObject({ cursor: '9-4' })
    expect(sources.history.value.items).toHaveLength(3)
    await sources.loadMoreHistory()
    expect(api.fetchSiteSources).toHaveBeenCalledTimes(2)
  })

  it('切换站点后晚到的旧响应被丢弃', async () => {
    const { api, sources } = await setup()
    let release: (value: SourceHistoryPage) => void = () => {}
    api.fetchSiteSources.mockReturnValueOnce(new Promise<SourceHistoryPage>((resolve) => (release = resolve)))
    const stale = sources.loadHistory('s1')
    api.fetchSiteSources.mockResolvedValueOnce(historyPage(['n1'], null, 1))
    await sources.loadHistory('s2')
    release(historyPage(['old'], null, 1))
    await stale
    expect(sources.history.value.siteId).toBe('s2')
    expect(sources.history.value.items.map((item) => item.snapshot_id)).toEqual(['n1'])
  })

  it('读取失败保留原因，可重试', async () => {
    const { api, sources } = await setup()
    api.fetchSiteSources.mockRejectedValueOnce(new CatalogApiError('network'))
    await sources.loadHistory('s1')
    expect(sources.history.value.phase).toBe('error')
    api.fetchSiteSources.mockResolvedValueOnce(historyPage(['a'], null, 1))
    await sources.loadHistory('s1')
    expect(sources.history.value.phase).toBe('ready')
  })
})
