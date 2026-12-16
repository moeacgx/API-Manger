import { describe, expect, it, vi } from 'vitest'
import { CATALOG_BASE } from './catalog'
import {
  SiteConnectionApiError,
  buildConnectionDraft,
  normalizeConnectionAddress,
  fetchSiteConnection,
  saveSiteConnection,
  siteConnectionPath,
  testSiteConnection,
  type SiteConnection,
} from './site-api-connection'

// 站点 API 连接客户端：只认合同里的状态码、业务码与回执形状。
// 全部使用合成回执与替身 fetch，不连接真实后端或上游。

function connection(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    site_id: 's1',
    version: 3,
    platform: 'sub2api',
    availability: 'available',
    methods: [{ kind: 'account', account_field: 'username' }],
    connection: {
      api_base_url: 'https://api.example.org',
      method: 'account',
      verified_at: '2026-12-06T00:00:00Z',
    },
    ...overrides,
  }
}

function testReceipt(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    site_id: 's1',
    version: 3,
    api_base_url: 'https://api.example.org',
    method: 'account',
    proof: 'proof-token-1',
    expires_at: '2026-12-06T00:10:00Z',
    ...overrides,
  }
}

const draft = {
  expected_version: 3,
  api_base_url: 'https://api.example.org',
  method: 'account' as const,
  account: 'admin',
  secret: 'synthetic-secret',
}

