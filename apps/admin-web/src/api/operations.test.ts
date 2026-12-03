import { describe, expect, it, vi } from 'vitest'
import { rotateSessionEpoch, sessionEpoch } from './session-guard'
import { fetchOperationsHome, isValidScope, OperationsApiError } from './operations'
import { homePayload, job, json, pending, price, recentListing, saved, SCOPE } from './operations-fixtures'

// 合约回归：精确查询、同源 Cookie 传输、状态映射、响应绑定到所请求范围、
// 截断与未知口径不得被解读为总数或最低价。没有真实网络；响应是合成 DTO。

function stub(body: unknown, status = 200) {
  return vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) => json(body, status))
}

function read(fetchImpl: ReturnType<typeof stub>, scope = SCOPE) {
  return fetchOperationsHome(scope, { fetchImpl: fetchImpl as unknown as typeof fetch })
}

describe('运营首页客户端', () => {
  it('只发一个精确的同源 GET，不带 Authorization，不使用缓存', async () => {
    const fetchImpl = stub(homePayload())
    await read(fetchImpl)
    expect(fetchImpl).toHaveBeenCalledTimes(1)
    const [url, init] = fetchImpl.mock.calls[0]!
    expect(url).toBe('/api/v1/operations/home?category_key=codex&model_key=fixture-model')
    expect(init?.method).toBe('GET')
    expect(init?.credentials).toBe('same-origin')
    expect(init?.cache).toBe('no-store')
    expect(new Headers(init?.headers).get('authorization')).toBeNull()
  })

  it('模型键只编码一次，且响应必须绑定同一范围', async () => {
    const scope = { category_key: 'codex', model_key: 'vendor/model v1' }
    const fetchImpl = stub(homePayload({ saved_site_groups: saved({ model_key: scope.model_key }) }))
    const home = await read(fetchImpl, scope)
    expect(fetchImpl.mock.calls[0]![0]).toBe(
      '/api/v1/operations/home?category_key=codex&model_key=vendor%2Fmodel+v1',
    )
    expect(home.saved_site_groups.model_key).toBe('vendor/model v1')
  })

  it('不合规范围在发出前被拒绝', async () => {
    const invalid: Array<[string, string]> = [
      ['Codex', 'm'],
      ['', 'm'],
      ['codex', ''],
      ['1codex', 'm'],
      ['codex', 'x'.repeat(201)],
      ['codex', 'é'.repeat(101)],
      ['codex', 'a\u0007b'],
      ['codex', 'a\u0085b'],
    ]
    for (const [category_key, model_key] of invalid) {
      const fetchImpl = stub(homePayload())
      await expect(read(fetchImpl, { category_key, model_key })).rejects.toMatchObject({ kind: 'invalid' })
      expect(fetchImpl).not.toHaveBeenCalled()
      expect(isValidScope(category_key, model_key)).toBe(false)
    }
    expect(isValidScope('codex', 'x'.repeat(200))).toBe(true)
  })

  it('解析当前 DTO：十进制字符串原样保留，已省略与截断分开', async () => {
    const home = await read(stub(homePayload()))
    expect(home.pending_approvals.items.map((item) => item.job_id)).toEqual(['ready-job'])
    expect(home.pending_approvals.scanned).toBe(4)
    expect(home.pending_approvals.omitted).toBe(3)
    expect(home.pending_approvals.truncated).toBe(false)
    expect(home.saved_site_groups.minimum_comparable?.effective_multiplier).toBe('0.2')
    expect(home.saved_site_groups.currency).toBe('CNY')
    expect(home.saved_site_groups.billing_unit).toBe('token_reference')
    expect(home.recent_listing).toMatchObject({ state: 'unavailable', historic_coverage: 'unknown' })
  })

  it('审批无权限、预检越界与截断范围各自保持原样', async () => {
    const denied = pending({ state: 'forbidden', items: [], scanned: 0, omitted: 0, reason: null })
    const forbidden = await read(stub(homePayload({ pending_approvals: denied })))
    expect(forbidden.pending_approvals.state).toBe('forbidden')

    const capped = await read(
      stub(
        homePayload({
          saved_site_groups: saved({
            scanned: 200,
            comparable: 150,
            excluded: 50,
            truncated: true,
            scope_complete: false,
            minimum_comparable: null,
          }),
        }),
      ),
    )
    expect(capped.saved_site_groups.minimum_comparable).toBeNull()
    expect(capped.saved_site_groups.truncated).toBe(true)

    const over = pending({
      state: 'unavailable',
      items: [],
      scanned: 0,
      omitted: 0,
      reason: 'preflight_rule_scope_exceeds_bound',
    })
    const bounded = await read(stub(homePayload({ pending_approvals: over })))
    expect(bounded.pending_approvals.reason).toBe('preflight_rule_scope_exceeds_bound')
  })

  it('未知的近期上新形态只标记为无法识别，不解释其内容', async () => {
    const future = { state: 'ready', items: [{ anything: 1 }] }
    const home = await read(stub(homePayload({ recent_listing: future })))
    expect(home.recent_listing).toEqual({ state: 'unsupported' })
    const known = await read(stub(homePayload({ recent_listing: recentListing() })))
    expect(known.recent_listing.state).toBe('unavailable')
  })

  it.each([
    [403, 'forbidden'],
    [422, 'invalid'],
    [500, 'unavailable'],
    [503, 'unavailable'],
    [404, 'failed'],
  ] as const)('HTTP %i 映射为 %s，且不结束会话', async (status, kind) => {
    const before = sessionEpoch()
    const failure = stub({ error: { code: 'x', message: 'x' } }, status)
    await expect(read(failure)).rejects.toMatchObject({ kind, status })
    expect(sessionEpoch()).toBe(before)
  })

  it('当前会话的 401 结束会话代际', async () => {
    const before = sessionEpoch()
    await expect(read(stub({ status: 'unauthenticated' }, 401))).rejects.toMatchObject({
      kind: 'unauthorized',
    })
    expect(sessionEpoch()).toBe(before + 1)
  })

  it('会话结束之后才到达的 401 被丢弃，不会结束新会话', async () => {
    let answer!: (response: Response) => void
    const fetchImpl = vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          answer = resolve
        }),
    )
    const settled = fetchOperationsHome(SCOPE, { fetchImpl: fetchImpl as unknown as typeof fetch }).catch(
      (error: unknown) => error,
    )
    rotateSessionEpoch()
    const after = sessionEpoch()
    answer(json({ status: 'unauthenticated' }, 401))
    const error = await settled
    expect(error).toBeInstanceOf(OperationsApiError)
    expect((error as OperationsApiError).kind).toBe('cancelled')
    expect(sessionEpoch()).toBe(after)
  })

  it('网络失败被分类，不带原文', async () => {
    const down = vi.fn(async () => {
      throw new TypeError('failed to fetch')
    })
    await expect(
      fetchOperationsHome(SCOPE, { fetchImpl: down as unknown as typeof fetch }),
    ).rejects.toMatchObject({ kind: 'network' })
  })

  const mismatches: Array<[string, unknown]> = [
    ['schema 不符', homePayload({ schema_version: 'operations.home.v2' })],
    ['范围不一致', homePayload({ saved_site_groups: saved({ category_key: 'claude' }) })],
    ['时间点不一致', homePayload({ as_of: '2026-12-03T12:00:01.000000Z' })],
    [
      '截断仍声称最低价',
      homePayload({ saved_site_groups: saved({ truncated: true, scope_complete: false }) }),
    ],
    ['完整范围却缺少最低价', homePayload({ saved_site_groups: saved({ minimum_comparable: null }) })],
    ['可比与排除之和不等于已扫描', homePayload({ saved_site_groups: saved({ comparable: 2 }) })],
    [
      '倍率不是十进制字符串',
      homePayload({
        saved_site_groups: saved({ minimum_comparable: price({ effective_multiplier: 0.2 }) }),
      }),
    ],
    [
      '待复核超过 50 条',
      homePayload({
        pending_approvals: pending({
          items: Array.from({ length: 51 }, (_, n) => job(`j-${n}`)),
          scanned: 50,
          omitted: 0,
        }),
      }),
    ],
    [
      '待复核条目重复',
      homePayload({ pending_approvals: pending({ items: [job('a'), job('a')], scanned: 2, omitted: 0 }) }),
    ],
    ['条目加省略超过已扫描', homePayload({ pending_approvals: pending({ scanned: 2 }) })],
    ['未知待复核状态', homePayload({ pending_approvals: pending({ state: 'done' }) })],
    ['无权限却带条目', homePayload({ pending_approvals: pending({ state: 'forbidden' }) })],
    [
      '条目状态不是待复核',
      homePayload({
        pending_approvals: pending({ items: [job('a', { state: 'approved' })], scanned: 1, omitted: 0 }),
      }),
    ],
  ]

  it.each(mismatches)('响应不符合约定：%s', async (_name, body) => {
    await expect(read(stub(body))).rejects.toMatchObject({ kind: 'invalid_response' })
  })

  it('不是 JSON 的 200 响应同样拒绝', async () => {
    const html = vi.fn(async () => new Response('<html></html>', { status: 200 }))
    await expect(
      fetchOperationsHome(SCOPE, { fetchImpl: html as unknown as typeof fetch }),
    ).rejects.toMatchObject({ kind: 'invalid_response' })
  })
})
