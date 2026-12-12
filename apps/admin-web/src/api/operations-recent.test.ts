import { describe, expect, it, vi } from 'vitest'
import { fetchOperationsHome, type OperationsHome } from './operations'
import {
  AS_OF,
  availableRecent,
  digest,
  homePayload,
  json,
  publication,
  publicationItems,
  recentListing,
  SCOPE,
  WINDOW_START,
} from './operations-fixtures'

// 回归：已验真发布（recent_listing available）的严格解析。
// 响应必须绑定所请求的用途/模型与顶层 as_of；字段白名单、分类、窗口与覆盖都要自洽；
// 无效的 available 载荷整体丢弃，绝不显示其中的条目或金额。旧的 unavailable/未知形态保持安全。

function read(recent: unknown): Promise<OperationsHome> {
  const fetchImpl = vi.fn(async () => json(homePayload({ recent_listing: recent })))
  return fetchOperationsHome(SCOPE, { fetchImpl: fetchImpl as unknown as typeof fetch })
}

async function available(recent: unknown) {
  const home = await read(recent)
  const listing = home.recent_listing
  if (listing.state !== 'available') throw new Error('期望 available，实际 ' + listing.state)
  return listing
}

/** 单条事件：扫描 2、已授权 1、缺证明 1。 */
function one(item: Record<string, unknown>, overrides: Record<string, unknown> = {}) {
  return availableRecent({ items: [item], scanned: 2, authorized_sources: 1, without_window_proof: 1, ...overrides })
}

function day(n: number): string {
  return `2026-12-02T09:${String(59 - n).padStart(2, '0')}:00.000000Z`
}

function manyItems(count: number) {
  return Array.from({ length: count }, (_, n) =>
    publication({ group_id: `group-${n}`, event_id: `event-${n}`, occurred_at: day(n) }),
  )
}

