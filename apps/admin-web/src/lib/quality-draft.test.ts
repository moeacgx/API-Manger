import { describe, expect, it } from 'vitest'
import type { LineItem } from '@/api/catalog'
import {
  buildSpec,
  draftFromSpec,
  emptyDraft,
  selectionFromLine,
  type PlanDraft,
} from '@/lib/quality-draft'

// 校验规则必须与 crates/quality-jobs/src/domain.rs 的 PlanSpec::validate 一致。
// 名称上限按 UTF-8 字节，不是字符数。

function line(overrides: Partial<LineItem> = {}): LineItem {
  return {
    id: 'line-1',
    model_key: 'gpt-x',
    model_name: 'GPT X',
    listed: true,
    quote: {
      state: 'unverified',
      nominal_multiplier: null,
      effective_multiplier: null,
      currency: null,
      billing_unit: null,
      checked_at: null,
    },
    site_id: 'site-1',
    site_name: '站点一',
    group_id: 'group-1',
    group_name: '分组一',
    category_key: '',
    confirmed_tag_keys: [],
    ...overrides,
  }
}

function draftWithSelection(): PlanDraft {
  const draft = emptyDraft()
  draft.name = '文本可用性与缓存'
  draft.selections = [selectionFromLine(line())]
  return draft
}

describe('buildSpec：合法草稿', () => {
  it('把默认测项与预算转成服务端字段', () => {
    const result = buildSpec(draftWithSelection())
    expect(result.ok).toBe(true)
    if (!result.ok) return
    const spec = result.spec
    expect(spec.enabled).toBe(false)
    expect(spec.selections).toHaveLength(1)
    expect(spec.selections[0]!.line_id).toBe('line-1')
    expect(spec.selections[0]!.group_id).toBe('group-1')
    expect(spec.selections[0]!.checks.map((check) => check.kind)).toEqual([
      'availability',
      'candy',
      'cache_stability',
    ])
    expect(spec.selections[0]!.checks.every((check) => check.required)).toBe(true)
    expect(spec.rounds).toBe(3)
    expect(spec.periodic_seconds).toBeNull()
    expect(spec.cache_policy).toEqual({ minimum_hits: 1, maximum_latency_ms: 2000 })
    expect(spec.plan_budget.requests).toBe(300)
  })

  it('可选测项不带 required，且不提交未使用的测项', () => {
    const draft = draftWithSelection()
    const checks = draft.selections[0]!.checks
    const candy = checks.find((check) => check.kind === 'candy')!
    candy.mode = 'optional'
    const veridrop = checks.find((check) => check.kind === 'veridrop')!
    veridrop.mode = 'required'

    const result = buildSpec(draft)
    expect(result.ok).toBe(true)
    if (!result.ok) return
    const kinds = result.spec.selections[0]!.checks.map((check) => check.kind)
    expect(kinds).toContain('veridrop')
    expect(result.spec.selections[0]!.checks.find((check) => check.kind === 'candy')!.required).toBe(
      false,
    )
    expect(result.warnings.some((warning) => warning.includes('尚未接线'))).toBe(true)
  })

  it('缓存策略关闭时提交 null，而不是零门槛', () => {
    const draft = draftWithSelection()
    draft.cache_enabled = false
    const result = buildSpec(draft)
    expect(result.ok).toBe(true)
    if (result.ok) expect(result.spec.cache_policy).toBeNull()
  })

  it('留空的周期表示仅手动；合法周期保留整数', () => {
    const draft = draftWithSelection()
    draft.periodic_seconds = '3600'
    const result = buildSpec(draft)
    expect(result.ok).toBe(true)
    if (result.ok) expect(result.spec.periodic_seconds).toBe(3600)
  })
})

