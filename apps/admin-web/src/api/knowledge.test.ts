import { afterEach, describe, expect, it, vi } from 'vitest'
import { fetchKnowledgeEntries, fetchKnowledgeHistory } from './knowledge'
import { KnowledgeApiError, parseKnowledgeEntries, parseKnowledgeHistory } from './knowledge-contract'
import {
  KB_ENTRY_1,
  KB_ENTRY_2,
  KB_SELECTOR,
  assessment,
  details,
  entriesPage,
  evidence,
  historyPage,
  json,
  revision,
} from './knowledge-fixtures'

// 客户端与固定 DTO：同源与权限、分页与版本头漂移、details:null、严格 DTO、真实与未知枚举。
// 没有真实后端或浏览器；所有响应都由桩 fetch 给出，且只允许 GET。

type Call = { url: string; init: RequestInit }

function fakeFetch(body: unknown, status = 200) {
  const calls: Call[] = []
  const impl = vi.fn(async (url: string, init: RequestInit) => {
    calls.push({ url, init })
    return json(body, status)
  })
  return { impl: impl as unknown as typeof fetch, calls }
}

const invalid = (run: () => unknown) => expect(run).toThrowError(KnowledgeApiError)
const invalidWith = (value: unknown, parse: () => unknown) => expect(parse).toThrowError(KnowledgeApiError)

afterEach(() => {
  vi.restoreAllMocks()
})

describe('同源与权限', () => {
  it('条目列表是同源 GET：无 Authorization/Cookie 头，no-store，路由与游标各编码一次', async () => {
    const { impl, calls } = fakeFetch(entriesPage([{ entry: KB_ENTRY_1, head: 2 }], null))
    const page = await fetchKnowledgeEntries(
      { selector: KB_SELECTOR, limit: 1, after: 'A:1' },
      { fetchImpl: impl },
    )
    expect(page.items).toEqual([{ entry: KB_ENTRY_1, head: 2 }])
    expect(calls).toHaveLength(1)
    const [call] = calls
    expect(call!.init.method).toBe('GET')
    expect(call!.init.credentials).toBe('same-origin')
    expect(call!.init.cache).toBe('no-store')
    const names = Object.keys(call!.init.headers as Record<string, string>).map((name) => name.toLowerCase())
    expect(names).not.toContain('authorization')
    expect(names).not.toContain('cookie')
    expect(call!.url).toBe('/api/v1/ops/knowledge/kb-selector-a/entries?limit=1&after=A%3A1')
  })

  it('历史是同源 GET：首屏不带 after/through，续页携带末修订号与固定 through', async () => {
    const first = fakeFetch(historyPage({ head: 5, through: 5, revisions: [revision({ number: 1 })] }))
    await fetchKnowledgeHistory(
      { selector: KB_SELECTOR, entry: KB_ENTRY_1, limit: 9, after: 0 },
      { fetchImpl: first.impl },
    )
    expect(first.calls[0]!.url).toBe('/api/v1/ops/knowledge/kb-selector-a/entry-1/history?limit=9')
    expect(first.calls[0]!.init.method).toBe('GET')

    const more = fakeFetch(historyPage({ head: 5, through: 5, revisions: [revision({ number: 4 })] }))
    await fetchKnowledgeHistory(
      { selector: KB_SELECTOR, entry: KB_ENTRY_1, limit: 9, after: 3, through: 5 },
      { fetchImpl: more.impl },
    )
    expect(more.calls[0]!.url).toBe('/api/v1/ops/knowledge/kb-selector-a/entry-1/history?limit=9&after=3&through=5')
  })

  it('错误映射：401→unauthorized、403→forbidden、409→context_changed、422→invalid、503→unavailable', async () => {
    const cases: Array<[number, string, string]> = [
      [401, 'unauthenticated', 'unauthorized'],
      [403, 'forbidden', 'forbidden'],
      [409, 'version_conflict', 'context_changed'],
      [422, 'invalid_input', 'invalid'],
      [503, 'knowledge_unavailable', 'unavailable'],
    ]
    for (const [status, code, kind] of cases) {
      const { impl } = fakeFetch({ error: { code, message: 'x' } }, status)
      await expect(
        fetchKnowledgeEntries({ selector: KB_SELECTOR, limit: 10 }, { fetchImpl: impl }),
      ).rejects.toMatchObject({ kind })
    }
  })

  it('503 knowledge_not_configured 保留错误码以便显示“尚未装配”', async () => {
    const { impl } = fakeFetch({ error: { code: 'knowledge_not_configured', message: 'x' } }, 503)
    await expect(
      fetchKnowledgeEntries({ selector: KB_SELECTOR, limit: 10 }, { fetchImpl: impl }),
    ).rejects.toMatchObject({ kind: 'unavailable', code: 'knowledge_not_configured' })
  })

  it('非法选择器、limit、游标与缺少 through 的续页都在本地拒绝，不发请求', async () => {
    const { impl, calls } = fakeFetch(entriesPage([], null))
    await expect(fetchKnowledgeEntries({ selector: 'bad selector', limit: 10 }, { fetchImpl: impl })).rejects.toMatchObject({ kind: 'invalid' })
    await expect(fetchKnowledgeEntries({ selector: KB_SELECTOR, limit: 11 }, { fetchImpl: impl })).rejects.toMatchObject({ kind: 'invalid' })
    await expect(fetchKnowledgeEntries({ selector: KB_SELECTOR, limit: 10, after: 'bad space' }, { fetchImpl: impl })).rejects.toMatchObject({ kind: 'invalid' })
    await expect(fetchKnowledgeHistory({ selector: KB_SELECTOR, entry: KB_ENTRY_1, limit: 10, after: 3 }, { fetchImpl: impl })).rejects.toMatchObject({ kind: 'invalid' })
    expect(calls).toHaveLength(0)
  })
})

