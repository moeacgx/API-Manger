import { describe, expect, it } from 'vitest'
import type { Quote } from '@/api/catalog'
import {
  STABLE_RANKING_NOTICE,
  analysisDecisionStatus,
  fetchStateCopy,
  lowRateComparisons,
  receiptStatusCopy,
  siteInitial,
  sourceFieldText,
} from './discovery-format'

function quote(value: string | null, over: Partial<Quote> = {}): Quote {
  return {
    state: value === null ? 'unverified' : 'comparable',
    nominal_multiplier: '2',
    effective_multiplier: value,
    currency: 'CNY',
    billing_unit: 'token_reference',
    checked_at: '2026-12-01T08:00:00Z',
    ...over,
  }
}

function line(id: string, model: string, q: Quote) {
  return { id, model_key: model, model_name: model.toUpperCase(), quote: q }
}

describe('低倍率比较', () => {
  it('同模型、同币种与计费口径、报价可比的线路才参与，按折算倍率从低到高', () => {
    const groups = lowRateComparisons([
      line('a', 'gpt-5', quote('0.6')),
      line('b', 'gpt-5', quote('0.2')),
      line('c', 'gpt-5', quote('0.4')),
    ])
    expect(groups).toHaveLength(1)
    expect(groups[0]!.modelKey).toBe('gpt-5')
    expect(groups[0]!.lines.map((entry) => entry.id)).toEqual(['b', 'c', 'a'])
    expect(groups[0]!.basis).toBe('CNY · token_reference')
  })

  it('待核对、过期、无可比口径或缺币种单位的线路不参与，也不会被当成 0', () => {
    const groups = lowRateComparisons([
      line('a', 'gpt-5', quote('0.6')),
      line('b', 'gpt-5', quote('0.5')),
      line('c', 'gpt-5', quote(null)),
      line('d', 'gpt-5', quote('0.1', { state: 'stale' })),
      line('e', 'gpt-5', quote('0.1', { state: 'incomparable' })),
      line('f', 'gpt-5', quote('0.1', { currency: null })),
      line('g', 'gpt-5', quote('0.1', { billing_unit: ' ' })),
    ])
    expect(groups[0]!.lines.map((entry) => entry.id)).toEqual(['b', 'a'])
  })

  it('口径不同的线路不互相比较；只剩一条时不出比较结果', () => {
    expect(
      lowRateComparisons([
        line('a', 'gpt-5', quote('0.6')),
        line('b', 'gpt-5', quote('0.2', { currency: 'USD' })),
      ]),
    ).toEqual([])
  })

  it('不同模型各自成组，互不比较', () => {
    const groups = lowRateComparisons([
      line('a', 'gpt-5', quote('0.6')),
      line('b', 'gpt-5', quote('0.5')),
      line('c', 'claude-x', quote('0.1')),
    ])
    expect(groups.map((entry) => entry.modelKey)).toEqual(['gpt-5'])
  })

  it('没有真实下游样本，不生成稳定性排行', () => {
    expect(STABLE_RANKING_NOTICE).toContain('没有')
    expect(STABLE_RANKING_NOTICE).toContain('稳定')
  })
})

describe('分析结论状态', () => {
  const decision = { verdict: 'match', confidence: 92 } as const

  it('三态各有文字，置信度取整数百分比', () => {
    expect(analysisDecisionStatus(decision, false).text).toBe('建议匹配 · 置信度 92%')
    expect(analysisDecisionStatus({ verdict: 'no_match', confidence: 70 }, false).text).toBe(
      '建议不匹配 · 置信度 70%',
    )
    expect(analysisDecisionStatus({ verdict: 'insufficient', confidence: 0 }, false).text).toBe(
      '证据不足',
    )
  })

  it('过期的结论一律标为已过期，不再显示为当前建议', () => {
    const status = analysisDecisionStatus(decision, true)
    expect(status.text).toContain('已过期')
    expect(status.tone).toBe('warning')
  })
})

describe('来源状态文案', () => {
  it('回执状态：只有 success 才是成功，其余原样说明', () => {
    expect(receiptStatusCopy('success').tone).toBe('success')
    expect(receiptStatusCopy('rate_limited').text).toBe('被限流')
    expect(receiptStatusCopy('missing_permission').text).toBe('缺少许可')
    expect(receiptStatusCopy('disabled').text).toBe('来源已禁用')
    expect(receiptStatusCopy('forbidden').text).toBe('来源拒绝访问')
    expect(receiptStatusCopy('invalid_data').text).toBe('数据不合格')
    expect(receiptStatusCopy('failed').tone).toBe('danger')
  })

  it('刷新状态：reserved、unknown、blocked_unknown 都说明为等待核对', () => {
    for (const state of ['reserved', 'unknown', 'blocked_unknown'] as const) {
      expect(fetchStateCopy(state).text).toContain('等待核对')
    }
    expect(fetchStateCopy('succeeded').text).toBe('刷新已完成')
    expect(fetchStateCopy('rate_limited').text).toBe('被限流')
  })
})

describe('来源字段与首字回退', () => {
  it('缺项显示未公开／待核对，不当作 0', () => {
    expect(sourceFieldText({ state: 'not_published', value: null, source_url: null, captured_at: null })).toBe(
      '未公开／待核对',
    )
    expect(sourceFieldText({ state: 'reported', value: '0.5', source_url: null, captured_at: null })).toBe('0.5')
    expect(sourceFieldText({ state: 'reported', value: null, source_url: null, captured_at: null })).toBe(
      '未公开／待核对',
    )
  })

  it('站名首字：去空白、取第一个字符，空名称用问号', () => {
    expect(siteInitial('  dragonAPI')).toBe('D')
    expect(siteInitial('龙站')).toBe('龙')
    expect(siteInitial('   ')).toBe('?')
  })
})
