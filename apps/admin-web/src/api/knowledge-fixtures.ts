// 仅供测试：按 knowledge_http.rs / store.rs 的 Serialize 形状构造的纯合成响应；
// 不含真实条目、站点、来源或凭据。

export type Json = Record<string, unknown>

export const KB_SELECTOR = 'kb-selector-a'
export const KB_ENTRY_1 = 'entry-1'
export const KB_ENTRY_2 = 'entry-2'

export function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
}

export function entriesPage(items: Array<{ entry: string; head: number }>, next: string | null = null): Json {
  return { items, next }
}

export function evidence(overrides: Json = {}): Json {
  return {
    reference: { id: 'quality-round:7', version: 4 },
    source: 'CatalogTrial',
    resource: 'catalog-trial:x',
    scope: { instance: '1', channel: 'catalog-trial:x', group: 'catalog-group:x', model: 'catalog-model:x' },
    window: { start: 1_796_000_000, end: 1_796_000_900 },
    observed_at: 1_796_000_900,
    coverage: 24,
    summary: 'Available',
    ...overrides,
  }
}

export function assessment(overrides: Json = {}): Json {
  return { evidence: [evidence()], flags: [], ...overrides }
}

export function details(overrides: Json = {}): Json {
  return {
    change: { lesson: 'ReviewQuality', status: 'Reviewed', reason: 'UserConfirmation' },
    rollback_of: null,
    evidence_version: 7,
    evidence: assessment(),
    qualified_refs: [{ id: 'quality-round:7', version: 4 }],
    ...overrides,
  }
}

export function revision(overrides: Json = {}): Json {
  return { number: 1, business_version: 1, created_at: 1_796_000_000, details: details(), ...overrides }
}

export function historyPage(overrides: Json = {}): Json {
  return {
    head: 2,
    through: 2,
    revisions: [revision({ number: 1 }), revision({ number: 2 })],
    ...overrides,
  }
}