describe('分页与版本头', () => {
  it('next 只能是本页最后一项，且本页必须满页', () => {
    expect(parseKnowledgeEntries(entriesPage([{ entry: KB_ENTRY_1, head: 1 }], KB_ENTRY_1), 1)).toEqual({
      items: [{ entry: KB_ENTRY_1, head: 1 }],
      next: KB_ENTRY_1,
    })
    // 满页但 next 不是末项
    invalid(() => parseKnowledgeEntries(entriesPage([{ entry: KB_ENTRY_1, head: 1 }, { entry: KB_ENTRY_2, head: 1 }], KB_ENTRY_1), 2))
    // 未满页却给出 next
    invalid(() => parseKnowledgeEntries(entriesPage([{ entry: KB_ENTRY_1, head: 1 }], KB_ENTRY_1), 3))
  })

  it('历史修订号必须落在 (after, through] 且严格递增', () => {
    expect(parseKnowledgeHistory(historyPage({ head: 5, through: 5 }), { after: 0, through: null, limit: 10 }).through).toBe(5)
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ head: 5, through: 5, revisions: [revision({ number: 3 })] }), { after: 3, through: 5, limit: 10 }))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ head: 5, through: 5, revisions: [revision({ number: 4 }), revision({ number: 4 })] }), { after: 0, through: 5, limit: 10 }))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ head: 5, through: 6 }), { after: 0, through: null, limit: 10 }))
  })

  it('后续页必须沿用首屏固定 through，拒绝漂移的边界', () => {
    invalidWith(null, () =>
      parseKnowledgeHistory(historyPage({ head: 9, through: 9, revisions: [revision({ number: 6 })] }), {
        after: 5,
        through: 7,
        limit: 10,
      }),
    )
  })

  it('details:null 原样解析为不可查看，不推断任何字段', () => {
    const page = parseKnowledgeHistory(
      historyPage({ head: 2, through: 2, revisions: [revision({ number: 1, details: null })] }),
      { after: 0, through: null, limit: 10 },
    )
    expect(page.revisions[0]!.details).toBeNull()
  })
})

