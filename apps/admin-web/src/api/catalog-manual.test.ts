import { describe, expect, it, vi } from 'vitest'
import { CATALOG_BASE } from './catalog'
import { createManual, manualCreatePath } from './catalog-manual'

// 手动新增客户端：路径只编码一次、严格三项 JSON、只认 201 与完整回执。用合成回执，不依赖在线后端。

const input = { expected_parent_version: 3, stable_key: 'vendor/model-v2', display_name: '对话模型' }

function receipt(overrides: Record<string, unknown> = {}) {
  return {
    kind: 'line',
    id: 'l9',
    parent_id: 'g1',
    parent_version: 3,
    stable_key: 'vendor/model-v2',
    display_name: '对话模型',
    version: 1,
    listed: false,
    ...overrides,
  }
}

function reply(body: unknown, status: number): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function recordingFetch(response: Response | (() => never)) {
  const calls: { input: string; init: RequestInit }[] = []
  const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ input: String(url), init: init ?? {} })
    if (typeof response === 'function') return response()
    return response.clone()
  }) as unknown as typeof fetch
  return { fetchImpl, calls }
}

describe('手动新增客户端：请求形状', () => {
  it('路径按父级类型选择，且只编码一次', () => {
    expect(manualCreatePath('group', 's 1/x')).toBe(`${CATALOG_BASE}/sites/s%201%2Fx/groups/manual`)
    expect(manualCreatePath('line', 'g%1')).toBe(`${CATALOG_BASE}/groups/g%251/lines/manual`)
  })

  it('POST 同源、严格三项字段、无授权头，请求体不超 4096 字节', async () => {
    const { fetchImpl, calls } = recordingFetch(reply(receipt(), 201))
    await createManual('line', 'g1', input, { fetchImpl })
    expect(calls).toHaveLength(1)
    expect(calls[0]!.input).toBe(`${CATALOG_BASE}/groups/g1/lines/manual`)
    expect(calls[0]!.init.method).toBe('POST')
    expect(calls[0]!.init.credentials).toBe('same-origin')
    const headers = calls[0]!.init.headers as Record<string, string>
    expect(Object.keys(headers).map((k) => k.toLowerCase())).not.toContain('authorization')
    expect(headers['Content-Type']).toBe('application/json')
    const raw = String(calls[0]!.init.body)
    expect(new TextEncoder().encode(raw).length).toBeLessThanOrEqual(4096)
    expect(Object.keys(JSON.parse(raw)).sort()).toEqual([
      'display_name',
      'expected_parent_version',
      'stable_key',
    ])
  })

  it('稳定键原样发送，名称按规则裁剪', async () => {
    const { fetchImpl, calls } = recordingFetch(
      reply(receipt({ stable_key: 'Vendor/Model V2' }), 201),
    )
    await createManual(
      'line',
      'g1',
      { ...input, stable_key: 'Vendor/Model V2', display_name: '  对话模型  ' },
      { fetchImpl },
    )
    expect(JSON.parse(String(calls[0]!.init.body))).toEqual({
      expected_parent_version: 3,
      stable_key: 'Vendor/Model V2',
      display_name: '对话模型',
    })
  })

  it('请求不合格时不发请求', async () => {
    const fetchImpl = vi.fn() as unknown as typeof fetch
    for (const bad of [
      { ...input, expected_parent_version: 0 },
      { ...input, stable_key: ' vendor' },
      { ...input, stable_key: '' },
      { ...input, display_name: '\t' },
    ]) {
      await expect(createManual('line', 'g1', bad, { fetchImpl })).rejects.toMatchObject({
        kind: 'invalid',
      })
    }
    await expect(createManual('line', '', input, { fetchImpl })).rejects.toMatchObject({
      kind: 'invalid',
    })
    expect(fetchImpl).not.toHaveBeenCalled()
  })
})

describe('手动新增客户端：回执与错误', () => {
  it('201 且回执全部对上才返回对象', async () => {
    const { fetchImpl } = recordingFetch(reply(receipt(), 201))
    await expect(createManual('line', 'g1', input, { fetchImpl })).resolves.toEqual(receipt())
  })

  it('200、202 等非 201 成功码不是合同回执', async () => {
    for (const status of [200, 202]) {
      const { fetchImpl } = recordingFetch(reply(receipt(), status))
      await expect(createManual('line', 'g1', input, { fetchImpl })).rejects.toMatchObject({
        kind: 'invalid_response',
      })
    }
  })

  it('201 回执身份、父级、版本、键、名称或状态不符时按结果未知处理', async () => {
    for (const patch of [
      { parent_id: 'g2' },
      { parent_version: 4 },
      { stable_key: 'other' },
      { display_name: '别名' },
      { version: 2 },
      { listed: true },
      { kind: 'group' },
      { extra: 1 },
    ]) {
      const { fetchImpl } = recordingFetch(reply(receipt(patch), 201))
      await expect(createManual('line', 'g1', input, { fetchImpl })).rejects.toMatchObject({
        kind: 'invalid_response',
      })
    }
  })

  it('201 正文不是 JSON 或为空时按 invalid_response', async () => {
    for (const text of ['', 'created']) {
      const { fetchImpl } = recordingFetch(new Response(text, { status: 201 }))
      await expect(createManual('line', 'g1', input, { fetchImpl })).rejects.toMatchObject({
        kind: 'invalid_response',
      })
    }
  })

  it.each([
    [403, 'forbidden'],
    [404, 'not_found'],
    [409, 'conflict'],
    [422, 'invalid'],
    [500, 'failed'],
    [503, 'failed'],
  ])('HTTP %i 映射为 %s，且不当作已创建', async (status, kind) => {
    const { fetchImpl } = recordingFetch(
      reply({ error: { code: 'x', message: '服务端说明' } }, status),
    )
    await expect(createManual('line', 'g1', input, { fetchImpl })).rejects.toMatchObject({ kind })
  })

  it('403 不回显服务端正文', async () => {
    const { fetchImpl } = recordingFetch(reply({ error: { code: 'forbidden', message: '内部细节' } }, 403))
    await expect(createManual('line', 'g1', input, { fetchImpl })).rejects.toMatchObject({
      kind: 'forbidden',
      message: 'forbidden',
    })
  })

  it('网络中断按 network 抛出，不自动重发', async () => {
    const { fetchImpl, calls } = recordingFetch((() => {
      throw new TypeError('failed')
    }) as () => never)
    await expect(createManual('line', 'g1', input, { fetchImpl })).rejects.toMatchObject({
      kind: 'network',
    })
    expect(calls).toHaveLength(1)
  })
})
