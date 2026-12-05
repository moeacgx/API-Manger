// 仅供测试：按 apps/api-server/src/operations_home.rs 与 tests/operations_home.rs 的
// Serialize 形状构造的纯合成响应；不含真实站点、任务或凭据。

export type Json = Record<string, unknown>

export const AS_OF = '2026-12-03T12:00:00.123456Z'
export const SCOPE = { category_key: 'codex', model_key: 'fixture-model' }

export function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

export function job(id = 'ready-job', overrides: Json = {}): Json {
  return {
    job_id: id,
    rule_id: 'home-rule',
    rule_version: 1,
    instance_id: 7,
    line_id: 'line-1',
    state: 'ready_to_review',
    provenance: 'simulated_rule_preflight',
    ...overrides,
  }
}

/** 1 条返回 + 3 条省略 = 扫描 4：返回条数不是待审批总数。 */
export function pending(overrides: Json = {}): Json {
  return {
    state: 'ready_to_review',
    items: [job()],
    scanned: 4,
    truncated: false,
    omitted: 3,
    reason: 'stale_ineligible_or_unresolved_omitted',
    ...overrides,
  }
}

export function price(overrides: Json = {}): Json {
  return {
    site_id: 'site-1',
    group_id: 'group-1',
    line_id: 'line-1',
    quote_id: 'quote-1',
    effective_multiplier: '0.2',
    checked_at: '2026-12-03T11:58:00.000000Z',
    ...overrides,
  }
}

export function saved(overrides: Json = {}): Json {
  return {
    source: 'catalog_current_quotes',
    selection: 'groups_under_saved_sites',
    category_key: 'codex',
    model_key: 'fixture-model',
    currency: 'CNY',
    billing_unit: 'token_reference',
    as_of: AS_OF,
    scanned: 2,
    comparable: 1,
    excluded: 1,
    truncated: false,
    scope_complete: true,
    minimum_comparable: price(),
    ...overrides,
  }
}

export function recentListing(overrides: Json = {}): Json {
  return {
    state: 'unavailable',
    reason: 'verified_first_publication_source_missing',
    provenance: 'catalog_listing_state_only',
    historic_coverage: 'unknown',
    ...overrides,
  }
}

export const WINDOW_START = '2026-11-03T12:00:00.123456Z'

export function digest(n: number): string {
  return n.toString(16).padStart(64, '0')
}

/** 已验真发布事件：只含后端白名单的 11 个字段，不含金额、价格或原始证明。 */
export function publication(overrides: Json = {}): Json {
  return {
    site_id: 'site-1',
    group_id: 'group-1',
    event_id: 'event-a',
    source: 'publisher_ledger',
    classification: 'verified_publication',
    occurred_at: '2026-12-02T09:00:00.000000Z',
    recorded_at: '2026-12-02T09:00:05.000000Z',
    generation: 1,
    predecessor: 'event-0',
    evidence_digest: digest(1),
    currently_available: true,
    ...overrides,
  }
}

/** 三种分类各一条（按发生时间降序）：首次发布、已验真发布、重新上架（下架后仍可见但不可用）。 */
export function publicationItems(): Json[] {
  return [
    publication({ classification: 'first_publication' }),
    publication({
      group_id: 'group-2',
      event_id: 'event-b',
      occurred_at: '2026-12-01T08:00:00.000000Z',
      recorded_at: '2026-12-01T08:00:05.000000Z',
      evidence_digest: digest(2),
    }),
    publication({
      site_id: 'site-2',
      group_id: 'group-3',
      event_id: 'event-c',
      classification: 'relist',
      generation: 2,
      occurred_at: '2026-11-20T08:00:00.000000Z',
      recorded_at: '2026-11-20T08:00:05.000000Z',
      evidence_digest: digest(3),
      currently_available: false,
    }),
  ]
}

/** 扫描 5 个分组：3 个有窗口内证明（items=3），1 个来源授权但无窗口内证明，1 个无授权来源；
 *  without_window_proof = 2（无源 + 无证明），proof_count = 5-2 = 3 = items.length。 */
export function availableRecent(overrides: Json = {}): Json {
  return {
    state: 'available',
    reason: null,
    provenance: 'verified_publication_ledger',
    historic_coverage: 'unknown',
    selection: 'groups_under_saved_sites',
    category_key: 'codex',
    model_key: 'fixture-model',
    window_start: WINDOW_START,
    window_end: AS_OF,
    as_of: AS_OF,
    limit: 20,
    scope_limit: 200,
    scanned: 5,
    authorized_sources: 4,
    without_window_proof: 2,
    scope_complete: true,
    truncated: false,
    items: publicationItems(),
    ...overrides,
  }
}

export function homePayload(overrides: Json = {}): Json {
  return {
    schema_version: 'operations.home.v1',
    as_of: AS_OF,
    pending_approvals: pending(),
    saved_site_groups: saved(),
    recent_listing: recentListing(),
    ...overrides,
  }
}

/** 目录线路行（只含选择范围会用到的字段加少量展示字段）。 */
export function line(category: string | null, model: string, overrides: Json = {}): Json {
  return {
    id: `line-${model}`,
    model_key: model,
    model_name: model,
    listed: true,
    site_id: 'site-1',
    site_name: '虚构站',
    group_id: 'group-1',
    group_name: '虚构组',
    group_listed: true,
    collection_state: 'collected',
    authorization_state: 'authorized',
    category_key: category,
    confirmed_tag_keys: [],
    quote: {
      state: 'comparable',
      nominal_multiplier: '2',
      effective_multiplier: '0.2',
      currency: 'CNY',
      billing_unit: 'token_reference',
      checked_at: AS_OF,
    },
    ...overrides,
  }
}

/** 同源 GET /intake/jobs/{id} 的合成详情：默认与 pending() 里的 job() 身份一致。 */
export function intakeJobDetail(overrides: Json = {}): Json {
  return {
    id: 'ready-job',
    source: 'rule',
    rule_id: 'home-rule',
    rule_version: 1,
    rule_snapshot: null,
    candidate: {
      line_id: 'line-1',
      site_id: 'site-1',
      group_id: 'group-1',
      model_key: 'fixture-model',
      model_name: 'Fixture Model',
      site_name: 'Fixture Site',
      group_name: 'Fixture Group',
    },
    max_multiplier: '0.30',
    effective_multiplier: '0.20',
    plan: { key: 'm1_simulation', version: 1, executor: 'deterministic_simulation', rounds: 3, checks: ['availability'] },
    created_at: '2026-12-03T11:00:00Z',
    status: 'passed_pending_confirmation',
    completed_rounds: 3,
    reasons: [],
    conflicts: [],
    simulated: true,
    label: '模拟执行结果',
    evidence: [],
    ...overrides,
  }
}

export function linesPage(items: Json[], page = 1, total = items.length, limit = 100): Json {
  return { items, total, page, limit }
}