describe('严格 DTO：未知字段、未知枚举、不安全整数与超限', () => {
  it('未知字段与未知枚举整体拒绝', () => {
    invalid(() => parseKnowledgeEntries({ items: [{ entry: KB_ENTRY_1, head: 1, extra: true }], next: null }, 10))
    invalid(() => parseKnowledgeEntries({ items: [], next: null, count: 0 }, 10))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ revisions: [revision({ details: details({ change: { lesson: 'ReviewQuality', status: 'Bogus', reason: 'UserConfirmation' } }) })] }), { after: 0, through: null, limit: 10 }))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ revisions: [revision({ details: details({ change: { lesson: 'Nope', status: 'Reviewed', reason: 'UserConfirmation' } }) })] }), { after: 0, through: null, limit: 10 }))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ revisions: [revision({ details: details({ change: { lesson: 'ReviewQuality', status: 'Reviewed', reason: 'Nope' } }) })] }), { after: 0, through: null, limit: 10 }))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ revisions: [revision({ details: details({ evidence: assessment({ evidence: [evidence({ source: 'Nope' })] }) }) })] }), { after: 0, through: null, limit: 10 }))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ revisions: [revision({ details: details({ evidence: assessment({ flags: ['Nope'] }) }) })] }), { after: 0, through: null, limit: 10 }))
  })

  it('真实枚举可被接受', () => {
    const ok = parseKnowledgeHistory(
      historyPage({
        revisions: [
          revision({ number: 1, details: details({ change: { lesson: 'CheckTraffic', status: 'ObservedSupport', reason: 'EvidenceUpdate' }, evidence: assessment({ flags: ['LowCoverage', 'Contradictory'] }) }) }),
        ],
      }),
      { after: 0, through: null, limit: 10 },
    )
    expect(ok.revisions[0]!.details!.change.status).toBe('ObservedSupport')
    expect(ok.revisions[0]!.details!.flags).toEqual(['LowCoverage', 'Contradictory'])
  })

  it('不安全整数、head=0、through>head、回退源不小于自身修订、异常时间窗都拒绝', () => {
    const unsafe = Number.MAX_SAFE_INTEGER + 1
    invalid(() => parseKnowledgeEntries({ items: [{ entry: KB_ENTRY_1, head: unsafe }], next: null }, 10))
    invalid(() => parseKnowledgeEntries({ items: [{ entry: KB_ENTRY_1, head: 0 }], next: null }, 10))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ head: 1, through: 2 }), { after: 0, through: null, limit: 10 }))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ revisions: [revision({ number: 3, details: details({ rollback_of: 3 }) })] }), { after: 0, through: null, limit: 10 }))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ revisions: [revision({ details: details({ evidence: assessment({ evidence: [evidence({ window: { start: 9, end: 1 } })] }) }) })] }), { after: 0, through: null, limit: 10 }))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ revisions: [revision({ details: details({ evidence: assessment({ evidence: [evidence({ window: { start: 1, end: 9 }, observed_at: 5 })] }) }) })] }), { after: 0, through: null, limit: 10 }))
  })

  it('超限数组整体拒绝（条目、证据、合格引用、提示）', () => {
    const many = Array.from({ length: 11 }, (_, index) => ({ entry: `entry-${index}`, head: 1 }))
    invalid(() => parseKnowledgeEntries({ items: many, next: null }, 10))
    const tooMuchEvidence = { evidence: Array.from({ length: 33 }, (_, index) => evidence({ reference: { id: `e-${index}`, version: 1 } })), flags: [] }
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ revisions: [revision({ details: details({ evidence: tooMuchEvidence }) })] }), { after: 0, through: null, limit: 10 }))
    const tooMuchRefs = Array.from({ length: 33 }, (_, index) => ({ id: `r-${index}`, version: 1 }))
    invalidWith(null, () => parseKnowledgeHistory(historyPage({ revisions: [revision({ details: details({ qualified_refs: tooMuchRefs }) })] }), { after: 0, through: null, limit: 10 }))
  })

  it('不产生写请求：所有记录的方法都是 GET', async () => {
    const { impl, calls } = fakeFetch(historyPage())
    await fetchKnowledgeHistory({ selector: KB_SELECTOR, entry: KB_ENTRY_1, limit: 10, after: 0 }, { fetchImpl: impl })
    expect(calls.every((call) => call.init.method === 'GET')).toBe(true)
  })
})
