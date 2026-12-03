import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import type { Quote } from '@/api/catalog'
import LowRatePanel from './LowRatePanel.vue'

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

function entry(id: string, model: string, group: string, q: Quote) {
  return { id, model_key: model, model_name: model.toUpperCase(), group_name: group, quote: q }
}

describe('同模型低倍率对比', () => {
  it('同模型、口径一致的线路按折算倍率从低到高，最低一条用文字标出', () => {
    const wrapper = mount(LowRatePanel, {
      props: {
        lines: [
          entry('a', 'gpt-5', '分组甲', quote('0.6')),
          entry('b', 'gpt-5', '分组乙', quote('0.2')),
        ],
      },
    })
    const items = wrapper.findAll('li')
    expect(items).toHaveLength(2)
    expect(items[0]!.text()).toContain('分组乙')
    expect(items[0]!.text()).toContain('0.2×')
    expect(items[0]!.text()).toContain('最低')
    expect(items[1]!.text()).toContain('分组甲')
    expect(items[1]!.text()).not.toContain('最低')
    expect(wrapper.text()).toContain('CNY · token_reference')
  })

  it('接近的大倍率按十进制精确比较，「最低」标在真正更便宜的一条', () => {
    const wrapper = mount(LowRatePanel, {
      props: {
        lines: [
          entry('dear', 'gpt-5', '分组贵', quote('100000000000.000001')),
          entry('cheap', 'gpt-5', '分组省', quote('100000000000')),
        ],
      },
    })
    const items = wrapper.findAll('li')
    expect(items).toHaveLength(2)
    expect(items[0]!.text()).toContain('分组省')
    expect(items[0]!.text()).toContain('最低')
    expect(items[1]!.text()).toContain('分组贵')
    expect(items[1]!.text()).not.toContain('最低')
  })

  it('待核对、过期或口径不同的线路不参与，没有可比较对象时说明原因而不是排出榜单', () => {
    const wrapper = mount(LowRatePanel, {
      props: {
        lines: [
          entry('a', 'gpt-5', '分组甲', quote('0.6')),
          entry('b', 'gpt-5', '分组乙', quote(null)),
          entry('c', 'gpt-5', '分组丙', quote('0.1', { currency: 'USD' })),
        ],
      },
    })
    expect(wrapper.findAll('li')).toHaveLength(0)
    expect(wrapper.text()).toContain('没有可以互相比较的同模型线路')
  })

  it('始终说明没有稳定性排行，不用离线夹具或主动试测代替下游样本', () => {
    const wrapper = mount(LowRatePanel, { props: { lines: [] } })
    expect(wrapper.text()).toContain('暂不提供稳定性排行')
    expect(wrapper.text()).toContain('离线分类夹具')
  })
})