const malformed: Array<[string, unknown]> = [
  ['缺少全部字段', { state: 'available' }],
  ['用途与请求不一致', availableRecent({ category_key: 'claude' })],
  ['模型与请求不一致', availableRecent({ model_key: 'other-model' })],
  [
    'as_of 与顶层不一致',
    availableRecent({
      as_of: '2026-12-03T12:00:01.000000Z',
      window_end: '2026-12-03T12:00:01.000000Z',
      window_start: '2026-11-03T12:00:01.000000Z',
    }),
  ],
  ['窗口结束不等于 as_of', availableRecent({ window_end: '2026-12-03T11:00:00.000000Z' })],
  ['窗口不是 30 天', availableRecent({ window_start: '2026-11-10T12:00:00.123456Z' })],
  ['window_start 不是合法 RFC 3339', availableRecent({ window_start: 'not-a-date' })],
  ['window_start 是 NaN 但浏览器接受', availableRecent({ window_start: '2026-11-03' })],
  ['来源口径不是已验真账本', availableRecent({ provenance: 'catalog_listing_state_only' })],
  ['available 却带不可用原因', availableRecent({ reason: 'verified_first_publication_source_missing' })],
  ['历史覆盖不是 unknown', availableRecent({ historic_coverage: 'complete' })],
  ['limit 不是 20', availableRecent({ limit: 21 })],
  ['scope_limit 不是 200', availableRecent({ scope_limit: 100 })],
  ['已授权来源为 0（available 须有授权源）', availableRecent({ authorized_sources: 0, without_window_proof: 5, items: [], truncated: false, scanned: 5 })],
  ['已授权来源多于已扫描', availableRecent({ authorized_sources: 9 })],
  ['without_window_proof 多于 scanned', availableRecent({ without_window_proof: 6, scanned: 5 })],
  // proof_count = scanned - without_window_proof；必须 <= authorized_sources
  ['proof_count 超过已授权来源数', availableRecent({ scanned: 5, authorized_sources: 2, without_window_proof: 2, items: manyItems(3) })],
  ['不截断时 items 数量不等于 proof_count',
    availableRecent({ scanned: 5, authorized_sources: 4, without_window_proof: 3, items: manyItems(3) })],
  ['范围未完整却没有标记截断', availableRecent({ scope_complete: false, truncated: false })],
  ['scope_complete=false 但 scanned 不是 200', availableRecent({ scope_complete: false, truncated: true, scanned: 5, authorized_sources: 5, without_window_proof: 2, items: manyItems(3) })],
  [
    '超过 20 条',
    availableRecent({
      items: manyItems(21),
      scanned: 200,
      authorized_sources: 200,
      without_window_proof: 179,
      scope_complete: false,
      truncated: true,
    }),
  ],
  ['未知分类', one(publication({ classification: 'brand_new' }))],
  ['条目带金额等额外字段', one(publication({ cost: '12.5' }))],
  ['摘要不是 64 位小写十六进制', one(publication({ evidence_digest: 'raw evidence' }))],
  ['摘要为空', one(publication({ evidence_digest: null }))],
  ['发生时间不是 RFC 3339', one(publication({ occurred_at: '2026-12-02' }))],
  ['发生时间早于窗口', one(publication({ occurred_at: '2026-10-01T00:00:00.000000Z' }))],
  ['发生时间晚于 as_of', one(publication({ occurred_at: '2026-12-04T00:00:00.000000Z' }))],
  ['首次发布但代数不是 1', one(publication({ classification: 'first_publication', generation: 2 }))],
  ['重新上架但代数为 1', one(publication({ classification: 'relist', generation: 1 }))],
  ['当前可用不是布尔', one(publication({ currently_available: 'yes' }))],
  [
    '事件重复',
    availableRecent({
      items: [publication(), publication({ group_id: 'group-2' })],
      scanned: 5,
      authorized_sources: 4,
      without_window_proof: 3,
    }),
  ],
  [
    '同一分组出现两次',
    availableRecent({
      items: [publication(), publication({ event_id: 'event-z' })],
      scanned: 5,
      authorized_sources: 4,
      without_window_proof: 3,
    }),
  ],
  ['顺序不是按发生时间降序', availableRecent({ items: publicationItems().reverse() })],
  // —— 真实日历与亚毫秒精度（Node Date.parse 会把 02-30 正规化成 03-02，把 28:00 变 NaN）——
  ['occurred_at 是不存在的日期 2 月 30 日', one(publication({ occurred_at: '2026-02-30T09:00:00.000000Z' }))],
  ['occurred_at 小时越界 28:00', one(publication({ occurred_at: '2026-12-02T28:00:00.000000Z' }))],
  ['occurred_at 分钟越界 60', one(publication({ occurred_at: '2026-12-02T09:60:00.000000Z' }))],
  ['recorded_at 是不存在的日期', one(publication({ recorded_at: '2026-02-30T09:00:00.000000Z' }))],
  ['window_start 亚毫秒少 1 微秒', availableRecent({ window_start: '2026-11-03T12:00:00.123455Z' })],
  ['window_start 亚毫秒多 1 微秒', availableRecent({ window_start: '2026-11-03T12:00:00.123457Z' })],
  // —— 服务端无条件 items.length = min(proofCount, 20) 与 truncated 等价 ——
  ['范围截断但返回少于 min(proofCount,20)',
    availableRecent({ scanned: 200, authorized_sources: 200, without_window_proof: 175, items: manyItems(19), scope_complete: false, truncated: true })],
  ['范围完整但 truncated=true 且 proofCount<=20', availableRecent({ truncated: true })],
  ['范围完整、proofCount>20 但 items 少于 20',
    availableRecent({ scanned: 50, authorized_sources: 50, without_window_proof: 5, items: manyItems(19), scope_complete: true, truncated: true })],
]

