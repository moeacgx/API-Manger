import { describe, expect, it, vi } from 'vitest'
import { CATALOG_BASE, CatalogApiError } from './catalog'
import {
  DISCOVERY_BASE,
  fetchDiscoverySources,
  fetchFetchOperation,
  fetchReceipts,
  fetchSiteSources,
  isUsableOperationId,
  refreshSource,
  siteIconUrl,
} from './sources'

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
}

function recorder(make: () => Response) {
  const calls: { url: string; init: RequestInit }[] = []
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ url: String(input), init: init ?? {} })
    return make()
  }) as unknown as typeof fetch
  return { fetchImpl, calls }
}

const operation = {
  source_id: 'approved_origin',
  operation_id: 'refresh_20261207_01',
  state: 'unknown',
  failure_code: null,
  receipt: null,
  version: 2,
  started_at: '2026-12-07T01:00:00Z',
  finished_at: null,
}

describe('来源与发现客户端', () => {
  it('能力清单走 /api/v1/discovery，不是 /catalog', async () => {
    const { fetchImpl, calls } = recorder(() => json({ providers: [], sources: [] }))
    await fetchDiscoverySources({ fetchImpl })
    expect(calls[0]!.url).toBe(`${DISCOVERY_BASE}/sources`)
    expect(calls[0]!.init.method).toBe('GET')
  })

  it('回执：最新与上次成功分开返回，尚无记录时为 null', async () => {
    const { fetchImpl, calls } = recorder(() => json({ latest: null, last_success: null }))
    const result = await fetchReceipts('approved_origin', { fetchImpl })
    expect(calls[0]!.url).toBe(`${DISCOVERY_BASE}/sources/approved_origin/receipts`)
    expect(result.latest).toBeNull()
    expect(result.last_success).toBeNull()
  })

  it('刷新：POST 只含 operation_id，不带地址、路径、权限或请求头声明', async () => {
    const { fetchImpl, calls } = recorder(() => json(operation))
    const result = await refreshSource('approved_origin', 'refresh_20261207_01', { fetchImpl })
    expect(calls[0]!.url).toBe(`${DISCOVERY_BASE}/sources/approved_origin/refresh`)
    expect(calls[0]!.init.method).toBe('POST')
    expect(JSON.parse(String(calls[0]!.init.body))).toEqual({ operation_id: 'refresh_20261207_01' })
    expect(result.state).toBe('unknown')
  })

  it.each(['', 'Refresh_1', '1refresh', 'has space', 'a'.repeat(65), 'refresh-1'])(
    '无效操作号 %j 不发请求',
    async (id) => {
      expect(isUsableOperationId(id)).toBe(false)
      const { fetchImpl, calls } = recorder(() => json(operation))
      const error = await refreshSource('approved_origin', id, { fetchImpl }).catch((r: unknown) => r)
      expect((error as CatalogApiError).kind).toBe('invalid')
      expect(calls).toHaveLength(0)
    },
  )

  it('结果未知只查专用操作：GET operations，不再 POST 刷新', async () => {
    const { fetchImpl, calls } = recorder(() => json(operation))
    await fetchFetchOperation('approved_origin', 'refresh_20261207_01', { fetchImpl })
    expect(calls).toHaveLength(1)
    expect(calls[0]!.init.method).toBe('GET')
    expect(calls[0]!.url).toBe(
      `${DISCOVERY_BASE}/sources/approved_origin/operations/refresh_20261207_01`,
    )
  })

  it('刷新遇到网络失败只发一次，由调用方显示结果未知', async () => {
    const fetchImpl = vi.fn(async () => {
      throw new TypeError('offline')
    }) as unknown as typeof fetch
    const error = await refreshSource('approved_origin', 'refresh_20261207_01', { fetchImpl }).catch(
      (r: unknown) => r,
    )
    expect((error as CatalogApiError).kind).toBe('network')
    expect(fetchImpl).toHaveBeenCalledTimes(1)
  })

  it('站点来源分页：游标原样带上，每页最多 10 条', async () => {
    const { fetchImpl, calls } = recorder(() =>
      json({ items: [], total: 0, limit: 10, cursor: null, watermark: 0 }),
    )
    await fetchSiteSources('s1', {}, { fetchImpl })
    await fetchSiteSources('s1', { source_id: 'discovery:a', cursor: '9-4', limit: 50 }, { fetchImpl })
    expect(calls[0]!.url).toBe(`${CATALOG_BASE}/sites/s1/sources?limit=10`)
    const params = new URL(calls[1]!.url, 'http://localhost').searchParams
    expect(params.get('source_id')).toBe('discovery:a')
    expect(params.get('cursor')).toBe('9-4')
    expect(params.get('limit')).toBe('10')
  })

  it('图标地址是同源静态路径，由浏览器按会话取；站名首字回退由界面负责', () => {
    expect(siteIconUrl('s 1')).toBe(`${CATALOG_BASE}/sites/s%201/icon`)
  })
})

