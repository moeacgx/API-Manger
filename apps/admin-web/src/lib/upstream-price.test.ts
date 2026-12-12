import { describe, expect, it } from 'vitest'
import type { DiscoverySource, SourceField, SourceHistoryItem } from '@/api/sources'
import { capabilitySourceId, upstreamReferencePrices } from './upstream-price'

const authorized: DiscoverySource = {
  id: 'approved_origin',
  kind: 'original_new_api',
  enabled: true,
  permission_configured: true,
  acquisition: 'server_fetch',
  refresh_available: true,
  icon_available: false,
}

function field(value: unknown, state = 'reported'): SourceField {
  return { state, value, source_url: 'https://origin.example/pricing', captured_at: '2026-12-05T08:00:00Z' }
}

function model(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    name: 'Gemini Pro',
    price: '1.28',
    currency: 'CNY',
    billing_unit: '百万输入 Token',
    ...over,
  }
}

function item(
  snapshotId: string,
  models: unknown[],
  over: Partial<SourceHistoryItem> & { fieldState?: string } = {},
): SourceHistoryItem {
  const { fieldState = 'reported', ...rest } = over
  return {
    source_id: 'discovery:approved_origin',
    stable_id: 'st1',
    snapshot_id: snapshotId,
    url: 'https://origin.example/pricing',
    captured_at: '2026-12-05T08:00:00Z',
    review_required: false,
    raw_snapshot: {
      claimed_entry_url: null,
      projection: 'catalog.source.v1',
      fields: { declared_models: field(models, fieldState) },
    },
    ...rest,
  }
}

describe('上游参考价：来源与字段门槛', () => {
  it('已授权来源的 reported 条目按模型排序，带来源、币种、口径与快照时间', () => {
    const prices = upstreamReferencePrices(
      [
        item('n2', [model({ name: 'Zeta' }), model()]),
        { ...item('n1', [model({ name: 'Alpha', price: '0.9' })]), captured_at: '2026-12-04T08:00:00Z' },
      ],
      [authorized],
    )

    expect(prices.map((entry) => entry.modelName)).toEqual(['Alpha', 'Gemini Pro', 'Zeta'])
    expect(prices[1]).toEqual({
      key: 'n2:1',
      sourceId: 'approved_origin',
      modelName: 'Gemini Pro',
      price: '1.28',
      currency: 'CNY',
      billingUnit: '百万输入 Token',
      capturedAt: '2026-12-05T08:00:00Z',
      url: 'https://origin.example/pricing',
    })
  })

  it('未启用、许可未登记或不在能力清单里的来源一律不取', () => {
    const items = [item('n1', [model()])]
    expect(upstreamReferencePrices(items, [])).toEqual([])
    expect(upstreamReferencePrices(items, [{ ...authorized, enabled: false }])).toEqual([])
    expect(upstreamReferencePrices(items, [{ ...authorized, permission_configured: false }])).toEqual([])
    expect(upstreamReferencePrices(items, [{ ...authorized, id: 'other_source' }])).toEqual([])
  })

  it('待核对、未公开或值不是数组的快照不产生记录', () => {
    expect(upstreamReferencePrices([item('n1', [model()], { review_required: true })], [authorized])).toEqual([])
    expect(upstreamReferencePrices([item('n1', [model()], { fieldState: 'not_published' })], [authorized])).toEqual([])
    expect(upstreamReferencePrices([item('n1', { name: 'x' } as unknown as unknown[])], [authorized])).toEqual([])
  })

  it('model、price、currency、billing_unit 任一不明确就跳过，不补 0 也不猜币种或口径', () => {
    const prices = upstreamReferencePrices(
      [
        item('n1', [
          model({ price: null }),
          model({ currency: null }),
          model({ billing_unit: '' }),
          model({ name: '   ' }),
          model({ price: '0' }),
          model({ price: '-1.28' }),
          model({ price: '1.2e3' }),
          model({ price: 1.28 }),
          model(),
        ]),
      ],
      [authorized],
    )

    expect(prices).toHaveLength(1)
    expect(prices[0]!.price).toBe('1.28')
  })

  it('前后空白不参与比较但原值不改写', () => {
    const prices = upstreamReferencePrices([item('n1', [model({ price: ' 1.28 ' })])], [authorized])
    expect(prices[0]!.price).toBe('1.28')
  })
})

describe('上游参考价：不合并不同比例或时点', () => {
  it('同一模型的两种已记录价格都保留，各带自己的快照时间，不取最低值', () => {
    const prices = upstreamReferencePrices(
      [
        item('n2', [model({ price: '1.28' })]),
        { ...item('n1', [model({ price: '1.05' })]), captured_at: '2026-12-04T08:00:00Z' },
      ],
      [authorized],
    )

    expect(prices.map((entry) => [entry.price, entry.capturedAt])).toEqual([
      ['1.28', '2026-12-05T08:00:00Z'],
      ['1.05', '2026-12-04T08:00:00Z'],
    ])
  })

  it('相同来源与相同数值的重复快照只保留最新一条', () => {
    const prices = upstreamReferencePrices(
      [
        item('n2', [model()]),
        { ...item('n1', [model()]), captured_at: '2026-12-04T08:00:00Z' },
      ],
      [authorized],
    )

    expect(prices).toHaveLength(1)
    expect(prices[0]!.capturedAt).toBe('2026-12-05T08:00:00Z')
  })

  it('没有已授权来源或没有记录时返回空数组，不合成占位价格', () => {
    expect(upstreamReferencePrices([], [authorized])).toEqual([])
    expect(upstreamReferencePrices([item('n1', [], { fieldState: 'not_published' })], [authorized])).toEqual([])
  })
})

describe('来源标识归一', () => {
  it('只去掉 discovery: 前缀，其它字符保持原样', () => {
    expect(capabilitySourceId('discovery:approved_origin')).toBe('approved_origin')
    expect(capabilitySourceId('approved_origin')).toBe('approved_origin')
    expect(capabilitySourceId('discovery:')).toBe('')
  })
})
