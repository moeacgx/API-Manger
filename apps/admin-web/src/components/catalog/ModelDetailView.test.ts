import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import type { LineItem, QuoteState } from '@/api/catalog'
import type { ListState } from '@/composables/useCatalog'
import ModelDetailView from './ModelDetailView.vue'

// 模型详情页：只呈现当前接口能给出的字段。
// 覆盖按站点 ID + 分组 ID 去重；上架按记录计数，只统计当前页返回的数据，
// 分页时必须写明范围。官方参考价、上下文长度与来源类型不在接口里，页面不虚构。

function makeLine(overrides: Partial<LineItem> = {}): LineItem {
  return {
    id: 'l1',
    model_key: 'openai/gpt-5',
    model_name: 'GPT-5',
    listed: true,
    quote: {
      state: 'comparable',
      nominal_multiplier: '2.00',
      effective_multiplier: '0.20',
      currency: 'CNY',
      billing_unit: '1M tokens',
      checked_at: '2026-12-01T08:00:00Z',
    },
    site_id: 's1',
    site_name: 'DragonAPI',
    group_id: 'g1',
    group_name: 'Plus',
    category_key: 'codex',
    confirmed_tag_keys: [],
    ...overrides,
  }
}

function lineWith(id: string, quoteState: QuoteState, listed: boolean, site: [string, string]): LineItem {
  return makeLine({
    id,
    listed,
    site_id: site[0],
    site_name: site[1],
    group_id: `g-${id}`,
    group_name: `G-${id}`,
    quote: { ...makeLine().quote, state: quoteState, effective_multiplier: quoteState === 'comparable' ? '0.20' : null },
  })
}

function stateOf(items: LineItem[], total = items.length): ListState<LineItem> {
  return { phase: 'ready', items, total, page: 1, limit: 25, error: null }
}

function mountView(items: LineItem[], total = items.length) {
  return mount(ModelDetailView, {
    props: {
      state: stateOf(items, total),
      tags: [],
      modelKey: 'openai/gpt-5',
      hasFilters: true,
    },
  })
}

afterEach(() => {
  document.body.innerHTML = ''
})

