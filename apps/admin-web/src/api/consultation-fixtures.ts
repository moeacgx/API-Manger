// 仅供测试：按 apps/api-server/src/consultation_http.rs 的 Serialize 形状构造的纯合成响应；
// 不含真实目标、证据、站点或凭据。

export type Json = Record<string, unknown>

export const SEL_A = '11111111-1111-4111-8111-111111111111'
export const SEL_B = '33333333-3333-4333-8333-333333333333'
export const SEL_C = '55555555-5555-4555-8555-555555555555'

export function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
}

export function target(selector: string, version = 4): Json {
  return { selector, business_version: version, scope: 'catalog_trial', label: '目录试测登记' }
}

export function targetsPage(selectors: string[], next: string | null = null, version = 4): Json {
  return { targets: selectors.map((selector) => target(selector, version)), next }
}

export function evidence(selector: string, overrides: Json = {}): Json {
  return {
    reference: { id: 'quality-round:7', version: 4 },
    source: 'CatalogTrial',
    resource: `catalog-trial:${selector}`,
    scope: {
      instance: '1',
      channel: `catalog-trial:${selector}`,
      group: `catalog-group:${selector}`,
      model: `catalog-model:${selector}`,
    },
    window: { start: 1_796_000_000, end: 1_796_000_900 },
    observed_at: 1_796_000_900,
    coverage: 24,
    summary: 'Available',
    ...overrides,
  }
}

export function history(overrides: Json = {}): Json {
  return { scope: 'catalog_trial', downstream_status: 'unavailable', status: 'not_authorized', events: [], ...overrides }
}

export function historyAvailable(overrides: Json = {}): Json {
  return history({
    status: 'available',
    window: { start_us: 1_000_000, end_us: 2_592_001_000_000 },
    events: [{ reference: 'quality-operation:opaque', action: 'enqueue', occurred_at_us: 2_000_000 }],
    ...overrides,
  })
}

export function consultation(selector = SEL_A, version = 4, overrides: Json = {}): Json {
  return {
    selector,
    business_version: version,
    evidence_version: 7,
    intent: 'quality',
    status: 'explained',
    explanation: '已核实的目录试测观察到可用结果，当前覆盖达到知识判据；这不证明线上流量、利润或下游渠道资格。',
    assessment: { evidence: [evidence(selector)], flags: [] },
    unavailable_sources: ['production_traffic', 'reconciled_finance', 'operation_history'],
    preview: null,
    preview_reason: 'catalog_scope_not_downstream',
    provider_failure: null,
    operation_history: history(),
    ...overrides,
  }
}
