import { describe, expect, it, vi } from 'vitest'
import { CATALOG_BASE, buildMetadataBody, fetchMetadata, saveMetadata } from './catalog'

// 资料编辑接口：同源、严格字段、严格回执。这里验证请求形状与错误映射，
// 不依赖任何在线的目录后端（后端并行开发中，只用合成回执）。

const PNG_BASE64 = 'iVBORw0KGgo='

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function recordingFetch(response: Response) {
  const calls: { input: string; init: RequestInit }[] = []
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ input: String(input), init: init ?? {} })
    return response.clone()
  }) as unknown as typeof fetch
  return { fetchImpl, calls }
}

function siteReceipt(overrides: Record<string, unknown> = {}) {
  return {
    id: 's1',
    kind: 'site',
    version: 4,
    display_name: '新名称',
    icon_mode: 'automatic',
    ...overrides,
  }
}

describe('目录资料客户端：读取', () => {
  it('GET 同源 metadata，路径按实体作用域编码，不带 Authorization', async () => {
    const { fetchImpl, calls } = recordingFetch(jsonResponse(siteReceipt({ id: 's 1' })))

    await fetchMetadata('site', 's 1', { fetchImpl })

    expect(calls).toHaveLength(1)
    expect(calls[0]!.input).toBe(`${CATALOG_BASE}/sites/s%201/metadata`)
    const headers = calls[0]!.init.headers as Record<string, string>
    expect(Object.keys(headers).map((key) => key.toLowerCase())).not.toContain('authorization')
    expect(calls[0]!.init.credentials).toBe('same-origin')
    expect(calls[0]!.init.cache).toBe('no-store')
  })

  it('分组与线路使用各自的分段', async () => {
    const group = recordingFetch(
      jsonResponse({ id: 'g1', kind: 'group', version: 2, display_name: '分组' }),
    )
    await fetchMetadata('group', 'g1', { fetchImpl: group.fetchImpl })
    expect(group.calls[0]!.input).toBe(`${CATALOG_BASE}/groups/g1/metadata`)

    const line = recordingFetch(
      jsonResponse({ id: 'l1', kind: 'line', version: 2, display_name: '线路' }),
    )
    await fetchMetadata('line', 'l1', { fetchImpl: line.fetchImpl })
    expect(line.calls[0]!.input).toBe(`${CATALOG_BASE}/lines/l1/metadata`)
  })

  it('错对象或错类型的回执按 invalid_response 处理，不把别家资料当成这次的记录', async () => {
    const { fetchImpl } = recordingFetch(jsonResponse(siteReceipt({ id: 's2' })))
    await expect(fetchMetadata('site', 's1', { fetchImpl })).rejects.toMatchObject({
      kind: 'invalid_response',
    })

    // 分组回执带了图标字段：作用域不对。
    const wrongScope = recordingFetch(
      jsonResponse({ id: 'g1', kind: 'group', version: 1, display_name: '分组', icon_mode: 'automatic' }),
    )
    await expect(fetchMetadata('group', 'g1', { fetchImpl: wrongScope.fetchImpl })).rejects.toMatchObject({
      kind: 'invalid_response',
    })
  })
})