describe('模型详情页', () => {
  it('首屏不重复解释：说明合并进标题旁的口径入口，展开后保留全部必要口径', async () => {
    const wrapper = mount(ModelDetailView, {
      props: { state: stateOf([makeLine()], 40), tags: [], modelKey: 'openai/gpt-5', hasFilters: false },
      attachTo: document.body,
    })
    const text = wrapper.text()
    // 标题下的长解释与列表底部的长解释都已删除，不默认展示。
    expect(text).not.toContain('线路按站点与分组展开')
    expect(text).not.toContain('沿用现有的服务端资格检查')
    expect(text).not.toContain('未提供或未检测的字段')
    expect(document.body.querySelector('[role="dialog"]')).toBeNull()

    await wrapper.get('[aria-label="模型详情口径：说明"]').trigger('focus')
    await new Promise((resolve) => setTimeout(resolve, 0))
    const panel = document.body.querySelector('[role="dialog"]')!
    expect(panel.getAttribute('aria-label')).toBe('模型详情口径')
    const tip = panel.textContent ?? ''
    expect(tip).toContain('模型稳定 key')
    expect(tip).toContain('openai/gpt-5')
    expect(tip).toContain('按站点 ID 与分组 ID 去重统计')
    expect(tip).toContain('显示「—」，不补 0')
    expect(tip).toContain('点分组名打开所在站点详情')
    expect(tip).toContain('服务端资格检查')
    // 上游统一叫分组：帮助里不再把接口记录数写成线路。
    expect(tip).not.toContain('线路总数')
    // 接口没有的字段不编造。
    expect(tip).toContain('不在当前接口返回内')
    wrapper.unmount()
  })

  it('显示返回入口、模型标题；覆盖按站点与分组去重，分页时只按当前页统计', async () => {
    const wrapper = mountView(
      [
        makeLine({ id: 'l1' }),
        makeLine({ id: 'l2', site_id: 's2', site_name: 'PoolAPI', group_id: 'g2', group_name: 'Pro' }),
        makeLine({ id: 'l3', site_id: 's2', site_name: 'PoolAPI', group_id: 'g3', group_name: 'Max' }),
      ],
      40,
    )

    const text = wrapper.text()
    expect(text).toContain('GPT-5')
    // 首屏与 Demo 一致：模型名是页面级 H1，整页只有这一个页面标题；
    // 稳定 key 与技术线路 ID 不再默认展示，口径入口仍在标题行内。
    expect(text).not.toContain('openai/gpt-5')
    expect(text).not.toContain('l1')
    expect(wrapper.findAll('h1')).toHaveLength(1)
    expect(wrapper.get('h1').text()).toBe('GPT-5')
    expect(wrapper.find('[aria-label="模型详情口径：说明"]').exists()).toBe(true)
    expect(wrapper.get('[aria-label="返回模型目录"]').text()).toContain('渠道与分组')
    // 覆盖只写去重后的站点与分组，不把接口记录数写成分组数。
    expect(text).toContain('当前页 2 个站点 · 3 个分组')
    expect(text).not.toContain('共 40 条')
    // 接口没有官方价与上下文长度，页面不能编造。
    expect(text).not.toContain('元 / 百万 Token')
    expect(text).not.toContain('上下文长度 ')

    await wrapper.get('[aria-label="返回模型目录"]').trigger('click')
    expect(wrapper.emitted('back')).toHaveLength(1)
  })

  it('整模型都在同一页时按完整数据统计，不写“当前页”', () => {
    const wrapper = mountView([makeLine({ id: 'l1' }), makeLine({ id: 'l2', site_id: 's2', site_name: 'PoolAPI' })], 2)
    const text = wrapper.text()

    expect(text).toContain('2 个站点 · 2 个分组')
    expect(text).not.toContain('当前页 2 个站点')
    expect(text).not.toContain('（当前页）')
  })

  it('覆盖按站点 ID + 分组 ID 去重：同一分组的多条报价记录只算一个分组', () => {
    const wrapper = mountView(
      [
        makeLine({ id: 'l1' }),
        makeLine({ id: 'l2' }),
        makeLine({ id: 'l3', site_id: 's2', site_name: 'PoolAPI', group_id: 'g2', group_name: 'Pro' }),
      ],
      3,
    )
    const text = wrapper.text()

    expect(text).toContain('2 个站点 · 2 个分组')
    expect(text).not.toContain('条线路')
  })

  it('概览分别统计上架，不按站点名称推断质量', () => {
    const wrapper = mountView([
      lineWith('a', 'comparable', true, ['s1', 'DragonAPI']),
      lineWith('b', 'unverified', true, ['s1', 'DragonAPI']),
      lineWith('c', 'stale', false, ['s2', 'PoolAPI']),
      lineWith('d', 'incomparable', false, ['s2', 'PoolAPI']),
    ])
    const text = wrapper.text()

    expect(text).toContain('已上架 2')
    expect(text).toContain('未上架 2')
    // 报价质量卡片已移除
    expect(text).not.toContain('可比报价 1')
    expect(text).not.toContain('待核对 1')
    expect(text).not.toContain('资料过期 1')
    expect(text).not.toContain('无可比口径 1')
  })

  it('来源站点列出当前页站点名，不把记录条数写成站点指标', () => {
    const wrapper = mountView(
      [
        makeLine({ id: 'l1' }),
        makeLine({ id: 'l2' }),
        makeLine({ id: 'l3', site_id: 's2', site_name: 'PoolAPI', group_id: 'g2' }),
      ],
      30,
    )
    const text = wrapper.text()

    expect(text).toContain('来源站点（当前页）')
    expect(text).toContain('DragonAPI、PoolAPI')
    expect(text).not.toContain('DragonAPI 2 条')
    expect(text).not.toContain('PoolAPI 1 条')
  })

  it('紧凑筛选只作用于当前页返回的记录：搜索与上架状态', async () => {
    const wrapper = mountView(
      [
        makeLine({ id: 'l1' }),
        makeLine({ id: 'l2', site_id: 's2', site_name: 'PoolAPI', group_id: 'g2' }),
        lineWith('l3', 'unverified', false, ['s1', 'DragonAPI']),
      ],
      30,
    )
    const rows = () => wrapper.findAll('[aria-label$="手动加入试测"]')
    expect(rows()).toHaveLength(3)
    expect(wrapper.text()).toContain('已显示 3 / 3 条')

    await wrapper.get('[aria-label="在本模型分组中搜索"]').setValue('pool')
    expect(rows()).toHaveLength(1)
    expect(wrapper.text()).toContain('已显示 1 / 3 条')
    expect(wrapper.text()).not.toContain('DragonAPI · Plus')
    // 过滤后的覆盖同样按站点 ID + 分组 ID 去重，并写明是筛选结果。
    expect(wrapper.text()).toContain('当前页筛选结果 1 个站点 · 1 个分组')

    await wrapper.get('[aria-label="在本模型分组中搜索"]').setValue('')
    await wrapper.get('[aria-label="只看未上架记录"]').trigger('click')
    expect(rows()).toHaveLength(1)
    expect(wrapper.emitted('manual-intake')).toBeUndefined()
  })

  it('本页筛选没有命中时给出清除入口，不清空全局目录条件', async () => {
    const wrapper = mountView([makeLine({ id: 'l1' })])
    await wrapper.get('[aria-label="在本模型分组中搜索"]').setValue('nope')

    expect(wrapper.text()).toContain('没有符合条件的分组')
    const clear = wrapper.findAll('button').find((button) => button.text().includes('清除筛选'))!
    await clear.trigger('click')

    expect(wrapper.findAll('[aria-label$="手动加入试测"]')).toHaveLength(1)
    // 本页筛选由详情页自己清理，不向上清除目录的搜索与分类条件。
    expect(wrapper.emitted('clear-filters')).toBeUndefined()
  })

  it('点分组名或线路标题都打开所在站点，加入试测把整条记录交给现有资格检查', async () => {
    const wrapper = mountView([makeLine({ id: 'l1' })])

    // 组名入口是原生按钮，键盘可达；详情视图不展示技术线路 ID。
    expect(wrapper.text()).not.toContain('l1')
    const groupEntry = wrapper.get('[aria-label="查看 DragonAPI · Plus 所在站点"]')
    expect(groupEntry.element.tagName).toBe('BUTTON')
    await groupEntry.trigger('click')
    expect(wrapper.emitted('open-site')![0]).toEqual(['s1'])

    await wrapper.get('[aria-label="查看 GPT-5 的站点详情"]').trigger('click')
    expect(wrapper.emitted('open-site')![1]).toEqual(['s1'])

    await wrapper.get('[aria-label="把 GPT-5 手动加入试测"]').trigger('click')
    expect((wrapper.emitted('manual-intake')![0]![0] as LineItem).id).toBe('l1')
  })

  it('分组价格只给有效折算倍率、原站标称与计价单位，不贴报价标签也不显示核对时间', () => {
    const wrapper = mountView([
      lineWith('a', 'comparable', true, ['s1', 'DragonAPI']),
      lineWith('b', 'unverified', true, ['s2', 'PoolAPI']),
    ])
    const text = wrapper.text()

    expect(text).toContain('0.20×')
    expect(text).toContain('原站标称 2.00×')
    expect(text).toContain('CNY · 1M tokens')
    // 独立的可比/待核对标签与报价核对时间都不在单模型分组里出现。
    expect(text).not.toContain('可比报价')
    expect(text).not.toContain('待核对')
    expect(text).not.toContain('2026')
    // 未知倍率保持「—」，上架状态与试测入口照旧。
    expect(text).toContain('—')
    expect(text).toContain('已上架')
    expect(wrapper.findAll('[aria-label$="手动加入试测"]')).toHaveLength(2)
  })

  it('载入中与失败时保留返回入口，不显示概览数字', async () => {
    const loading = mount(ModelDetailView, {
      props: {
        state: { phase: 'loading', items: [], total: 0, page: 1, limit: 25, error: null },
        tags: [],
        modelKey: 'openai/gpt-5',
        hasFilters: false,
      },
    })
    expect(loading.text()).toContain('正在载入模型线路')
    expect(loading.find('[data-testid="model-detail-overview"]').exists()).toBe(false)
    expect(loading.find('[aria-label="返回模型目录"]').exists()).toBe(true)
    loading.unmount()

    const failed = mount(ModelDetailView, {
      props: {
        state: { phase: 'error', items: [], total: 0, page: 1, limit: 25, error: new Error('boom') },
        tags: [],
        modelKey: 'openai/gpt-5',
        hasFilters: false,
      },
    })
    expect(failed.find('[data-testid="model-detail-overview"]').exists()).toBe(false)
    await failed.findAll('button').find((button) => button.text() === '重试')!.trigger('click')
    expect(failed.emitted('retry')).toHaveLength(1)
  })
})