function reply(body: unknown, status: number): Response {
  // 204 必须没有正文；null 表示空响应体。
  return new Response(body === null ? null : JSON.stringify(body), {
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

describe('站点连接客户端：路径与请求形状', () => {
  it('路径只编码站点 ID 一次，并使用精确的 api-connection 段', () => {
    expect(siteConnectionPath('s 1/x')).toBe(
      `${CATALOG_BASE}/sites/s%201%2Fx/api-connection`,
    )
    expect(siteConnectionPath('s%1')).toBe(`${CATALOG_BASE}/sites/s%251/api-connection`)
  })

  it('GET 同源、无授权头、不带请求体', async () => {
    const { fetchImpl, calls } = recordingFetch(reply(connection(), 200))
    await fetchSiteConnection('s1', { fetchImpl })

    expect(calls).toHaveLength(1)
    expect(calls[0]!.input).toBe(`${CATALOG_BASE}/sites/s1/api-connection`)
    expect(calls[0]!.init.method).toBe('GET')
    expect(calls[0]!.init.credentials).toBe('same-origin')
    expect(calls[0]!.init.cache).toBe('no-store')
    expect(calls[0]!.init.body).toBeUndefined()
    const headers = calls[0]!.init.headers as Record<string, string>
    expect(Object.keys(headers).map((key) => key.toLowerCase())).not.toContain('authorization')
    expect(Object.keys(headers).map((key) => key.toLowerCase())).not.toContain('cookie')
  })

  it('测试与保存只发送合同字段，保存额外带证明', async () => {
    const testCall = recordingFetch(reply(testReceipt(), 200))
    await testSiteConnection('s1', draft, { fetchImpl: testCall.fetchImpl })
    expect(testCall.calls[0]!.input).toBe(`${CATALOG_BASE}/sites/s1/api-connection/test`)
    expect(testCall.calls[0]!.init.method).toBe('POST')
    expect(JSON.parse(String(testCall.calls[0]!.init.body))).toEqual({
      account_id: null,
      expected_version: 3,
      api_base_url: 'https://api.example.org',
      method: 'account',
      account: 'admin',
      secret: 'synthetic-secret',
    })

    const saveCall = recordingFetch(reply(connection({ version: 4 }), 200))
    await saveSiteConnection('s1', { ...draft, proof: 'proof-token-1' }, { fetchImpl: saveCall.fetchImpl })
    expect(saveCall.calls[0]!.input).toBe(`${CATALOG_BASE}/sites/s1/api-connection`)
    expect(saveCall.calls[0]!.init.method).toBe('PUT')
    expect(Object.keys(JSON.parse(String(saveCall.calls[0]!.init.body))).sort()).toEqual([
      'account',
      'account_id',
      'api_base_url',
      'expected_version',
      'method',
      'proof',
      'secret',
    ])
  })

  it('不合规的草稿不发请求，也不用服务端来做客户端校验', async () => {
    const fetchImpl = vi.fn() as unknown as typeof fetch
    const bad = [
      { ...draft, api_base_url: 'http://api.example.org' },
      { ...draft, api_base_url: 'https://user:pass@api.example.org' },
      { ...draft, api_base_url: 'https://api.example.org/?x=1' },
      { ...draft, api_base_url: '' },
      { ...draft, expected_version: -1 },
      { ...draft, expected_version: 1.5 },
      { ...draft, method: 'magic' },
      { ...draft, secret: '' },
      { ...draft, secret: 'x'.repeat(4097) },
    ]
    for (const input of bad) {
      await expect(
        // @ts-expect-error 故意传入不合规字段，运行时必须拒绝
        testSiteConnection('s1', input, { fetchImpl }),
      ).rejects.toMatchObject({ kind: 'invalid_input' })
    }
    await expect(testSiteConnection('', draft, { fetchImpl })).rejects.toMatchObject({
      kind: 'invalid_input',
    })
    expect(fetchImpl).not.toHaveBeenCalled()
  })
})

describe('站点连接客户端：GET 回执', () => {
  it('回执站得住时返回对象，未保存连接是 version 0 + connection null', async () => {
    const { fetchImpl } = recordingFetch(reply(connection({ version: 0, connection: null }), 200))
    await expect(fetchSiteConnection('s1', { fetchImpl })).resolves.toMatchObject({
      site_id: 's1',
      version: 0,
      availability: 'available',
      connection: null,
    })
  })

  it.each([
    { site_id: 's2' },
    { version: -1 },
    { version: 1.5 },
    { availability: 'ready' },
    { platform: 'magic' },
    { methods: [{ kind: 'magic', account_field: null }] },
    { methods: [{ kind: 'account', account_field: 'email' }] },
    { connection: { api_base_url: '', method: 'account', verified_at: 'x' } },
    { connection: { api_base_url: 1, method: 'account', verified_at: 'x' } },
    { connection: { api_base_url: 'https://a', method: 'magic', verified_at: 'x' } },
    { connection: { api_base_url: 'https://a', method: 'account', verified_at: '' } },
  ])('回执字段不符合合同时按 invalid_response：%o', async (patch) => {
    const { fetchImpl } = recordingFetch(reply(connection(patch), 200))
    await expect(fetchSiteConnection('s1', { fetchImpl })).rejects.toMatchObject({
      kind: 'invalid_response',
    })
  })

  it('非 200 成功码不算读取成功', async () => {
    for (const status of [201, 204]) {
      const { fetchImpl } = recordingFetch(reply(null, status))
      await expect(fetchSiteConnection('s1', { fetchImpl })).rejects.toMatchObject({
        kind: 'invalid_response',
      })
    }
  })
})

describe('站点连接客户端：测试回执', () => {
  it.each(['https://other.example.org', 'https://api.example.org/v2'])('拒绝更换 origin 或路径的测试地址：%s', async (address) => {
    const { fetchImpl } = recordingFetch(reply(testReceipt({ api_base_url: address }), 200))
    await expect(testSiteConnection('s1', draft, { fetchImpl })).rejects.toMatchObject({
      kind: 'invalid_response',
    })
  })

  it('允许主机大小写、默认端口和尾斜杠归一化', async () => {
    const { fetchImpl } = recordingFetch(reply(testReceipt({ api_base_url: 'https://api.example.org/v1' }), 200))
    await expect(testSiteConnection('s1', { ...draft, api_base_url: 'HTTPS://API.Example.org:443/v1/' }, { fetchImpl }))
      .resolves.toMatchObject({ api_base_url: 'https://api.example.org/v1' })
  })
  it('200 且站点、方式、版本、地址与证明齐全才接受', async () => {
    const { fetchImpl } = recordingFetch(reply(testReceipt(), 200))
    await expect(testSiteConnection('s1', draft, { fetchImpl })).resolves.toMatchObject({
      site_id: 's1',
      method: 'account',
      version: 3,
      proof: 'proof-token-1',
    })
  })

  it.each([
    { site_id: 's2' },
    { method: 'key' },
    { version: 4 },
    { version: 1.5 },
    { api_base_url: 'http://api.example.org' },
    { api_base_url: '' },
    { proof: '' },
    { proof: 1 },
    { expires_at: '' },
    { expires_at: 'not-a-date' },
  ])('测试回执不符合合同时按 invalid_response：%o', async (patch) => {
    const { fetchImpl } = recordingFetch(reply(testReceipt(patch), 200))
    await expect(testSiteConnection('s1', draft, { fetchImpl })).rejects.toMatchObject({
      kind: 'invalid_response',
    })
  })

  it('201 不是测试合同里的成功码', async () => {
    const { fetchImpl } = recordingFetch(reply(testReceipt(), 201))
    await expect(testSiteConnection('s1', draft, { fetchImpl })).rejects.toMatchObject({
      kind: 'invalid_response',
    })
  })
})

describe('站点连接客户端：后端输入边界', () => {
  it.each([
    'https://127.0.0.1', 'https://127.1', 'https://[::1]', 'https://localhost',
    'https://node.internal', 'https://node.invalid', 'https://node.local',
    'https://node.test', 'https://node.example', 'https://node.onion', 'https://node.localhost',
    'https://api.example.org:444', 'https://@api.example.org',
    'https://api.example.org/v1//', 'https://api.example.org//v1',
    'https://api.example.org/a/../v1', 'https://api.example.org/a/./v1',
    'https://api.example.org/%61', 'https://api.example.org/中文',
    'https://api.example.org/v1\\models', 'https://api.example.org/v1\n',
    ' https://api.example.org', 'https://api.example.org?', 'https://api.example.org#',
    'https://api.example.org./v1', 'https://-node.example.org',
    `https://${'a'.repeat(64)}.example.org`,
  ])('拒绝后端不接受的地址：%s', (address) => {
    expect(normalizeConnectionAddress(address).ok).toBe(false)
  })

  it('地址按 UTF-8 的 300 字节限制，并检查归一化后长度', () => {
    expect(normalizeConnectionAddress(`https://api.example.org/${'a'.repeat(276)}`).ok).toBe(true)
    expect(normalizeConnectionAddress(`https://api.example.org/${'a'.repeat(277)}`).ok).toBe(false)
    expect(normalizeConnectionAddress(`https://${'é'.repeat(30)}.org/${'a'.repeat(232)}`).ok).toBe(false)
  })

  it.each([
    { secret: '密'.repeat(683) }, { secret: 'x'.repeat(2049) },
    { secret: 'x\u0085y' }, { secret: 'x\ny' },
    { account: '账'.repeat(85) }, { account: 'a'.repeat(255) },
    { account: ' admin' }, { account: 'admin ' }, { account: 'ad\u007fmin' },
    { account: null }, { expected_version: Number.MAX_SAFE_INTEGER },
    { method: 'authorized' as const, account: '01' },
    { method: 'authorized' as const, account: '+1' },
    { method: 'authorized' as const, account: '0' },
    { method: 'authorized' as const, account: '9223372036854775808' },
    { method: 'key' as const, account: null, secret: 'key with space' },
    { method: 'key' as const, account: null, secret: '密钥' },
    { method: 'key' as const, account: 'admin' },
  ])('凭据与账号遵循后端字节、控制字符与方式限制：%o', (patch) => {
    expect(() => buildConnectionDraft({ ...draft, ...patch })).toThrow(SiteConnectionApiError)
  })

  it.each([
    { secret: '密'.repeat(682) + 'ab', account: '账'.repeat(84) + 'ab' },
    { secret: '\uFEFF', account: '\uFEFF' },
    { method: 'authorized' as const, account: '9223372036854775807' },
    { method: 'key' as const, account: null, secret: '!visible~' },
  ])('边界内草稿保持原始账号与凭据：%o', (patch) => {
    expect(buildConnectionDraft({ ...draft, ...patch })).toMatchObject(patch)
  })
})

describe('站点连接客户端：保存回执', () => {
  const tested = {
    api_base_url: 'https://api.example.org',
    method: 'account' as const,
    expected_version: 3,
  }

  it('保存成功严格比较站点、方式、地址与旧版本加一', async () => {
    const { fetchImpl } = recordingFetch(
      reply(
        connection({
          version: 4,
          connection: {
            api_base_url: 'https://api.example.org',
            method: 'account',
            verified_at: '2026-12-06T00:00:00Z',
          },
        }),
        200,
      ),
    )
    await expect(
      saveSiteConnection('s1', { ...draft, proof: 'proof-token-1' }, { fetchImpl }),
    ).resolves.toMatchObject({ site_id: 's1', version: 4 })
  })

  it.each([
    { site_id: 's2' },
    { version: 3 },
    { version: 5 },
    { version: 4.5 },
    { connection: null },
    {
      connection: { api_base_url: 'https://other.example.org', method: 'account', verified_at: 'x' },
    },
    {
      connection: { api_base_url: 'https://api.example.org', method: 'key', verified_at: 'x' },
    },
  ])('保存回执与请求对不上时按 invalid_response：%o', async (patch) => {
    const base = connection({
      version: 4,
      connection: {
        api_base_url: 'https://api.example.org',
        method: 'account',
        verified_at: '2026-12-06T00:00:00Z',
      },
    })
    const { fetchImpl } = recordingFetch(reply({ ...base, ...patch }, 200))
    await expect(
      saveSiteConnection('s1', { ...draft, proof: 'proof-token-1' }, { fetchImpl }),
    ).rejects.toMatchObject({ kind: 'invalid_response' })
  })

  it('没有证明时不发请求', async () => {
    const fetchImpl = vi.fn() as unknown as typeof fetch
    await expect(
      saveSiteConnection('s1', { ...draft, proof: '' }, { fetchImpl }),
    ).rejects.toMatchObject({ kind: 'invalid_input' })
    expect(fetchImpl).not.toHaveBeenCalled()
  })
})

describe('站点连接客户端：错误码与状态映射', () => {
  it.each([
    ['version_conflict', 409, 'version_conflict'],
    ['test_required', 409, 'test_required'],
    ['upstream_verification_required', 422, 'upstream_verification_required'],
    ['credential_rejected', 422, 'credential_rejected'],
    ['connection_unverified', 422, 'connection_unverified'],
  ])('409/422 只认合同业务码 %s', async (code, status, kind) => {
    const { fetchImpl } = recordingFetch(reply({ error: { code, message: '服务端内部细节' } }, status))
    await expect(testSiteConnection('s1', draft, { fetchImpl })).rejects.toMatchObject({ kind })
  })

  it.each([
    [400, 'invalid_input'],
    [401, 'unauthorized'],
    [403, 'forbidden'],
    [404, 'not_found'],
    [409, 'version_conflict'],
    [422, 'failed'],
    [503, 'connection_unavailable'],
    [500, 'failed'],
  ])('HTTP %i 缺省业务码时映射为 %s', async (status, kind) => {
    const { fetchImpl } = recordingFetch(reply({}, status))
    await expect(fetchSiteConnection('s1', { fetchImpl })).rejects.toMatchObject({ kind })
  })

  it('未知业务码不回显服务端原文，也不当作合同错误', async () => {
    const { fetchImpl } = recordingFetch(
      reply({ error: { code: 'internal_detail', message: '上游原文 secret-echo' } }, 422),
    )
    const error = await fetchSiteConnection('s1', { fetchImpl }).catch((caught) => caught)
    expect(error).toBeInstanceOf(SiteConnectionApiError)
    expect(error).toMatchObject({ kind: 'failed', status: 422 })
    expect(String(error.message)).not.toContain('secret-echo')
    expect(String(error.message)).not.toContain('上游原文')
  })

  it('业务码不是字符串时不当作合同错误', async () => {
    const { fetchImpl } = recordingFetch(
      reply({ error: { code: { nested: 'version_conflict' } } }, 409),
    )
    await expect(fetchSiteConnection('s1', { fetchImpl })).rejects.toMatchObject({
      kind: 'version_conflict',
    })
  })

  it('网络拦截按 network 抛出且只发一次，不自动重试', async () => {
    const { fetchImpl, calls } = recordingFetch((() => {
      throw new TypeError('failed')
    }) as () => never)
    await expect(fetchSiteConnection('s1', { fetchImpl })).rejects.toMatchObject({
      kind: 'network',
    })
    expect(calls).toHaveLength(1)
  })

  it('调用方取消按 cancelled 抛出', async () => {
    const controller = new AbortController()
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      controller.abort()
      expect(init?.signal?.aborted).toBe(true)
      throw new DOMException('aborted', 'AbortError')
    }) as unknown as typeof fetch
    await expect(
      fetchSiteConnection('s1', { fetchImpl, signal: controller.signal }),
    ).rejects.toMatchObject({ kind: 'cancelled' })
  })
})

describe('站点连接客户端：不回显敏感值', () => {
  it('错误对象只带固定 kind，不带地址、账号或凭据', async () => {
    const { fetchImpl } = recordingFetch(reply({ error: { code: 'credential_rejected' } }, 422))
    const error = await testSiteConnection('s1', draft, { fetchImpl }).catch((caught) => caught)
    const serialized = JSON.stringify(error)
    expect(serialized).not.toContain('admin')
    expect(serialized).not.toContain('synthetic-secret')
    expect(serialized).not.toContain('proof-token')
    expect((error as SiteConnection).toString()).toBe('SiteConnectionApiError: credential_rejected')
  })
})