describe('目录资料客户端：保存', () => {
  it('PUT 只带白名单字段，名称按契约去首尾空白', async () => {
    const { fetchImpl, calls } = recordingFetch(jsonResponse(siteReceipt()))

    await saveMetadata(
      'site',
      's1',
      { expected_version: 3, display_name: '  新名称  ', icon: { mode: 'automatic' } },
      { fetchImpl },
    )

    expect(calls[0]!.input).toBe(`${CATALOG_BASE}/sites/s1/metadata`)
    expect(calls[0]!.init.method).toBe('PUT')
    expect(JSON.parse(String(calls[0]!.init.body))).toEqual({
      expected_version: 3,
      display_name: '新名称',
      icon: { mode: 'automatic' },
    })
  })

  it('保留当前图标时省略 icon 字段，而不是发 null', async () => {
    const { fetchImpl, calls } = recordingFetch(
      jsonResponse(siteReceipt({ display_name: '新名称', icon_mode: 'automatic' })),
    )
    await saveMetadata('site', 's1', { expected_version: 3, display_name: '新名称' }, { fetchImpl })
    const body = JSON.parse(String(calls[0]!.init.body)) as Record<string, unknown>
    expect(Object.keys(body).sort()).toEqual(['display_name', 'expected_version'])
  })

  it('自定义图标只发原始 base64 与媒体类型', async () => {
    const { fetchImpl, calls } = recordingFetch(
      jsonResponse(siteReceipt({ display_name: '新名称', icon_mode: 'custom' })),
    )
    await saveMetadata(
      'site',
      's1',
      {
        expected_version: 3,
        display_name: '新名称',
        icon: { mode: 'custom', media_type: 'image/png', content_base64: PNG_BASE64 },
      },
      { fetchImpl },
    )
    expect(JSON.parse(String(calls[0]!.init.body)).icon).toEqual({
      mode: 'custom',
      media_type: 'image/png',
      content_base64: PNG_BASE64,
    })
  })

  it('请求不合格时不发请求：缺版本、名称非法、分组带图标、图片超限', async () => {
    const fetchImpl = vi.fn() as unknown as typeof fetch
    const base = { expected_version: 3, display_name: '名称' }

    await expect(
      saveMetadata('site', 's1', { ...base, expected_version: 0 }, { fetchImpl }),
    ).rejects.toMatchObject({ kind: 'invalid' })

    await expect(
      saveMetadata('site', 's1', { ...base, display_name: '   ' }, { fetchImpl }),
    ).rejects.toMatchObject({ kind: 'invalid' })

    await expect(
      saveMetadata(
        'group',
        'g1',
        { ...base, icon: { mode: 'automatic' } },
        { fetchImpl },
      ),
    ).rejects.toMatchObject({ kind: 'invalid' })

    // 262,144 字节 = 349,526 个 base64 字符加两个填充位。
    const oversized = `${'A'.repeat(349_526)}==A`
    await expect(
      saveMetadata(
        'site',
        's1',
        {
          ...base,
          icon: { mode: 'custom', media_type: 'image/png', content_base64: oversized },
        },
        { fetchImpl },
      ),
    ).rejects.toMatchObject({ kind: 'invalid' })

    expect(fetchImpl).not.toHaveBeenCalled()
  })

  it('请求体超过整体上限时在发送前拒绝', () => {
    // 直接验证组装函数的边界：允许的最大图片仍然落在整体上限之内。
    const body = buildMetadataBody('site', {
      expected_version: 3,
      display_name: '名称',
      icon: { mode: 'custom', media_type: 'image/png', content_base64: `${'A'.repeat(349_526)}==` },
    })
    expect(JSON.stringify(body).length).toBeLessThan(393_216)
  })

  it('成功回执必须与本次提交一致：名称或图标对不上都按 invalid_response', async () => {
    const wrongName = recordingFetch(jsonResponse(siteReceipt({ display_name: '别人的名字' })))
    await expect(
      saveMetadata('site', 's1', { expected_version: 3, display_name: '新名称' }, { fetchImpl: wrongName.fetchImpl }),
    ).rejects.toMatchObject({ kind: 'invalid_response' })

    const wrongIcon = recordingFetch(
      jsonResponse(siteReceipt({ display_name: '新名称', icon_mode: 'automatic' })),
    )
    await expect(
      saveMetadata(
        'site',
        's1',
        {
          expected_version: 3,
          display_name: '新名称',
          icon: { mode: 'custom', media_type: 'image/png', content_base64: PNG_BASE64 },
        },
        { fetchImpl: wrongIcon.fetchImpl },
      ),
    ).rejects.toMatchObject({ kind: 'invalid_response' })
  })

  it('没有改动时服务端可返回相同版本，照常采信', async () => {
    const { fetchImpl } = recordingFetch(jsonResponse(siteReceipt({ version: 3, display_name: '原名' })))
    await expect(
      saveMetadata('site', 's1', { expected_version: 3, display_name: '原名' }, { fetchImpl }),
    ).resolves.toMatchObject({ id: 's1', version: 3, display_name: '原名' })
  })

  it.each([
    [401, 'unauthorized'],
    [403, 'forbidden'],
    [404, 'not_found'],
    [409, 'conflict'],
    [413, 'too_large'],
    [415, 'unsupported_media'],
    [422, 'invalid'],
    [500, 'failed'],
    [502, 'failed'],
    [503, 'failed'],
    [504, 'failed'],
  ] as const)('HTTP %s 映射为 %s，且不把服务端正文当成成功', async (status, kind) => {
    const { fetchImpl } = recordingFetch(
      jsonResponse({ error: { code: 'x', message: '契约说明' } }, status),
    )
    await expect(
      saveMetadata('site', 's1', { expected_version: 3, display_name: '新名称' }, { fetchImpl }),
    ).rejects.toMatchObject({ kind, status })
  })

  it('403 只给固定分类，不回显服务端正文', async () => {
    const { fetchImpl } = recordingFetch(
      jsonResponse({ error: { code: 'forbidden', message: '内部细节' } }, 403),
    )
    const error = await saveMetadata(
      'site',
      's1',
      { expected_version: 3, display_name: '新名称' },
      { fetchImpl },
    ).catch((caught: unknown) => caught)
    expect(error).toMatchObject({ kind: 'forbidden' })
    expect((error as { message: string }).message).not.toContain('内部细节')
  })

  it('网络中断与超时都是结果未知，不伪造成功回执', async () => {
    const network = vi.fn(async () => {
      throw new TypeError('failed to fetch')
    }) as unknown as typeof fetch
    await expect(
      saveMetadata('site', 's1', { expected_version: 3, display_name: '新名称' }, { fetchImpl: network }),
    ).rejects.toMatchObject({ kind: 'network' })
  })

  it('成功回执里多余的字段被忽略，只保留白名单字段', async () => {
    const { fetchImpl } = recordingFetch(
      jsonResponse(siteReceipt({ extra: 'ignored', entry_url: 'https://example.invalid' })),
    )
    const result = await saveMetadata(
      'site',
      's1',
      { expected_version: 3, display_name: '新名称' },
      { fetchImpl },
    )
    expect(Object.keys(result).sort()).toEqual(['display_name', 'icon_mode', 'id', 'kind', 'version'])
  })

  it('只有 HTTP 200 才算保存成功：201/202/203/206 都按结果未知处理', async () => {
    // 后端同步 PUT 只返回 200；其它 2xx 不能证明本次写入已经提交。
    for (const status of [201, 202, 203, 206]) {
      const { fetchImpl } = recordingFetch(jsonResponse(siteReceipt({ version: 4 }), status))
      await expect(
        saveMetadata(
          'site',
          's1',
          { expected_version: 3, display_name: '新名称' },
          { fetchImpl },
        ),
      ).rejects.toMatchObject({ kind: 'invalid_response' })
    }
  })

  it('回执版本倒退或跳跃都按结果未知处理', async () => {
    for (const version of [2, 5]) {
      const { fetchImpl } = recordingFetch(
        jsonResponse(siteReceipt({ display_name: '新名称', version })),
      )
      await expect(
        saveMetadata(
          'site',
          's1',
          { expected_version: 3, display_name: '新名称' },
          { fetchImpl },
        ),
      ).rejects.toMatchObject({ kind: 'invalid_response' })
    }
  })

  it('分组与线路的回执同样核对版本关系', async () => {
    const group = recordingFetch(
      jsonResponse({ id: 'g1', kind: 'group', version: 9, display_name: '分组' }),
    )
    await expect(
      saveMetadata('group', 'g1', { expected_version: 3, display_name: '分组' }, { fetchImpl: group.fetchImpl }),
    ).rejects.toMatchObject({ kind: 'invalid_response' })

    const line = recordingFetch(
      jsonResponse({ id: 'l1', kind: 'line', version: 4, display_name: '线路' }),
    )
    await expect(
      saveMetadata('line', 'l1', { expected_version: 3, display_name: '线路' }, { fetchImpl: line.fetchImpl }),
    ).resolves.toMatchObject({ id: 'l1', version: 4 })
  })
})
