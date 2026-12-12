import { describe, expect, it } from 'vitest'
import type { Quote, TagSuggestion, TagVerdict } from '@/api/catalog'
import {
  authorizationStatus,
  classificationDiff,
  collectionStatus,
  formatConfidence,
  formatMultiplier,
  formatNominal,
  formatPriceBasis,
  formatRawValue,
  formatTimestamp,
  groupSuggestionsByVerdict,
  lineRowKey,
  listingCounts,
  listingStatus,
  latestSuggestions,
  positiveSuggestionKeys,
  quotePrimary,
  quoteStatus,
  rankLines,
  safeExternalUrl,
  verdictStatus,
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

/** 运行时 JSON 可能给出数字、数组或对象；这里故意绕过类型断言，验证解析器的实值门禁。 */
const rawMultiplier = (value: unknown): string => value as unknown as string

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

  it('接近的大倍率按十进制精确比较，较贵输入在前也排到后面', () => {
    const items = [
      { id: 'dear', quote: quote({ effective_multiplier: '100000000000.000001' }) },
      { id: 'cheap', quote: quote({ effective_multiplier: '100000000000' }) },
    ]
    expect(rankLines(items).map((item) => item.id)).toEqual(['cheap', 'dear'])
  })

  it('数值相同的 0.20 与 0.2 是真正的并列，保留原相对顺序且不改写显示值', () => {
    const items = [
      { id: 'first', quote: quote({ effective_multiplier: '0.20' }) },
      { id: 'second', quote: quote({ effective_multiplier: '0.2' }) },
      { id: 'third', quote: quote({ effective_multiplier: '0.200' }) },
    ]
    const ranked = rankLines(items)
    expect(ranked.map((item) => item.id)).toEqual(['first', 'second', 'third'])
    expect(ranked.map((item) => item.quote.effective_multiplier)).toEqual(['0.20', '0.2', '0.200'])
  })

  it('非字符串倍率不参与排序：数字、数组与可转字符串对象都留在原序后面', () => {
    const items = [
      { id: 'num', quote: quote({ effective_multiplier: rawMultiplier(0.2) }) },
      { id: 'arr', quote: quote({ effective_multiplier: rawMultiplier([0.2]) }) },
      {
        id: 'obj',
        quote: quote({ effective_multiplier: rawMultiplier({ toString: () => '0.2' }) }),
      },
      { id: 'str', quote: quote({ effective_multiplier: '0.3' }) },
      { id: 'high', quote: quote({ effective_multiplier: '0.5' }) },
    ]
    expect(rankLines(items).map((item) => item.id)).toEqual(['str', 'high', 'num', 'arr', 'obj'])
  })

  it('位数不同、小数长度不同的倍率按数值而不是字符串顺序比较，并列保序', () => {
    const ids = ['10', '9', '0.3', '0.25', '0.1', '0.09', '0.30']
    const items = ids.map((id) => ({ id, quote: quote({ effective_multiplier: id }) }))
    expect(rankLines(items).map((item) => item.id)).toEqual([
      '0.09',
      '0.1',
      '0.25',
      '0.3',
      '0.30',
      '9',
      '10',
    ])
  })

  it('后端真实边界：系数上界内可比，超界、补零、空白、指数与超位都不参与排序', () => {
    const max = '79228162514264337593543950335'
    const maxScaled = '7922816251426433759354395033.5'
    const tiny = `0.${'0'.repeat(27)}1`
    const items = [
      { id: 'over', quote: quote({ effective_multiplier: '79228162514264337593543950336' }) },
      { id: 'max', quote: quote({ effective_multiplier: max }) },
      {
        id: 'over-scaled',
        quote: quote({ effective_multiplier: '7922816251426433759354395033.6' }),
      },
      { id: 'max-scaled', quote: quote({ effective_multiplier: maxScaled }) },
      { id: 'nines', quote: quote({ effective_multiplier: '9'.repeat(29) }) },
      { id: 'padded', quote: quote({ effective_multiplier: `${'0'.repeat(100)}0.20` }) },
      { id: 'spaced', quote: quote({ effective_multiplier: ' 0.20' }) },
      { id: 'exp', quote: quote({ effective_multiplier: '1e-3' }) },
      { id: 'wide', quote: quote({ effective_multiplier: `1${'0'.repeat(29)}` }) },
      { id: 'deep', quote: quote({ effective_multiplier: `0.${'0'.repeat(28)}1` }) },
      { id: 'zero', quote: quote({ effective_multiplier: '0' }) },
      { id: 'zero-dec', quote: quote({ effective_multiplier: '0.00' }) },
      { id: 'neg', quote: quote({ effective_multiplier: '-0.5' }) },
      { id: 'tiny', quote: quote({ effective_multiplier: tiny }) },
      { id: 'half', quote: quote({ effective_multiplier: '0.5' }) },
      { id: 'stale', quote: quote({ state: 'stale', effective_multiplier: '0.001' }) },
    ]
    expect(rankLines(items).map((item) => item.id)).toEqual([
      'tiny',
      'half',
      'max-scaled',
      'max',
      'over',
      'over-scaled',
      'nines',
      'padded',
      'spaced',
      'exp',
      'wide',
      'deep',
      'zero',
      'zero-dec',
      'neg',
      'stale',
    ])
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

function suggestion(
  key: string,
  verdict: TagVerdict,
  confidence = 90,
): TagSuggestion {
  return {
    key,
    verdict,
    confidence,
    reason: `${key} 的判定理由`,
    evidence: JSON.stringify({ tag_key: key, group_name: 'Plus' }),
    created_at: '2026-12-01T08:00:00Z',
  }
}

describe('分类与原始字段', () => {
  it('只有 verdict=match 参与建议差异，且建议不改写确认值', () => {
    const suggestions = [
      suggestion('codex_plus', 'match'),
      suggestion('codex_pro', 'no_match'),
      suggestion('codex_max', 'insufficient'),
    ]
    expect(classificationDiff(['codex_plus'], suggestions)).toEqual({
      suggestedOnly: [],
      confirmedOnly: [],
      differs: false,
    })
    expect(classificationDiff(['legacy'], suggestions)).toEqual({
      suggestedOnly: ['codex_plus'],
      confirmedOnly: ['legacy'],
      differs: true,
    })
  })

  it('同一标签以最新建议为准，旧记录不覆盖新结论', () => {
    const suggestions = [
      suggestion('codex_plus', 'match', 90),
      suggestion('codex_plus', 'no_match', 70),
      suggestion('codex_pro', 'no_match'),
    ]
    expect(positiveSuggestionKeys(suggestions)).toEqual(['codex_plus'])
  })

  it('no_match 与 insufficient 不计入正向建议', () => {
    expect(
      positiveSuggestionKeys([
        suggestion('a', 'no_match'),
        suggestion('b', 'insufficient'),
        suggestion('c', 'match'),
      ]),
    ).toEqual(['c'])
  })

  it('建议按 verdict 分组，保留置信度与证据', () => {
    const suggestions = [
      suggestion('a', 'match', 91),
      suggestion('b', 'no_match', 77),
      suggestion('c', 'insufficient', 55),
    ]
    const grouped = groupSuggestionsByVerdict(suggestions)
    expect(grouped.match.map((item) => item.key)).toEqual(['a'])
    expect(grouped.no_match.map((item) => item.key)).toEqual(['b'])
    expect(grouped.insufficient.map((item) => item.key)).toEqual(['c'])
    expect(grouped.match[0]!.evidence).toContain('"tag_key":"a"')
  })

  it('结论文案同时可读', () => {
    expect(verdictStatus('match')).toEqual({ text: '建议匹配', tone: 'success' })
    expect(verdictStatus('no_match')).toEqual({ text: '建议不匹配', tone: 'neutral' })
    expect(verdictStatus('insufficient')).toEqual({ text: '证据不足', tone: 'warning' })
  })

  it('置信度是 0–100 的整数，缺值不猜成 0', () => {
    expect(formatConfidence(0)).toBe('0%')
    expect(formatConfidence(100)).toBe('100%')
    expect(formatConfidence(55.6)).toBe('56%')
    expect(formatConfidence(Number.NaN)).toBe('未提供')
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

describe('来源地址防御', () => {
  it('只把绝对 http/https 且无凭据的地址作为外链', () => {
    expect(safeExternalUrl('https://priceai.cc/x')).toBe('https://priceai.cc/x')
    expect(safeExternalUrl('http://example.com/a?b=1')).toBe('http://example.com/a?b=1')
  })

  it('拒绝 javascript:、data:、相对路径与带 userinfo 的地址', () => {
    expect(safeExternalUrl('javascript:alert(1)')).toBeNull()
    expect(safeExternalUrl('data:text/html,<script>alert(1)</script>')).toBeNull()
    expect(safeExternalUrl('/relative/path')).toBeNull()
    expect(safeExternalUrl('https://user:secret@example.com/x')).toBeNull()
    expect(safeExternalUrl('https://user@example.com/x')).toBeNull()
    expect(safeExternalUrl('   ')).toBeNull()
  })
})

describe('latestSuggestions', () => {
  it('同一标签有多条历史建议时以先出现的最新一条为准，各标签互不影响', () => {
    const make = (key: string, verdict: 'match' | 'no_match', createdAt: string) => ({
      key,
      verdict,
      confidence: 80,
      reason: 'r',
      evidence: 'e',
      created_at: createdAt,
    })
    const result = latestSuggestions([
      make('a', 'no_match', '2026-12-02T00:00:00Z'),
      make('a', 'match', '2026-12-01T00:00:00Z'),
      make('b', 'match', '2026-12-01T00:00:00Z'),
    ])
    expect(result.get('a')?.verdict).toBe('no_match')
    expect(result.get('b')?.verdict).toBe('match')
    expect(result.has('c')).toBe(false)
  })
})