describe('buildSpec：服务端边界', () => {
  it('名称按 UTF-8 字节限制 200，而不是字符数', () => {
    const draft = draftWithSelection()
    draft.name = '测'.repeat(66) // 198 字节
    expect(buildSpec(draft).ok).toBe(true)
    draft.name = '测'.repeat(67) // 201 字节
    const result = buildSpec(draft)
    expect(result.ok).toBe(false)
    if (!result.ok) expect(result.errors[0]!.field).toBe('name')
  })

  it('轮次、间隔、并发、请求数与超时都按服务端范围拒绝', () => {
    const cases: { field: string; apply: (draft: PlanDraft) => void }[] = [
      { field: 'rounds', apply: (draft) => (draft.rounds = '0') },
      { field: 'rounds', apply: (draft) => (draft.rounds = '21') },
      { field: 'interval_seconds', apply: (draft) => (draft.interval_seconds = '0') },
      { field: 'interval_seconds', apply: (draft) => (draft.interval_seconds = '86401') },
      { field: 'maximum_concurrency', apply: (draft) => (draft.maximum_concurrency = '9') },
      { field: 'round_requests', apply: (draft) => (draft.round_requests = '0') },
      { field: 'round_timeout_seconds', apply: (draft) => (draft.round_timeout_seconds = '56') },
      { field: 'request_timeout_seconds', apply: (draft) => (draft.request_timeout_seconds = '11') },
      { field: 'periodic_seconds', apply: (draft) => (draft.periodic_seconds = '30') },
      { field: 'minimum_observation_seconds', apply: (draft) => (draft.minimum_observation_seconds = '604801') },
    ]
    for (const testCase of cases) {
      const draft = draftWithSelection()
      testCase.apply(draft)
      const result = buildSpec(draft)
      expect(result.ok, testCase.field).toBe(false)
      if (!result.ok) {
        expect(result.errors.some((error) => error.field === testCase.field)).toBe(true)
      }
    }
  })

  it('样本观察时长不能超过整轮时限', () => {
    const draft = draftWithSelection()
    draft.round_timeout_seconds = '10'
    draft.sample_observation_ms = '10001'
    const result = buildSpec(draft)
    expect(result.ok).toBe(false)
    if (!result.ok) {
      expect(result.errors.some((error) => error.field === 'sample_observation_ms')).toBe(true)
    }
  })

  it('每条线路至少一个测项且至少一个必测', () => {
    const none = draftWithSelection()
    for (const check of none.selections[0]!.checks) check.mode = 'off'
    const noneResult = buildSpec(none)
    expect(noneResult.ok).toBe(false)

    const optional = draftWithSelection()
    for (const check of optional.selections[0]!.checks) check.mode = 'optional'
    const optionalResult = buildSpec(optional)
    expect(optionalResult.ok).toBe(false)
  })

  it('最小样本数必须落在 1 到样本数之间，样本数最多 32', () => {
    const draft = draftWithSelection()
    const availability = draft.selections[0]!.checks.find(
      (check) => check.kind === 'availability',
    )!
    availability.samples = '1'
    availability.minimum_samples = '2'
    expect(buildSpec(draft).ok).toBe(false)

    availability.minimum_samples = '1'
    availability.samples = '33'
    expect(buildSpec(draft).ok).toBe(false)
  })

  it('预算必须为正整数', () => {
    const draft = draftWithSelection()
    draft.plan_budget.requests = '0'
    const result = buildSpec(draft)
    expect(result.ok).toBe(false)
    if (!result.ok) {
      expect(result.errors.some((error) => error.field === 'plan_budget.requests')).toBe(true)
    }
  })

  it('同一线路不能重复，最多 32 条', () => {
    const duplicate = draftWithSelection()
    duplicate.selections.push(selectionFromLine(line()))
    const duplicateResult = buildSpec(duplicate)
    expect(duplicateResult.ok).toBe(false)
    if (!duplicateResult.ok) {
      expect(duplicateResult.errors.some((error) => error.field === 'selection.line-1')).toBe(true)
    }

    const many = draftWithSelection()
    many.selections = Array.from({ length: 33 }, (_, index) =>
      selectionFromLine(line({ id: `line-${index}`, group_id: `group-${index}` })),
    )
    const manyResult = buildSpec(many)
    expect(manyResult.ok).toBe(false)
    if (!manyResult.ok) {
      expect(manyResult.errors.some((error) => error.field === 'selections')).toBe(true)
    }
  })

  it('名称与键的字符集规则', () => {
    const draft = draftWithSelection()
    draft.name = '换\n行'
    expect(buildSpec(draft).ok).toBe(false)
  })
})

describe('draftFromSpec：编辑不丢字段', () => {
  it('spec → draft → spec 保留全部取值与必测/可选模式', () => {
    const draft = draftWithSelection()
    draft.name = '往返方案'
    draft.enabled = true
    draft.rounds = '5'
    draft.periodic_seconds = '600'
    draft.cache_minimum_hits = '2'
    draft.cache_maximum_latency_ms = '1500'
    const optional = draft.selections[0]!.checks.find((check) => check.kind === 'candy')!
    optional.mode = 'optional'

    const built = buildSpec(draft)
    expect(built.ok).toBe(true)
    if (!built.ok) return

    const restored = draftFromSpec(built.spec)
    const rebuilt = buildSpec(restored)
    expect(rebuilt.ok).toBe(true)
    if (rebuilt.ok) expect(rebuilt.spec).toEqual(built.spec)
  })
})

describe('目录行转换', () => {
  it('使用服务端 line_id/group_id，并带上展示名称', () => {
    const selection = selectionFromLine(line({ id: 'L9', group_id: 'G9' }))
    expect(selection.line_id).toBe('L9')
    expect(selection.group_id).toBe('G9')
    expect(selection.model_name).toBe('GPT X')
    expect(selection.site_name).toBe('站点一')
    expect(selection.checks).toHaveLength(7)
  })
})