describe('最近上新：已验真发布', () => {
  it.each(malformed)('无效 available 载荷整体丢弃：%s', async (_name, body) => {
    const home = await read(body)
    expect(home.recent_listing).toEqual({ state: 'invalid' })
    const shown = JSON.stringify(home.recent_listing)
    for (const leaked of ['event-', 'site-', 'group-', '12.5']) expect(shown).not.toContain(leaked)
    // 其余已通过各自校验的部分不受影响。
    expect(home.pending_approvals.items).toHaveLength(1)
    expect(home.saved_site_groups.minimum_comparable?.effective_multiplier).toBe('0.2')
  })

  it('三种分类各自保留，当前可用、来源与证据引用分开', async () => {
    const recent = await available(availableRecent())
    expect(recent.items.map((item) => item.classification)).toEqual([
      'first_publication',
      'verified_publication',
      'relist',
    ])
    expect(recent.items.map((item) => item.currently_available)).toEqual([true, true, false])
    expect(recent.items[2]).toMatchObject({
      event_id: 'event-c',
      source: 'publisher_ledger',
      generation: 2,
      predecessor: 'event-0',
      evidence_digest: digest(3),
    })
    expect(recent).toMatchObject({
      category_key: 'codex',
      model_key: 'fixture-model',
      as_of: AS_OF,
      scanned: 5,
      authorized_sources: 4,
      without_window_proof: 2,
      scope_complete: true,
      truncated: false,
      historic_coverage: 'unknown',
    })
  })

  it('复现旧 bug：scanned=2, authorized=1, without_proof=1, items=1 是合法载荷', async () => {
    // 旧的 items + without_proof > authorized 检查会错误拒绝这个合法形状：
    // 1 个扫描到无源分组 + 1 个有源有证明分组，所以 proof_count = 2-1=1 = items.length。
    const mixed = availableRecent({
      scanned: 2,
      authorized_sources: 1,
      without_window_proof: 1,
      items: [publication()],
      scope_complete: true,
      truncated: false,
    })
    const recent = await available(mixed)
    expect(recent.items).toHaveLength(1)
    expect(recent.authorized_sources).toBe(1)
    expect(recent.without_window_proof).toBe(1)
  })

  it('有授权源但窗口内没有证明：items=[], proof_count=0 合法', async () => {
    const noProof = availableRecent({
      scanned: 3,
      authorized_sources: 2,
      without_window_proof: 3,
      items: [],
      scope_complete: true,
      truncated: false,
    })
    const recent = await available(noProof)
    expect(recent.items).toEqual([])
    expect(recent.without_window_proof).toBe(3)
  })

  it('微秒逆序不同、同毫秒：后一条微秒更大视为乱序', async () => {
    const earlier = publication({
      group_id: 'group-1', event_id: 'event-a',
      occurred_at: '2026-12-02T09:00:00.000456Z',
    })
    const later = publication({
      group_id: 'group-2', event_id: 'event-b',
      occurred_at: '2026-12-02T09:00:00.000123Z',
    })
    // correct order: 456 > 123, so earlier comes first (descending)
    const correct = availableRecent({
      items: [earlier, later],
      scanned: 5, authorized_sources: 4, without_window_proof: 3,
    })
    const recent = await available(correct)
    expect(recent.items[0]!.event_id).toBe('event-a')
    // wrong order: 123 before 456 — should be invalid
    const wrong = availableRecent({
      items: [later, earlier],
      scanned: 5, authorized_sources: 4, without_window_proof: 3,
    })
    const home = await read(wrong)
    expect(home.recent_listing).toEqual({ state: 'invalid' })
  })

  it('精确窗口：occurred_at 恰好等于 window_start 合法，窗口外 1ms 非法', async () => {
    const atStart = one(publication({ occurred_at: WINDOW_START }), {
      scanned: 2, authorized_sources: 2, without_window_proof: 1,
    })
    const r1 = await available(atStart)
    expect(r1.items).toHaveLength(1)

    const before = new Date(Date.parse(WINDOW_START) - 1).toISOString().replace(/\.\d+/, '.000000')
    const tooEarly = one(publication({ occurred_at: before }), {
      scanned: 2, authorized_sources: 2, without_window_proof: 1,
    })
    const h = await read(tooEarly)
    expect(h.recent_listing).toEqual({ state: 'invalid' })
  })

  it('window_start 不是 RFC 3339 被拒绝，不会因 Date.parse 宽松解析而通过', async () => {
    for (const bad of ['2026-11-03', '2026/11/03T12:00:00Z', 'yesterday', '']) {
      const h = await read(availableRecent({ window_start: bad }))
      expect(h.recent_listing).toEqual({ state: 'invalid' })
    }
  })

  it('output-only 截断（scope_complete=true, truncated=true）：proof_count>20，items=20', async () => {
    const outputTrunc = availableRecent({
      items: manyItems(20),
      scanned: 50,
      authorized_sources: 50,
      without_window_proof: 5,
      scope_complete: true,
      truncated: true,
    })
    const recent = await available(outputTrunc)
    expect(recent.items).toHaveLength(20)
    expect(recent.truncated).toBe(true)
    expect(recent.scope_complete).toBe(true)
  })



  it('范围被截断：保留截断标记与 20 条上限', async () => {
    const recent = await available(
      availableRecent({
        items: manyItems(20),
        scanned: 200,
        authorized_sources: 200,
        without_window_proof: 0,
        scope_complete: false,
        truncated: true,
      }),
    )
    expect(recent.items).toHaveLength(20)
    expect(recent.truncated).toBe(true)
    expect(recent.scope_complete).toBe(false)
  })

  it('旧的 unavailable 保持原样，且不会暴露同载荷里的条目', async () => {
    const home = await read(
      recentListing({
        selection: 'groups_under_saved_sites',
        category_key: 'codex',
        model_key: 'fixture-model',
        items: [publication()],
      }),
    )
    expect(home.recent_listing).toEqual({
      state: 'unavailable',
      reason: 'verified_first_publication_source_missing',
      provenance: 'catalog_listing_state_only',
      historic_coverage: 'unknown',
    })
  })

  it('未知形态仍只标记为无法识别', async () => {
    for (const future of [{ state: 'ready', items: [publication()] }, 'x', null, []]) {
      const home = await read(future)
      expect(home.recent_listing).toEqual({ state: 'unsupported' })
    }
  })
})
