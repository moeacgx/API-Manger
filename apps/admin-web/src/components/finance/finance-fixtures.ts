// 仅供测试：按 21b6815 的 Rust Serialize 形状构造的纯合成财务响应。
// 不含真实客户、请求正文、密钥、账单或线上实例。

export type Json = Record<string, unknown>

export const SYNTHETIC = 'synthetic'

export function ev(id: string, side: 'downstream' | 'upstream' = 'downstream'): Json {
  return {
    side,
    source: 'finance-fixture',
    instance_id: 'ledger-instance',
    binding_generation: 1,
    record_id: id,
  }
}

export function scope(): Json {
  return {
    instance_id: 'ledger-instance',
    binding_generation: 1,
    channel_id: 'channel-9',
    group_id: 'group-4',
    model: 'request-model',
    purpose: 'chat',
    unit: 'million_tokens',
    window: { start: 100, end: 200 },
  }
}

export function basis(): Json {
  return { scope: scope(), upstream_model: 'upstream-model', currency: 'CNY' }
}

export function total(known: string, expected: number, full: string | null, records = expected): Json {
  return { known_amount: known, known_records: records, expected_records: expected, total: full }
}

export function multiplier(overrides: Json = {}): Json {
  return {
    numerator: '0',
    denominator: '0',
    included_requests: 0,
    eligible_requests: 1,
    minimum_samples: 1,
    value: null,
    state: 'PartialCoverage',
    coverage: null,
    currency: 'CNY',
    benchmark_version: { id: 'fixture-rule', revision: 1 },
    group_id: 'group-4',
    model: 'request-model',
    purpose: 'chat',
    unit: 'million_tokens',
    provenance: SYNTHETIC,
    window: { start: 100, end: 200 },
    real_coverage: null,
    ...overrides,
  }
}

export function requestResult(overrides: Json = {}): Json {
  return {
    evidence: ev('request-1'),
    scope: scope(),
    rule: { id: 'fixture-rule', revision: 1 },
    attempts: 2,
    expected_attempts: 2,
    coverage: 'complete',
    coverage_ratio: '1',
    actual_known_cost: '4',
    reconciled_known_cost: '4',
    revenue: '3',
    actual_cost: '4',
    estimated_cost: '2',
    reconciled_cost: '4',
    reference_cost: null,
    actual_components: { input_miss: '3.00', cache_read: '1.00' },
    estimated_components: { input_miss: '1.8', cache_read: '0.2' },
    bill_evidence: [ev('bill-0', 'upstream'), ev('bill-1', 'upstream')],
    gross_profit: null,
    gross_margin: null,
    // 后端的 ResultBasis 也会被序列化；客户端必须容忍这个额外字段。
    basis: { report_currency: 'CNY', group_id: 'group-4' },
    ...overrides,
  }
}

export function report(overrides: Json = {}): Json {
  return {
    provenance: SYNTHETIC,
    currency: 'CNY',
    window: { start: 100, end: 200 },
    request_count: 1,
    attempt_count: 2,
    revenue: total('3', 1, null),
    actual_cost: total('4', 2, null),
    estimated_cost: total('2', 1, null),
    reconciled_cost: total('4', 2, null),
    gross_profit: null,
    gross_margin: null,
    multiplier: multiplier(),
    requests: [requestResult()],
    issues: [],
    conversions: [],
    advice: [],
    ...overrides,
  }
}

/** 与 apps/api-server/tests/finance.rs 的真实 HTTP 结果同形：未封窗，只有已知小计。 */
/**
 * #18 本地观察投影：Basis/窗口与 insufficientDetail 精确同源，来源独立命名。
 * 只含上游/渠道聚合计数，没有金额、账单或试测结论。
 */
export function trafficView(observation: Json = {}, view: Json = {}): Json {
  return {
    observation: {
      basis: basis(),
      evidence: {
        side: 'downstream',
        source: 'traffic-observation:fixture',
        instance_id: 'ledger-instance',
        binding_generation: 1,
        record_id: 'observation-1',
      },
      received_at: 1_799_999_500,
      window: { start: 100, end: 200 },
      upstream_calls: 10,
      upstream_status_samples: 8,
      upstream_429: 2,
      failed_attempts: 1,
      channel_attempts: 12,
      conflicting: false,
      stale: false,
      trial_passed: false,
      ...observation,
    },
    complete: false,
    stable_sample: false,
    suitability: 'aggregate_only',
    ...view,
  }
}

export function insufficientDetail(target = 'finance-target', overrides: Json = {}): Json {
  return {
    target,
    basis: basis(),
    authorization_revision: 1,
    provenance: SYNTHETIC,
    as_of: 1_800_000_000,
    updated_at: 1_799_999_000,
    frozen_at: 200,
    watermark: 200,
    scope_complete: false,
    state: 'Insufficient',
    report: report(),
    evidence: [ev('request-1'), ev('attempt-failed'), ev('attempt-success'), ev('bill-0', 'upstream'), ev('bill-1', 'upstream')],
    traffic: null,
    suggestions: [
      {
        kind: 'ReviewCoverage',
        reason: 'missing_stale_or_unclosed_financial_evidence',
        evidence: [ev('request-1')],
        window: { start: 100, end: 200 },
        requires_human_review: true,
      },
    ],
    ...overrides,
  }
}

/** 封窗完整的合成样本（引擎层的“完整合成账单”场景：收入 3、预计 2、实付 4、毛利 -1）。 */
export function completeDetail(target = 'finance-target', overrides: Json = {}): Json {
  return insufficientDetail(target, {
    scope_complete: true,
    state: 'Complete',
    report: report({
      revenue: total('3', 1, '3'),
      actual_cost: total('4', 2, '4'),
      estimated_cost: total('2', 1, '2'),
      reconciled_cost: total('4', 2, '4'),
      gross_profit: '-1',
      gross_margin: '-0.3333333333333333333333333333',
      multiplier: multiplier({
        numerator: '4',
        denominator: '2',
        included_requests: 1,
        value: '2',
        state: 'Complete',
        coverage: '1',
        real_coverage: null,
      }),
      requests: [requestResult({ gross_profit: '-1', gross_margin: '-0.3333333333333333333333333333' })],
    }),
    suggestions: [
      {
        kind: 'ReviewLoss',
        reason: 'confirmed_cost_exceeds_final_revenue',
        evidence: [ev('request-1')],
        window: { start: 100, end: 200 },
        requires_human_review: true,
      },
    ],
    ...overrides,
  })
}

export function noRecordsDetail(target = 'finance-target'): Json {
  return insufficientDetail(target, {
    state: 'NoRecords',
    report: null,
    evidence: [],
    updated_at: 0,
    frozen_at: 0,
    watermark: 0,
  })
}

export function choice(selector: string, overrides: Json = {}): Json {
  return {
    selector,
    instance_label: 'Synthetic instance',
    group_label: 'group-4',
    requested_model_label: `model-${selector}`,
    purpose: 'chat',
    billing_unit: 'million_tokens',
    currency: 'CNY',
    comparison_window: { start: 100, end: 200 },
    ...overrides,
  }
}

export function targetPage(selectors: string[], nextCursor: string | null = null): Json {
  return { items: selectors.map((selector) => choice(selector)), next_cursor: nextCursor }
}

export function homePayload(details: Json[]): Json {
  return { as_of: 1_800_000_000, items: details }
}
