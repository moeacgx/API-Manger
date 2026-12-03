import { describe, expect, it, vi } from 'vitest'
import { CatalogApiError } from './catalog'
import { DISCOVERY_BASE, importSource, type ImportRequest, type SourceReceipt } from './sources'

// 结构化导入客户端：路径、请求体和错误分类必须与契约一致。
function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function recorder(make: () => Response) {
  const calls: { url: string; init: RequestInit }[] = []
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ url: String(input), init: init ?? {} })
    return make()
  }) as unknown as typeof fetch
  return { fetchImpl, calls }
}

const request: ImportRequest = {
  operation_id: 'import_one',
  captured_at: '2026-12-01T00:00:00Z',
  status: 'success',
  items: [
    {
      stable_id: 'one',
      detail_url: 'https://fiction.example.test/pricing',
      record: { kind: 'administrator', name: '虚构站点', website_url: 'https://fiction.example.test' },
    },
  ],
}

function receipt(overrides: Partial<SourceReceipt> = {}): SourceReceipt {
  return {
    source_id: 'administrator_one',
    operation_id: 'import_one',
    status: 'success',
    captured_at: '2026-12-01T00:00:00Z',
    source_kind: 'administrator',
    permission: 'approved_export',
    permission_reference: 'grant-1',
    acquisition: 'administrator_import',
    snapshots: [{ site_id: 's1', snapshot_id: 'n1', review_required: false }],
    ...overrides,
  }
}

describe('结构化导入客户端', () => {
  it('POST /api/v1/discovery/sources/{id}/imports，请求体原样且不带凭据头', async () => {
    const { fetchImpl, calls } = recorder(() => json(receipt()))
    const result = await importSource('administrator_one', request, { fetchImpl })
    expect(calls).toHaveLength(1)
    expect(calls[0]!.url).toBe(`${DISCOVERY_BASE}/sources/administrator_one/imports`)
    expect(calls[0]!.init.method).toBe('POST')
    expect(JSON.parse(String(calls[0]!.init.body))).toEqual(request)
    const headers = calls[0]!.init.headers as Record<string, string>
    expect(Object.keys(headers).map((key) => key.toLowerCase())).not.toContain('authorization')
    expect(Object.keys(headers).map((key) => key.toLowerCase())).not.toContain('cookie')
    expect(result.status).toBe('success')
  })

  it('HTTP 200 + 非 success 回执按回执返回，不当作成功', async () => {
    const { fetchImpl } = recorder(() => json(receipt({ status: 'invalid_data', snapshots: [] })))
    const result = await importSource('administrator_one', request, { fetchImpl })
    expect(result.status).toBe('invalid_data')
    expect(result.snapshots).toEqual([])
  })

  it('409 是幂等冲突，只发一次请求并保留状态码', async () => {
    const { fetchImpl, calls } = recorder(() =>
      json({ error: { code: 'conflict', message: 'operation content differs' } }, 409),
    )
    const error = await importSource('administrator_one', request, { fetchImpl }).catch(
      (value: unknown) => value,
    )
    expect(error).toBeInstanceOf(CatalogApiError)
    expect((error as CatalogApiError).kind).toBe('conflict')
    expect((error as CatalogApiError).status).toBe(409)
    expect(calls).toHaveLength(1)
  })

  it('422 是确定性拒绝，不重试', async () => {
    const { fetchImpl, calls } = recorder(() => json({ error: { code: 'invalid' } }, 422))
    const error = await importSource('administrator_one', request, { fetchImpl }).catch(
      (value: unknown) => value,
    )
    expect((error as CatalogApiError).kind).toBe('invalid')
    expect(calls).toHaveLength(1)
  })

  it('网络失败只发一次，由调用方处理为未知结果', async () => {
    const fetchImpl = vi.fn(async () => {
      throw new TypeError('offline')
    }) as unknown as typeof fetch
    const error = await importSource('administrator_one', request, { fetchImpl }).catch(
      (value: unknown) => value,
    )
    expect((error as CatalogApiError).kind).toBe('network')
    expect(fetchImpl).toHaveBeenCalledTimes(1)
  })

  it('录制器确认路径编码了来源 ID', async () => {
    const { fetchImpl, calls } = recorder(() => json(receipt()))
    await importSource('source with space', request, { fetchImpl })
    expect(calls[0]!.url).toBe(`${DISCOVERY_BASE}/sources/source%20with%20space/imports`)
  })

  it('200 但正文不是 JSON：返回 invalid_response，不猜测回执', async () => {
    const fetchImpl = vi.fn(
      async () => new Response('not json', { status: 200 }),
    ) as unknown as typeof fetch
    const error = await importSource('administrator_one', request, { fetchImpl }).catch(
      (value: unknown) => value,
    )
    expect((error as CatalogApiError).kind).toBe('invalid_response')
    expect(fetchImpl).toHaveBeenCalledTimes(1)
  })

  it('200 的空正文原样交给状态机校验', async () => {
    const { fetchImpl } = recorder(() => json(null))
    const result = await importSource('administrator_one', request, { fetchImpl })
    expect(result).toBeNull()
  })

  it('200 但来源不一致时传输层不替调用方相信它', async () => {
    const { fetchImpl } = recorder(() => json({ ...receipt(), source_id: 'other_source' }))
    const result = await importSource('administrator_one', request, { fetchImpl })
    expect(result.source_id).toBe('other_source')
  })
})