describe('固定刷新回执只接受本次来源与操作', () => {
  const receipt = {
    source_id: 'approved_origin',
    operation_id: 'refresh_20261207_01',
    status: 'success',
    captured_at: '2026-12-07T01:00:05Z',
    source_kind: 'original_new_api',
    permission: 'approved_export',
    permission_reference: 'grant-1',
    acquisition: 'server_fetch',
    snapshots: [{ site_id: 's1', snapshot_id: 'n1', review_required: false }],
  }
  const succeeded = {
    ...operation,
    state: 'succeeded',
    version: 3,
    finished_at: '2026-12-07T01:00:05Z',
    receipt,
  }

  async function errorFor(make: () => Response, method: 'POST' | 'GET' = 'POST') {
    const { fetchImpl } = recorder(make)
    const call = method === 'POST' ? refreshSource : fetchFetchOperation
    return call('approved_origin', 'refresh_20261207_01', { fetchImpl }).catch(
      (value: unknown) => value,
    )
  }

  it('接受与本次来源、操作绑定，且状态、版本、回执都合规的成功操作', async () => {
    const { fetchImpl } = recorder(() => json(succeeded))
    const result = await refreshSource('approved_origin', 'refresh_20261207_01', { fetchImpl })
    expect(result.state).toBe('succeeded')
    expect(result.receipt?.operation_id).toBe('refresh_20261207_01')
  })

  it.each([
    ['来源串线', { ...succeeded, source_id: 'other_source' }],
    ['操作串线', { ...succeeded, operation_id: 'refresh_other' }],
    ['成功但没有回执', { ...succeeded, receipt: null }],
    ['成功但回执属于别的操作', { ...succeeded, receipt: { ...receipt, operation_id: 'refresh_other' } }],
    ['成功但回执属于别的来源', { ...succeeded, receipt: { ...receipt, source_id: 'other_source' } }],
    ['成功但回执是管理员导入', { ...succeeded, receipt: { ...receipt, acquisition: 'administrator_import' } }],
    ['成功但回执不是原站类型', { ...succeeded, receipt: { ...receipt, source_kind: 'administrator' } }],
    ['成功但带有失败码', { ...succeeded, failure_code: 'network' }],
    ['未知状态', { ...operation, state: 'done' }],
    ['保留状态带了结束时间', { ...operation, state: 'reserved', finished_at: '2026-12-07T01:00:05Z' }],
    ['blocked_unknown 缺少结束时间', { ...operation, state: 'blocked_unknown', failure_code: 'unknown' }],
    ['版本为零', { ...operation, version: 0 }],
    ['版本为负', { ...operation, version: -1 }],
    ['版本不是整数', { ...operation, version: 1.5 }],
    ['版本不是数字', { ...operation, version: '2' }],
    ['版本超出安全整数', { ...operation, version: Number.MAX_SAFE_INTEGER + 1 }],
    ['失败码无界', { ...operation, state: 'failed', failure_code: 'x'.repeat(33), finished_at: '2026-12-07T01:00:05Z' }],
    ['开始时间非法', { ...operation, started_at: 'yesterday' }],
    ['失败却带成功回执', { ...operation, state: 'failed', failure_code: 'network', finished_at: '2026-12-07T01:00:05Z', receipt }],
  ])('POST %s：拒绝为脱敏 invalid_response', async (_label, body) => {
    const error = await errorFor(() => json(body))
    expect(error).toBeInstanceOf(CatalogApiError)
    expect((error as CatalogApiError).kind).toBe('invalid_response')
  })

  it.each([null, [], 'operation'])('POST 非对象 %j：拒绝', async (body) => {
    const error = await errorFor(() => json(body))
    expect((error as CatalogApiError).kind).toBe('invalid_response')
  })

  it('POST 的 202 空正文：拒绝为 invalid_response，不猜操作', async () => {
    const error = await errorFor(() => new Response('', { status: 202 }))
    expect((error as CatalogApiError).kind).toBe('invalid_response')
  })

  it.each([201, 202])(
    'POST %i 带与成功完全相同的合法 JSON：拒绝为脱敏 invalid_response，且不重发写请求',
    async (status) => {
      const { fetchImpl, calls } = recorder(() => json(succeeded, status))
      const outcome = await refreshSource('approved_origin', 'refresh_20261207_01', {
        fetchImpl,
      }).then(
        (value) => ({ ok: true as const, value }),
        (error: unknown) => ({ ok: false as const, error }),
      )
      expect(outcome.ok).toBe(false)
      expect(outcome.ok ? null : outcome.error).toBeInstanceOf(CatalogApiError)
      const error = outcome.ok ? null : (outcome.error as CatalogApiError)
      expect(error?.kind).toBe('invalid_response')
      expect(error?.message).not.toContain('succeeded')
      expect(error?.message).not.toContain('receipt')
      // 只发一次写请求，不因状态码不符而重发。
      expect(calls).toHaveLength(1)
      expect(calls[0]!.init.method).toBe('POST')
    },
  )

  it.each([201, 202])(
    'GET %i 带与成功完全相同的合法 JSON：拒绝为脱敏 invalid_response，只查一次同一操作',
    async (status) => {
      const { fetchImpl, calls } = recorder(() => json(succeeded, status))
      const outcome = await fetchFetchOperation('approved_origin', 'refresh_20261207_01', {
        fetchImpl,
      }).then(
        (value) => ({ ok: true as const, value }),
        (error: unknown) => ({ ok: false as const, error }),
      )
      expect(outcome.ok).toBe(false)
      const error = outcome.ok ? null : (outcome.error as CatalogApiError)
      expect(error).toBeInstanceOf(CatalogApiError)
      expect(error?.kind).toBe('invalid_response')
      expect(calls).toHaveLength(1)
      expect(calls[0]!.url).toContain('/operations/refresh_20261207_01')
      expect(calls[0]!.init.method ?? 'GET').toBe('GET')
    },
  )

  it('错误信息不包含响应原文或未核验字段', async () => {
    const error = await errorFor(() =>
      json({ ...succeeded, source_id: 'other_source', marker: 'SECRET_MARKER' }),
    )
    expect((error as CatalogApiError).message).not.toContain('SECRET_MARKER')
    expect((error as CatalogApiError).message).not.toContain('other_source')
  })

  it('外层次态仍是 unknown、内层已有同键成功回执：保留未知，不升级为成功', async () => {
    const { fetchImpl } = recorder(() => json({ ...operation, receipt }))
    const result = await refreshSource('approved_origin', 'refresh_20261207_01', { fetchImpl })
    expect(result.state).toBe('unknown')
    expect(result.receipt?.status).toBe('success')
  })

  it('blocked_unknown 有结束时间：仍按未知状态返回', async () => {
    const { fetchImpl } = recorder(() =>
      json({
        ...operation,
        state: 'blocked_unknown',
        failure_code: 'unknown',
        version: 2,
        finished_at: '2026-12-07T01:00:05Z',
      }),
    )
    const result = await refreshSource('approved_origin', 'refresh_20261207_01', { fetchImpl })
    expect(result.state).toBe('blocked_unknown')
  })

  it.each([
    ['来源串线', { ...succeeded, source_id: 'other_source' }],
    ['操作串线', { ...succeeded, operation_id: 'refresh_other' }],
    ['成功但没有回执', { ...succeeded, receipt: null }],
    ['未知状态', { ...operation, state: 'pending' }],
  ])('GET %s：拒绝为 invalid_response，不发第二个请求', async (_label, body) => {
    const { fetchImpl, calls } = recorder(() => json(body))
    const error = await fetchFetchOperation('approved_origin', 'refresh_20261207_01', {
      fetchImpl,
    }).catch((value: unknown) => value)
    expect((error as CatalogApiError).kind).toBe('invalid_response')
    expect(calls).toHaveLength(1)
    expect(calls[0]!.init.method).toBe('GET')
  })

  it('GET 无效操作号：不发请求', async () => {
    const { fetchImpl, calls } = recorder(() => json(operation))
    const error = await fetchFetchOperation('approved_origin', 'Bad', { fetchImpl }).catch(
      (value: unknown) => value,
    )
    expect((error as CatalogApiError).kind).toBe('invalid')
    expect(calls).toHaveLength(0)
  })

  it('GET 合法成功操作：接受并保留同身份回执', async () => {
    const { fetchImpl } = recorder(() => json(succeeded))
    const result = await fetchFetchOperation('approved_origin', 'refresh_20261207_01', { fetchImpl })
    expect(result.state).toBe('succeeded')
    expect(result.receipt?.source_id).toBe('approved_origin')
  })
})
