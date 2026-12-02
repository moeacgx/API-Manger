import { describe, expect, it } from 'vitest'
import type { Quote } from '@/api/catalog'
import {
  authorizationStatus,
  classificationDiff,
  collectionStatus,
  formatMultiplier,
  formatNominal,
  formatPriceBasis,
  formatRawValue,
  formatTimestamp,
  lineRowKey,
  listingCounts,
  listingStatus,
  quotePrimary,
  quoteStatus,
  rankLines,
} from './catalog-format'

function quote(overrides: Partial<Quote> = {}): Quote {
  return {
    state: 'comparable',
    nominal_multiplier: '2.00',
    effective_multiplier: '0.20',
    currency: 'CNY',
    billing_unit: '1M tokens',
    checked_at: '2026-12-01T08:00:00Z',
    ...overrides,
  }
}

describe('报价口径', () => {
  it('折算倍率优先，标称倍率与币种/单位只作解释', () => {
    const value = quote()
    expect(quotePrimary(value)).toEqual({ value: '0.20×', gap: null })
    expect(formatNominal(value)).toBe('标称 2.00×')
    expect(formatPriceBasis(value)).toBe('CNY · 1M tokens')
  })

  it('缺折算倍率时给原因，不用 0 或标称倍率顶替', () => {
    expect(quotePrimary(quote({ effective_multiplier: null }))).toEqual({
      value: null,
      gap: '折算倍率待核对',
    })
    expect(quotePrimary(quote({ state: 'unverified' }))).toEqual({
      value: null,
      gap: '报价待核对',
    })
    expect(quotePrimary(quote({ state: 'stale' }))).toEqual({
      value: null,
      gap: '报价已过期',
    })
    expect(quotePrimary(quote({ state: 'incomparable' }))).toEqual({
      value: null,
      gap: '无可比计费口径',
    })
  })

  it('倍率只接受十进制字符串；空值、非数字不显示为数值', () => {
    expect(formatMultiplier('0.20')).toBe('0.20×')
    expect(formatMultiplier('')).toBeNull()
    expect(formatMultiplier(null)).toBeNull()
    expect(formatMultiplier('n/a')).toBeNull()
  })

  it('金额口径缺币种或单位时显示为待核对', () => {
    expect(formatPriceBasis(quote({ currency: null }))).toBeNull()
    expect(formatPriceBasis(quote({ billing_unit: null }))).toBeNull()
    expect(formatPriceBasis(quote({ currency: '', billing_unit: ' ' }))).toBeNull()
  })

  it('状态同时给出文字与语义色调', () => {
    expect(quoteStatus('comparable')).toEqual({ text: '可比报价', tone: 'success' })
    expect(quoteStatus('unverified')).toEqual({ text: '待核对', tone: 'warning' })
    expect(quoteStatus('stale')).toEqual({ text: '资料过期', tone: 'warning' })
    expect(quoteStatus('incomparable')).toEqual({ text: '无可比口径', tone: 'neutral' })

    expect(collectionStatus('collected').text).toBe('已收录')
    expect(collectionStatus('uncollected').text).toBe('未收录')
    expect(authorizationStatus('authorized').text).toBe('已授权')
    expect(authorizationStatus('expired').text).toBe('授权过期')
    expect(authorizationStatus('unconfigured').text).toBe('未配置接入')
    expect(listingStatus(true).text).toBe('已上架')
    expect(listingStatus(false).text).toBe('未上架')
  })
})

describe('排序与计数', () => {
  it('只有可比且有值的线路按倍率升序，缺项保持原序排在最后', () => {
    const items = [
      { id: 'gap-null', quote: quote({ effective_multiplier: null }) },
      { id: 'high', quote: quote({ effective_multiplier: '0.60' }) },
      { id: 'stale', quote: quote({ state: 'stale', effective_multiplier: '0.01' }) },
      { id: 'low', quote: quote({ effective_multiplier: '0.20' }) },
      { id: 'mid', quote: quote({ effective_multiplier: '0.30' }) },
    ]

    expect(rankLines(items).map((item) => item.id)).toEqual([
      'low',
      'mid',
      'high',
      'gap-null',
      'stale',
    ])
  })

  it('不把空值当成 0 排到最低', () => {
    const items = [
      { id: 'unknown', quote: quote({ effective_multiplier: null }) },
      { id: 'real', quote: quote({ effective_multiplier: '0.50' }) },
    ]
    const ranked = rankLines(items)
    expect(ranked[0]!.id).toBe('real')
    expect(ranked[1]!.id).toBe('unknown')
  })

  it('已上架线路单独统计，收录与授权不参与推断', () => {
    expect(listingCounts([{ listed: true }, { listed: false }, { listed: true }])).toEqual({
      listed: 2,
      total: 3,
    })
  })

  it('同名模型来自不同站点或分组时行标识保持独立', () => {
    const base = { id: 'line-1', model_key: 'gpt-5', group_id: 'g1', site_id: 's1' }
    expect(lineRowKey(base as never)).toBe('s1:g1:line-1')
    expect(lineRowKey({ ...base, site_id: 's2' } as never)).not.toBe(lineRowKey(base as never))
  })
})

describe('分类与原始字段', () => {
  it('建议与确认分开比较，不合并', () => {
    expect(classificationDiff(['codex_plus'], ['codex_plus'])).toEqual({
      suggestedOnly: [],
      confirmedOnly: [],
      differs: false,
    })
    expect(classificationDiff(['a'], ['b', 'c'])).toEqual({
      suggestedOnly: ['b', 'c'],
      confirmedOnly: ['a'],
      differs: true,
    })
  })

  it('原始字段空值显示未提供，真实 0 仍是 0', () => {
    expect(formatRawValue(null)).toBe('未提供')
    expect(formatRawValue(undefined)).toBe('未提供')
    expect(formatRawValue('')).toBe('未提供')
    expect(formatRawValue(0)).toBe('0')
    expect(formatRawValue(false)).toBe('false')
    expect(formatRawValue(['a', 'b'])).toBe('a、b')
    expect(formatRawValue({ note: 'x' })).toBe('{"note":"x"}')
  })

  it('时间缺失或非法时显示未记录', () => {
    expect(formatTimestamp(null)).toBe('未记录')
    expect(formatTimestamp('not-a-date')).toBe('未记录')
    expect(formatTimestamp('2026-12-01T08:00:00Z')).not.toBe('未记录')
  })
})
